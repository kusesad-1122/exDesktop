//! Plugin sandbox, permission policies and activity log.
mod builtin;
mod dlp;
mod engine;
mod guard;
mod host;
mod model;
mod runtime;

pub use builtin::{BUILTIN_PLUGINS, BuiltinPlugin, QUICK_SNIPPETS_LUA, WORD_CALC_LUA};
pub use dlp::{
    NetworkReject, PathReject, SensitiveCategory, inspect_egress, sanitize_audit_target,
    validate_file_path, validate_network_target,
};
pub use engine::{EngineError, PluginEngine, check_plugins};
pub use guard::{GuardError, MAX_PLUGIN_BYTES, PluginGuard, parse_plugin_package, source_sha256};
pub use host::*;
pub use model::*;
pub use runtime::*;
