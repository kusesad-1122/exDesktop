//! Lua 5.4 plugin execution in an isolated, resource-limited environment.
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use mlua::{
    Function, HookTriggers, Lua, LuaOptions, LuaString, MultiValue, StdLib, Table,
    Value as LuaValue, Variadic, VmState, chunk::ChunkMode,
};
use serde_json::Value;
use thiserror::Error;

use crate::model::Permission;

/// Maximum memory owned by a plugin Lua allocator.
pub const MEMORY_LIMIT: usize = 8 * 1024 * 1024;
/// Maximum Lua instructions per initialization or hook invocation.
pub const INSTRUCTION_LIMIT: u32 = 200_000;
/// Timeout checked at VM hooks and before accepting a result from Lua.
pub const TIME_LIMIT: Duration = Duration::from_millis(20);

/// Sanitized execution failure. Lua error text is intentionally excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RuntimeError {
    /// Lua could not initialize its restricted state.
    #[error("sandbox initialization failed")]
    Initialization,
    /// The plugin source is not valid Lua text.
    #[error("invalid Lua source")]
    Syntax,
    /// Lua's allocator rejected an allocation.
    #[error("sandbox memory limit exceeded")]
    MemoryLimit,
    /// Lua exhausted the instruction or execution-time budget.
    #[error("sandbox execution limit exceeded")]
    ExecutionLimit,
    /// A hook failed with a Lua runtime error.
    #[error("sandbox hook failed")]
    Script,
    /// The hook did not return a bounded JSON-compatible value.
    #[error("invalid sandbox value")]
    InvalidValue,
    /// A previously exhausted VM is no longer usable.
    #[error("sandbox state is no longer active")]
    Inactive,
}

impl RuntimeError {
    /// Stable, payload-free failure classification for audit storage.
    pub const fn audit_tag(self) -> &'static str {
        match self {
            Self::Initialization => "initialization_error",
            Self::Syntax => "syntax_error",
            Self::MemoryLimit => "memory_limit",
            Self::ExecutionLimit => "execution_limit",
            Self::Script => "script_error",
            Self::InvalidValue => "invalid_value",
            Self::Inactive => "inactive_runtime",
        }
    }
}

/// One pending host operation. The boundary consumer must authorize every request.
#[derive(Clone, PartialEq, Eq)]
pub struct HostRequest {
    /// Monotonic correlation ID within this Lua state.
    pub request_id: u64,
    /// Capability that this operation requires.
    pub permission: Permission,
    /// Bounded target for host validation. May contain private data.
    pub target: String,
    /// Bounded additional text fields for host validation. May contain private data.
    pub payload: Vec<String>,
}

impl std::fmt::Debug for HostRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HostRequest")
            .field("permission", &self.permission)
            .finish_non_exhaustive()
    }
}

/// Result of running one isolated hook.
#[derive(Clone, PartialEq, Eq)]
pub struct RuntimeResult {
    /// JSON-compatible return value or JSON null for an absent hook.
    pub value: Value,
    /// Pending host requests, not yet authorized or executed.
    pub requests: Vec<HostRequest>,
}

impl std::fmt::Debug for RuntimeResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeResult")
            .field("requests", &self.requests)
            .finish_non_exhaustive()
    }
}

/// Abstract plugin execution interface, independent of Lua.
pub trait PluginRuntime {
    /// Execute a hook with the provided context and current configuration.
    fn invoke(
        &mut self,
        hook: &str,
        ctx: &Value,
        config: &BTreeMap<String, Value>,
    ) -> Result<RuntimeResult, RuntimeError>;
}

/// Independent Lua 5.4 state for one installed plugin.
pub struct LuaSandboxRuntime {
    lua: Lua,
    environment: Table,
    state: Arc<InvocationState>,
    active: bool,
}

