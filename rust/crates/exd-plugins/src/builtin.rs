//! Built-in audited pure-Lua plugins (`word-calc` and `quick-snippets`).

/// Definition of a bundled built-in plugin.
#[derive(Debug, Clone, Copy)]
pub struct BuiltinPlugin {
    /// Stable plugin identifier.
    pub id: &'static str,
    /// Default enabled state on first launch.
    pub default_enabled: bool,
    /// Default pinned state on first launch.
    pub default_pinned: bool,
    /// Pure Lua 5.4 source code including manifest headers.
    pub source: &'static str,
}

/// Pure Lua source for `word-calc` (字数统计与行内计算器).
pub const WORD_CALC_LUA: &str = r#"-- @id word-calc
-- @name 字数统计与行内计算器
-- @version 1.0.0
-- @author @exDesktop
-- @description 在消息气泡显示字数标注，并在输入 /calc 或 =表达式 时安全求值。
-- @settings_schema [{"key":"show_badge","label":"显示消息字数徽标","description":"在聊天消息底部附加轻量字数统计","kind":"bool","default_value":true},{"key":"inline_eval","label":"启用 =表达式 行内求值","description":"发送以 = 开头的四则运算表达式时自动计算结果","kind":"bool","default_value":true}]

local function count_chars(text)
  local count = 0
  for _, codepoint in utf8.codes(text) do
    if codepoint ~= 32 and codepoint ~= 9 and codepoint ~= 10 and codepoint ~= 13 then
      count = count + 1
    end
  end
  return count
end

local function parse_expr(src)
  local pos = 1
  local len = #src

  local function skip_ws()
    while pos <= len do
      local ch = string.sub(src, pos, pos)
      if ch == " " or ch == "\t" then
        pos = pos + 1
      else
        break
      end
    end
  end

  local parse_add

  local function parse_atom()
    skip_ws()
    if pos > len then return nil end
    local ch = string.sub(src, pos, pos)
    if ch == "(" then
      pos = pos + 1
      local value = parse_add()
      if value == nil then return nil end
      skip_ws()
      if string.sub(src, pos, pos) ~= ")" then return nil end
      pos = pos + 1
      return value
    elseif ch == "-" then
      pos = pos + 1
      local value = parse_atom()
      if value == nil then return nil end
      return -value
    elseif ch == "+" then
      pos = pos + 1
      return parse_atom()
    end
    local start_pos = pos
    local seen_dot = false
    while pos <= len do
      local c = string.sub(src, pos, pos)
      if c >= "0" and c <= "9" then
        pos = pos + 1
      elseif c == "." and not seen_dot then
        seen_dot = true
        pos = pos + 1
      else
        break
      end
    end
    if pos == start_pos then return nil end
    return tonumber(string.sub(src, start_pos, pos - 1))
  end

  local function parse_power()
    local left = parse_atom()
    if left == nil then return nil end
    skip_ws()
    if string.sub(src, pos, pos) == "^" then
      pos = pos + 1
      local right = parse_power()
      if right == nil then return nil end
      return left ^ right
    end
    return left
  end

  local function parse_mul()
    local left = parse_power()
    if left == nil then return nil end
    while true do
      skip_ws()
      local op = string.sub(src, pos, pos)
      if op == "*" or op == "/" or op == "%" then
        pos = pos + 1
        local right = parse_power()
        if right == nil then return nil end
        if op == "*" then
          left = left * right
        elseif op == "/" then
          if right == 0 then return nil end
          left = left / right
        else
          if right == 0 then return nil end
          left = left % right
        end
      else
        break
      end
    end
    return left
  end

  parse_add = function()
    local left = parse_mul()
    if left == nil then return nil end
    while true do
      skip_ws()
      local op = string.sub(src, pos, pos)
      if op == "+" or op == "-" then
        pos = pos + 1
        local right = parse_mul()
        if right == nil then return nil end
        if op == "+" then
          left = left + right
        else
          left = left - right
        end
      else
        break
      end
    end
    return left
  end

  local value = parse_add()
  skip_ws()
  if value == nil or pos <= len then return nil end
  if value ~= value or value == math.huge or value == -math.huge then return nil end
  return value
end

local function format_number(value)
  if math.abs(value) >= 1e15 then
    return string.format("%.10g", value)
  end
  local rounded = math.floor(value + 0.5)
  if math.abs(value - rounded) < 1e-9 then
    return string.format("%d", rounded)
  end
  local s = string.format("%.6f", value)
  s = string.gsub(s, "0+$", "")
  s = string.gsub(s, "%.$", "")
  return s
end

local function eval_expression(expr)
  local trimmed = string.gsub(expr, "^%s+", "")
  trimmed = string.gsub(trimmed, "%s+$", "")
  if trimmed == "" or #trimmed > 200 then return nil end
  local value = parse_expr(trimmed)
  if value == nil then return nil end
  return trimmed .. " = " .. format_number(value)
end

function on_message_decorate(ctx)
  if exd.config.get("show_badge", true) == false then
    return nil
  end
  local text = ctx.text or ""
  local n = count_chars(text)
  if n <= 0 then
    return nil
  end
  return { badge = tostring(n) .. " 字" }
end

function on_command(ctx)
  if ctx.command == "calc" then
    local out = eval_expression(ctx.args or "")
    if out ~= nil then
      return { action = "replace", text = out }
    end
    return { action = "notice", message = "无法解析算术表达式" }
  end
  return nil
end

function on_before_send(ctx)
  if exd.config.get("inline_eval", true) == false then
    return { action = "allow" }
  end
  local text = ctx.text or ""
  if string.sub(text, 1, 1) == "=" then
    local expr = string.sub(text, 2)
    local out = eval_expression(expr)
    if out ~= nil then
      return { action = "modify", text = out }
    end
  end
  return { action = "allow" }
end

function on_message_menu(ctx)
  return { { id = "count_words", title = "统计消息字数" } }
end

function on_message_menu_click(ctx)
  if ctx.action_id == "count_words" then
    local n = count_chars(ctx.text or "")
    return { notice = "字数统计：" .. tostring(n) .. " 字" }
  end
  return nil
end
"#;

/// Pure Lua source for `quick-snippets` (快捷短语与模板展开).
pub const QUICK_SNIPPETS_LUA: &str = r#"-- @id quick-snippets
-- @name 快捷短语与模板展开
-- @version 1.0.0
-- @author @exDesktop
-- @description 支持 /shrug、/ok 等快捷短语与自定义模板映射，在发送前自动展开。
-- @settings_schema [{"key":"auto_expand","label":"发送前自动展开短语","description":"命中映射表时在发送前自动替换正文","kind":"bool","default_value":true},{"key":"snippets","label":"自定义短语映射（每行 触发词=展开内容）","description":"每行一条规则，例如 /shrug=¯\\_(ツ)_/¯","kind":"multiline","default_value":"/shrug=¯\\_(ツ)_/¯\n/ok=收到，已确认\n/tableflip=(╯°□°)╯︵ ┻━┻\n/tm=™"}]

local DEFAULT_SNIPPETS = "/shrug=¯\\_(ツ)_/¯\n/ok=收到，已确认\n/tableflip=(╯°□°)╯︵ ┻━┻\n/tm=™"

local function parse_snippets()
  local raw = exd.config.get("snippets", DEFAULT_SNIPPETS)
  if type(raw) ~= "string" then
    raw = DEFAULT_SNIPPETS
  end
  local map = {}
  for line in string.gmatch(raw, "[^\r\n]+") do
    local eq = string.find(line, "=", 1, true)
    if eq and eq > 1 then
      local key = string.gsub(string.sub(line, 1, eq - 1), "^%s+", "")
      key = string.gsub(key, "%s+$", "")
      local val = string.sub(line, eq + 1)
      if key ~= "" then
        map[key] = val
      end
    end
  end
  return map
end

local function expand_text(text)
  local map = parse_snippets()
  local trimmed = string.gsub(text, "^%s+", "")
  trimmed = string.gsub(trimmed, "%s+$", "")
  if map[trimmed] ~= nil then
    return map[trimmed], true
  end
  local changed = false
  local out = string.gsub(text, "(/[A-Za-z0-9_-]+)", function(token)
    if map[token] ~= nil then
      changed = true
      return map[token]
    end
    return token
  end)
  return out, changed
end

function on_input_transform(ctx)
  if exd.config.get("auto_expand", true) == false then
    return nil
  end
  local text = ctx.text or ""
  local expanded, changed = expand_text(text)
  if changed then
    return { text = expanded }
  end
  return nil
end

function on_command(ctx)
  local map = parse_snippets()
  local key = "/" .. (ctx.command or "")
  if map[key] ~= nil then
    local suffix = ctx.args or ""
    if suffix ~= "" then
      return { action = "replace", text = map[key] .. " " .. suffix }
    end
    return { action = "replace", text = map[key] }
  end
  return nil
end

function on_before_send(ctx)
  if exd.config.get("auto_expand", true) == false then
    return { action = "allow" }
  end
  local text = ctx.text or ""
  local expanded, changed = expand_text(text)
  if changed then
    return { action = "modify", text = expanded }
  end
  return { action = "allow" }
end

function on_message_menu(ctx)
  return { { id = "list_snippets", title = "查看可用快捷短语" } }
end

function on_message_menu_click(ctx)
  if ctx.action_id == "list_snippets" then
    local map = parse_snippets()
    local keys = {}
    for k, _ in pairs(map) do
      table.insert(keys, k)
    end
    table.sort(keys)
    return { notice = "可用短语：" .. table.concat(keys, "、") }
  end
  return nil
end
"#;

/// All bundled first-party plugins.
pub const BUILTIN_PLUGINS: [BuiltinPlugin; 2] = [
    BuiltinPlugin {
        id: "word-calc",
        default_enabled: true,
        default_pinned: true,
        source: WORD_CALC_LUA,
    },
    BuiltinPlugin {
        id: "quick-snippets",
        default_enabled: true,
        default_pinned: false,
        source: QUICK_SNIPPETS_LUA,
    },
];