const HOOK_INTERVAL: u32 = 1_000;
const MAX_VALUE_BYTES: usize = 64 * 1024;
const MAX_VALUE_NODES: usize = 1_024;
const MAX_VALUE_DEPTH: usize = 16;
const MAX_HOST_REQUESTS: usize = 16;
const MAX_HOST_FIELDS: usize = 16;
const MAX_PATTERN_BYTES: usize = 128;
const MAX_PATTERN_TEXT_BYTES: usize = 16 * 1024;
const MAX_COMPLEX_PATTERN_TEXT_BYTES: usize = 256;
const ABORT_EXECUTION: u8 = 1;
const ABORT_MEMORY: u8 = 2;

#[derive(Default)]
struct InvocationData {
    config: BTreeMap<String, Value>,
    requests: Vec<HostRequest>,
    bytes: usize,
    accepts_requests: bool,
}

#[derive(Default)]
struct InvocationState {
    next_request: AtomicU64,
    data: Mutex<InvocationData>,
    started: Mutex<Option<Instant>>,
    abort: AtomicU8,
}

impl InvocationState {
    fn stop(&self, reason: u8) {
        let _ = self
            .abort
            .compare_exchange(0, reason, Ordering::Relaxed, Ordering::Relaxed);
    }

    fn failure(&self) -> Option<RuntimeError> {
        match self.abort.load(Ordering::Relaxed) {
            ABORT_EXECUTION => Some(RuntimeError::ExecutionLimit),
            ABORT_MEMORY => Some(RuntimeError::MemoryLimit),
            _ => None,
        }
    }

    fn check(&self) -> mlua::Result<()> {
        if self
            .started
            .lock()
            .map_err(|_| invalid_value())?
            .is_some_and(|started| started.elapsed() >= TIME_LIMIT)
        {
            self.stop(ABORT_EXECUTION);
        }
        self.failure()
            .map_or(Ok(()), |error| Err(mlua::Error::external(error)))
    }
}

#[derive(Default)]
struct ValueBudget {
    extra_bytes: usize,
    bytes: usize,
    nodes: usize,
}

impl ValueBudget {
    fn node(&mut self, depth: usize) -> mlua::Result<()> {
        self.nodes = self.nodes.saturating_add(1);
        if depth > MAX_VALUE_DEPTH || self.nodes > MAX_VALUE_NODES {
            return Err(invalid_value());
        }
        Ok(())
    }

    fn bytes(&mut self, length: usize) -> mlua::Result<()> {
        self.bytes = self.bytes.saturating_add(length);
        if self.bytes > MAX_VALUE_BYTES + self.extra_bytes {
            return Err(invalid_value());
        }
        Ok(())
    }
}

fn invalid_value() -> mlua::Error {
    mlua::Error::external(RuntimeError::InvalidValue)
}

fn classify(error: &mlua::Error) -> RuntimeError {
    if let Some(error) = error.downcast_ref::<RuntimeError>() {
        return *error;
    }
    match error {
        mlua::Error::MemoryError(_) => RuntimeError::MemoryLimit,
        mlua::Error::SyntaxError { .. } => RuntimeError::Syntax,
        mlua::Error::SafetyError(_) | mlua::Error::MemoryControlNotAvailable => {
            RuntimeError::Initialization
        }
        mlua::Error::CallbackError { cause, .. }
        | mlua::Error::WithContext { cause, .. }
        | mlua::Error::BadArgument { cause, .. } => classify(cause),
        _ => RuntimeError::Script,
    }
}

fn validate_json(value: &Value, budget: &mut ValueBudget, depth: usize) -> mlua::Result<()> {
    budget.node(depth)?;
    match value {
        Value::String(text) => budget.bytes(text.len()),
        Value::Array(values) => {
            for value in values {
                validate_json(value, budget, depth + 1)?;
            }
            Ok(())
        }
        Value::Object(values) => {
            for (key, value) in values {
                budget.bytes(key.len())?;
                validate_json(value, budget, depth + 1)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn to_lua(
    lua: &Lua,
    json: &Value,
    budget: &mut ValueBudget,
    depth: usize,
) -> mlua::Result<LuaValue> {
    budget.node(depth)?;
    match json {
        Value::Null => Ok(LuaValue::Nil),
        Value::Bool(value) => Ok(LuaValue::Boolean(*value)),
        Value::Number(value) => {
            if let Some(integer) = value.as_i64() {
                Ok(LuaValue::Integer(integer))
            } else {
                value
                    .as_f64()
                    .map(LuaValue::Number)
                    .ok_or_else(invalid_value)
            }
        }
        Value::String(value) => {
            budget.bytes(value.len())?;
            Ok(LuaValue::String(lua.create_string(value)?))
        }
        Value::Array(values) => {
            let table = lua.create_table()?;
            for (index, value) in values.iter().enumerate() {
                table.raw_set(index + 1, to_lua(lua, value, budget, depth + 1)?)?;
            }
            Ok(LuaValue::Table(table))
        }
        Value::Object(values) => {
            let table = lua.create_table()?;
            for (key, value) in values {
                budget.bytes(key.len())?;
                table.raw_set(key.as_str(), to_lua(lua, value, budget, depth + 1)?)?;
            }
            Ok(LuaValue::Table(table))
        }
    }
}

fn from_lua(value: LuaValue, budget: &mut ValueBudget, depth: usize) -> mlua::Result<Value> {
    budget.node(depth)?;
    match value {
        LuaValue::Nil => Ok(Value::Null),
        LuaValue::Boolean(value) => Ok(Value::Bool(value)),
        LuaValue::Integer(value) => Ok(Value::from(value)),
        LuaValue::Number(value) => serde_json::Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(invalid_value),
        LuaValue::String(value) => {
            let text = value.to_str().map_err(|_| invalid_value())?;
            budget.bytes(text.len())?;
            Ok(Value::String(text.to_string()))
        }
        LuaValue::Table(table) => from_table(&table, budget, depth),
        _ => Err(invalid_value()),
    }
}

fn from_table(table: &Table, budget: &mut ValueBudget, depth: usize) -> mlua::Result<Value> {
    let mut array = BTreeMap::new();
    let mut object = serde_json::Map::new();
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (key, value) = pair?;
        let value = from_lua(value, budget, depth + 1)?;
        match key {
            LuaValue::Integer(index) if index > 0 && index <= MAX_VALUE_NODES as i64 => {
                array.insert(index, value);
            }
            LuaValue::String(key) => {
                let key = key.to_str().map_err(|_| invalid_value())?;
                budget.bytes(key.len())?;
                object.insert(key.to_string(), value);
            }
            _ => return Err(invalid_value()),
        }
    }
    if array.is_empty() && !object.is_empty() {
        return Ok(Value::Object(object));
    }
    if !object.is_empty() || !array.keys().copied().eq(1..=array.len() as i64) {
        return Err(invalid_value());
    }
    Ok(Value::Array(array.into_values().collect()))
}

fn hook_call<T>(
    lua: &Lua,
    state: &Arc<InvocationState>,
    call: impl FnOnce() -> mlua::Result<T>,
) -> Result<T, RuntimeError> {
    state.abort.store(0, Ordering::Relaxed);
    let started = Instant::now();
    *state.started.lock().map_err(|_| RuntimeError::Inactive)? = Some(started);
    let ticks = AtomicU32::new(0);
    let limits = Arc::clone(state);
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(HOOK_INTERVAL),
        move |_, _| {
            let count = ticks
                .fetch_add(HOOK_INTERVAL, Ordering::Relaxed)
                .saturating_add(HOOK_INTERVAL);
            if count >= INSTRUCTION_LIMIT || started.elapsed() >= TIME_LIMIT {
                limits.stop(ABORT_EXECUTION);
            }
            limits.check()?;
            Ok(VmState::Continue)
        },
    )
    .map_err(|error| classify(&error))?;
    let result = call();
    lua.remove_hook();
    *state.started.lock().map_err(|_| RuntimeError::Inactive)? = None;
    if let Some(error) = state.failure() {
        return Err(error);
    }
    if started.elapsed() >= TIME_LIMIT {
        return Err(RuntimeError::ExecutionLimit);
    }
    result.map_err(|error| classify(&error))
}

fn quota_guard(lua: &Lua, state: Arc<InvocationState>) -> mlua::Result<Function> {
    lua.create_function(move |_, error: Option<LuaValue>| {
        if let Some(error) = error {
            let out_of_memory = match error {
                LuaValue::String(value) => value.as_bytes().as_ref() == b"not enough memory",
                LuaValue::Error(error) => classify(&error) == RuntimeError::MemoryLimit,
                _ => false,
            };
            if out_of_memory {
                state.stop(ABORT_MEMORY);
            }
        }
        state.check()
    })
}

fn protected_calls(
    lua: &Lua,
    globals: &Table,
    state: Arc<InvocationState>,
) -> mlua::Result<(Function, Function)> {
    let factory: Function = lua
        .load(
            r#"
        return function(pcall, xpcall, check)
            local function checked(status, ...)
                if status then check() else check(...) end
                return status, ...
            end
            local function protected(func, ...)
                check()
                return checked(pcall(func, ...))
            end
            local function protected_with_handler(func, handler, ...)
                check()
                return checked(xpcall(func, function(problem)
                    check(problem)
                    return handler(problem)
                end, ...))
            end
            return protected, protected_with_handler
        end
    "#,
        )
        .set_mode(ChunkMode::Text)
        .eval()?;
    factory.call((
        globals.raw_get::<Function>("pcall")?,
        globals.raw_get::<Function>("xpcall")?,
        quota_guard(lua, state)?,
    ))
}

fn config_api(lua: &Lua, state: Arc<InvocationState>) -> mlua::Result<Table> {
    let api = lua.create_table()?;
    api.raw_set(
        "get",
        lua.create_function(move |lua, (key, default): (LuaString, LuaValue)| {
            state.check()?;
            let key = key.to_str().map_err(|_| invalid_value())?;
            if key.len() > 128 {
                return Err(invalid_value());
            }
            let value = state
                .data
                .lock()
                .map_err(|_| invalid_value())?
                .config
                .get(key.as_ref())
                .cloned();
            match value {
                Some(value) => to_lua(lua, &value, &mut ValueBudget::default(), 0),
                None => Ok(default),
            }
        })?,
    )?;
    Ok(api)
}

fn push_field(
    value: LuaString,
    fields: &mut Vec<String>,
    budget: &mut ValueBudget,
) -> mlua::Result<()> {
    if fields.len() >= MAX_HOST_FIELDS {
        return Err(invalid_value());
    }
    let value = value.to_str().map_err(|_| invalid_value())?;
    budget.bytes(value.len())?;
    fields.push(value.to_string());
    Ok(())
}

fn request_api(lua: &Lua, state: Arc<InvocationState>) -> mlua::Result<Function> {
    lua.create_function(move |_, (name, target, values): (LuaString, LuaString, Variadic<LuaValue>)| {
        state.check()?;
        let name = name.to_str().map_err(|_| invalid_value())?;
        let permission = Permission::parse(name.as_ref()).ok_or_else(invalid_value)?;
        let target = target.to_str().map_err(|_| invalid_value())?;
        let mut budget = ValueBudget::default();
        budget.bytes(target.len())?;
        let mut payload = Vec::new();
        for value in values {
            match value {
                LuaValue::String(value) => push_field(value, &mut payload, &mut budget)?,
                LuaValue::Nil => {},
                LuaValue::Table(table) => {
                    let length = table.raw_len();
                    if length > MAX_HOST_FIELDS {
                        return Err(invalid_value());
                    }
                    let mut seen = 0;
                    for pair in table.pairs::<LuaValue, LuaValue>() {
                        let (key, value) = pair?;
                        if !matches!(key, LuaValue::Integer(index) if index > 0 && index <= length as i64)
                            || !matches!(value, LuaValue::String(_)) {
                            return Err(invalid_value());
                        }
                        seen += 1;
                    }
                    if seen != length {
                        return Err(invalid_value());
                    }
                    for index in 1..=length {
                        push_field(table.raw_get::<LuaString>(index)?, &mut payload, &mut budget)?;
                    }
                }
                _ => return Err(invalid_value()),
            }
        }
        let mut invocation = state.data.lock().map_err(|_| invalid_value())?;
        if !invocation.accepts_requests || invocation.requests.len() >= MAX_HOST_REQUESTS
            || invocation.bytes.saturating_add(budget.bytes) > MAX_VALUE_BYTES {
            return Err(invalid_value());
        }
        invocation.bytes += budget.bytes;
        let request_id = state.next_request.fetch_add(1, Ordering::Relaxed) + 1;
        invocation.requests.push(HostRequest { request_id, permission, target: target.to_string(), payload });
        Ok((false, "pending_host_review", request_id))
    })
}

fn validate_pattern(operation: &str, args: &MultiValue) -> mlua::Result<()> {
    let (Some(LuaValue::String(subject)), Some(LuaValue::String(pattern))) =
        (args.front(), args.get(1))
    else {
        return Err(invalid_value());
    };
    let subject_bytes = subject.as_bytes();
    let pattern_bytes = pattern.as_bytes();
    if subject_bytes.len() > MAX_PATTERN_TEXT_BYTES
        || pattern_bytes.len() > MAX_PATTERN_BYTES
        || args.len() > 4
    {
        return Err(invalid_value());
    }
    if operation == "find" && matches!(args.get(3), Some(LuaValue::Boolean(true))) {
        return Ok(());
    }
    let mut in_class = false;
    let mut escaped = false;
    let mut repetition = None;
    for (index, &byte) in pattern_bytes.iter().enumerate() {
        if escaped {
            if !in_class && (matches!(byte, b'b' | b'f') || byte.is_ascii_digit()) {
                return Err(invalid_value());
            }
            escaped = false;
            continue;
        }
        match byte {
            b'%' => escaped = true,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'+' | b'*' | b'-' | b'?' if !in_class && repetition.is_some() => {
                return Err(invalid_value());
            }
            b'+' | b'*' | b'-' | b'?' if !in_class => repetition = Some(index),
            _ => {}
        }
    }
    let anchored = operation != "gmatch" && pattern_bytes.first() == Some(&b'^');
    if let Some(index) = repetition
        && !anchored
        && pattern_bytes[index + 1..].iter().any(|&byte| byte != b')')
        && subject_bytes.len() > MAX_COMPLEX_PATTERN_TEXT_BYTES
    {
        return Err(invalid_value());
    }
    Ok(())
}

fn trim_space_or_zero(lua: &Lua, args: &MultiValue) -> mlua::Result<Option<MultiValue>> {
    let (
        Some(LuaValue::String(subject)),
        Some(LuaValue::String(pattern)),
        Some(LuaValue::String(replacement)),
    ) = (args.front(), args.get(1), args.get(2))
    else {
        return Ok(None);
    };
    if !replacement.as_bytes().is_empty()
        || args.len() > 4
        || !matches!(args.get(3), None | Some(LuaValue::Nil))
    {
        return Ok(None);
    }
    let pattern = pattern.as_bytes();
    if !matches!(pattern.as_ref(), b"%s+$" | b"0+$") {
        return Ok(None);
    }
    let input = subject.as_bytes();
    if input.len() > MAX_PATTERN_TEXT_BYTES {
        return Err(invalid_value());
    }
    let spaces = pattern.as_ref() == b"%s+$";
    let end = input
        .iter()
        .rposition(|byte| {
            if spaces {
                !byte.is_ascii_whitespace() && *byte != 0x0b
            } else {
                *byte != b'0'
            }
        })
        .map_or(0, |index| index + 1);
    let result = lua.create_string(&input[..end])?;
    Ok(Some(MultiValue::from_vec(vec![
        LuaValue::String(result),
        LuaValue::Integer(i64::from(end != input.len())),
    ])))
}

fn checked_native_call(
    state: &InvocationState,
    native: &Function,
    args: MultiValue,
) -> mlua::Result<MultiValue> {
    state.check()?;
    if args.len() > MAX_VALUE_NODES {
        return Err(invalid_value());
    }
    let result = native.call(args);
    if let Err(error) = &result
        && classify(error) == RuntimeError::MemoryLimit
    {
        state.stop(ABORT_MEMORY);
    }
    state.check()?;
    result
}

fn restrict_string_library(
    lua: &Lua,
    string: &Table,
    state: &Arc<InvocationState>,
) -> mlua::Result<()> {
    string.raw_set("dump", LuaValue::Nil)?;
    for operation in ["find", "gmatch", "gsub", "match"] {
        let native = string.raw_get::<Function>(operation)?;
        let limits = Arc::clone(state);
        let wrapped = lua.create_function(move |lua, args: MultiValue| {
            limits.check()?;
            if operation == "gsub"
                && let Some(result) = trim_space_or_zero(lua, &args)?
            {
                limits.check()?;
                return Ok(result);
            }
            validate_pattern(operation, &args)?;
            let result = checked_native_call(&limits, &native, args)?;
            if operation != "gmatch" {
                return Ok(result);
            }
            let Some(LuaValue::Function(iterator)) = result.into_iter().next() else {
                return Err(invalid_value());
            };
            let iterator_limits = Arc::clone(&limits);
            let checked_iterator = lua.create_function(move |_, args: MultiValue| {
                checked_native_call(&iterator_limits, &iterator, args)
            })?;
            Ok(MultiValue::from_vec(vec![LuaValue::Function(
                checked_iterator,
            )]))
        })?;
        string.raw_set(operation, wrapped)?;
    }
    for operation in [
        "byte", "char", "format", "len", "lower", "pack", "packsize", "rep", "reverse", "sub",
        "unpack", "upper",
    ] {
        let native = string.raw_get::<Function>(operation)?;
        let limits = Arc::clone(state);
        let wrapped = lua.create_function(move |_, args: MultiValue| {
            checked_native_call(&limits, &native, args)
        })?;
        string.raw_set(operation, wrapped)?;
    }
    Ok(())
}

fn restrict_table_library(
    lua: &Lua,
    table: &Table,
    state: &Arc<InvocationState>,
) -> mlua::Result<()> {
    table.raw_set("move", LuaValue::Nil)?;
    for operation in ["concat", "insert", "pack", "remove", "sort", "unpack"] {
        let native = table.raw_get::<Function>(operation)?;
        let limits = Arc::clone(state);
        let wrapped = lua.create_function(move |_, args: MultiValue| {
            if matches!(args.front(), Some(LuaValue::Table(values)) if values.raw_len() > MAX_VALUE_NODES) {
                return Err(invalid_value());
            }
            checked_native_call(&limits, &native, args)
        })?;
        table.raw_set(operation, wrapped)?;
    }
    Ok(())
}

fn sandbox_environment(lua: &Lua, state: &Arc<InvocationState>) -> mlua::Result<Table> {
    let globals = lua.globals();
    let environment = lua.create_table()?;
    let string: Table = globals.raw_get("string")?;
    restrict_string_library(lua, &string, state)?;
    restrict_table_library(lua, &globals.raw_get("table")?, state)?;
    for key in [
        "string", "table", "math", "utf8", "tonumber", "tostring", "pairs", "ipairs", "next",
        "type", "select", "assert", "error",
    ] {
        environment.raw_set(key, globals.raw_get::<LuaValue>(key)?)?;
    }
    let (pcall, xpcall) = protected_calls(lua, &globals, Arc::clone(state))?;
    environment.raw_set("pcall", pcall)?;
    environment.raw_set("xpcall", xpcall)?;
    let api = lua.create_table()?;
    api.raw_set("config", config_api(lua, Arc::clone(state))?)?;
    api.raw_set("request", request_api(lua, Arc::clone(state))?)?;
    environment.raw_set("exd", api)?;
    globals.clear()?;
    Ok(environment)
}

impl LuaSandboxRuntime {
    /// Compile and initialize plugin text using the same VM resource limits as hooks.
    pub fn new(source: &str) -> Result<Self, RuntimeError> {
        if source.len() > crate::guard::MAX_PLUGIN_BYTES {
            return Err(RuntimeError::InvalidValue);
        }
        let lua = Lua::new_with(
            StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8,
            LuaOptions::new(),
        )
        .map_err(|_| RuntimeError::Initialization)?;
        lua.set_memory_limit(MEMORY_LIMIT)
            .map_err(|_| RuntimeError::Initialization)?;
        let state = Arc::new(InvocationState::default());
        let environment = sandbox_environment(&lua, &state).map_err(|error| classify(&error))?;
        hook_call(&lua, &state, || {
            lua.load(source)
                .set_name("plugin")
                .set_mode(ChunkMode::Text)
                .set_environment(environment.clone())
                .exec()
        })?;
        Ok(Self {
            lua,
            environment,
            state,
            active: true,
        })
    }

    /// Current Lua allocator usage, in bytes.
    pub fn used_memory(&self) -> usize {
        self.lua.used_memory()
    }
}

impl PluginRuntime for LuaSandboxRuntime {
    fn invoke(
        &mut self,
        hook: &str,
        ctx: &Value,
        config: &BTreeMap<String, Value>,
    ) -> Result<RuntimeResult, RuntimeError> {
        if !self.active {
            return Err(RuntimeError::Inactive);
        }
        let function = match self
            .environment
            .raw_get::<LuaValue>(hook)
            .map_err(|error| classify(&error))?
        {
            LuaValue::Nil => {
                return Ok(RuntimeResult {
                    value: Value::Null,
                    requests: Vec::new(),
                });
            }
            LuaValue::Function(function) => function,
            _ => return Err(RuntimeError::InvalidValue),
        };
        let validated_config = {
            let mut budget = ValueBudget::default();
            for (key, value) in config {
                budget
                    .bytes(key.len())
                    .map_err(|_| RuntimeError::InvalidValue)?;
                validate_json(value, &mut budget, 0).map_err(|error| classify(&error))?;
            }
            config.clone()
        };
        {
            let mut data = self.state.data.lock().map_err(|_| RuntimeError::Inactive)?;
            *data = InvocationData {
                config: validated_config,
                accepts_requests: hook != "on_host_result",
                ..InvocationData::default()
            };
        }
        let result = hook_call(&self.lua, &self.state, || {
            let output: LuaValue = if hook == "on_host_result" {
                let mut budget = ValueBudget {
                    extra_bytes: crate::HOST_BODY_LIMIT,
                    ..ValueBudget::default()
                };
                let outcome = to_lua(&self.lua, &ctx["outcome"], &mut budget, 0)?;
                function.call((
                    ctx["request_id"].as_u64().ok_or_else(invalid_value)?,
                    outcome,
                ))?
            } else {
                let arg = to_lua(&self.lua, ctx, &mut ValueBudget::default(), 0)?;
                function.call(arg)?
            };
            from_lua(output, &mut ValueBudget::default(), 0)
        });
        let requests = {
            let mut data = self.state.data.lock().map_err(|_| RuntimeError::Inactive)?;
            std::mem::take(&mut *data).requests
        };
        match result {
            Ok(value) => Ok(RuntimeResult { value, requests }),
            Err(error) => {
                self.active = false;
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn independent_states_expose_only_safe_libraries_and_current_config() -> Result<(), RuntimeError>
    {
        let source = r#"
            local count = 0
            function sample(ctx)
                count = count + 1
                return {
                    count = count,
                    text = exd.config.get("snippet", ctx.text),
                    restricted = os == nil and io == nil and debug == nil and package == nil
                        and load == nil and loadfile == nil and dofile == nil
                        and collectgarbage == nil and string.dump == nil and coroutine == nil,
                    menu = { { id = "sample", title = "Sample" } }
                }
            end
        "#;
        let mut first = LuaSandboxRuntime::new(source)?;
        let mut second = LuaSandboxRuntime::new(source)?;
        let context = json!({"text":"default"});
        let settings = BTreeMap::from([("snippet".into(), json!("configured"))]);
        let first_result = first.invoke("sample", &context, &settings)?;
        assert_eq!(
            first_result.value,
            json!({"count":1,"text":"configured","restricted":true,"menu":[{"id":"sample","title":"Sample"}]})
        );
        let next = first.invoke("sample", &context, &BTreeMap::new())?;
        assert_eq!(next.value["count"], 2);
        assert_eq!(next.value["text"], "default");
        assert_eq!(
            second.invoke("sample", &context, &settings)?.value["count"],
            1
        );
        assert!(first.used_memory() < MEMORY_LIMIT);
        assert!(first.invoke("absent", &context, &settings)?.value.is_null());
        Ok(())
    }

    #[test]
    fn host_request_queue_returns_no_external_result() -> Result<(), RuntimeError> {
        let mut runtime = LuaSandboxRuntime::new(
            r#"
            function sample()
                local completed = exd.request("ClipboardWrite", "text", {"local sample"})
                return {completed = completed}
            end
        "#,
        )?;
        let context = Value::Null;
        for request_id in 1..=2 {
            let output = runtime.invoke("sample", &context, &BTreeMap::new())?;
            assert_eq!(output.value, json!({"completed":false}));
            assert_eq!(
                output.requests,
                vec![HostRequest {
                    request_id,
                    permission: Permission::ClipboardWrite,
                    target: "text".into(),
                    payload: vec!["local sample".into()],
                }]
            );
        }
        Ok(())
    }

    #[test]
    fn protected_calls_preserve_resource_failures() -> Result<(), RuntimeError> {
        let mut arithmetic = LuaSandboxRuntime::new(
            r#"
            function sample()
                local total = 0
                local ok = pcall(function()
                    for index = 1, 1000000 do total = total + index end
                end)
                return {ok = ok, total = total}
            end
        "#,
        )?;
        assert_eq!(
            arithmetic.invoke("sample", &Value::Null, &BTreeMap::new()),
            Err(RuntimeError::ExecutionLimit)
        );
        assert_eq!(
            arithmetic.invoke("sample", &Value::Null, &BTreeMap::new()),
            Err(RuntimeError::Inactive)
        );
        let mut allocation = LuaSandboxRuntime::new(
            r#"
            function sample()
                local ok = pcall(function() return string.rep("sample", 2000000) end)
                return {ok = ok}
            end
        "#,
        )?;
        assert_eq!(
            allocation.invoke("sample", &Value::Null, &BTreeMap::new()),
            Err(RuntimeError::MemoryLimit)
        );
        assert!(allocation.used_memory() <= MEMORY_LIMIT);
        Ok(())
    }

    #[test]
    fn safe_string_operations_and_bounded_results() -> Result<(), RuntimeError> {
        let mut runtime = LuaSandboxRuntime::new(
            r#"
            function sample()
                local input = string.rep("a", 6000) .. "  "
                local trimmed = string.gsub(input, "%s+$", "")
                local parts = {}
                for token in string.gmatch("one two", "%S+") do
                    table.insert(parts, token)
                end
                local ok, result = xpcall(function() return 42 end, function() return nil end)
                return {length = #trimmed, parts = parts, ok = ok, result = result}
            end
            function invalid_result() return {function() end} end
        "#,
        )?;
        assert_eq!(
            runtime
                .invoke("sample", &Value::Null, &BTreeMap::new())?
                .value,
            json!({"length":6000,"parts":["one","two"],"ok":true,"result":42})
        );
        assert_eq!(
            runtime.invoke("invalid_result", &Value::Null, &BTreeMap::new()),
            Err(RuntimeError::InvalidValue)
        );
        Ok(())
    }
}
