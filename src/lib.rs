//! AnyRouter native CLI library. Shared by the `anyr` binary and tests.

// First, so its `print!` and `println!` reach every module below.
#[macro_use]
pub mod out;

pub mod agents;
pub mod api;
pub mod artifact;
pub mod auth;
pub mod autoupdate;
pub mod buildinfo;
pub mod channel;
#[cfg(feature = "native")]
pub mod chat;
pub mod civil;
#[cfg(feature = "native")]
pub mod claude_settings;
pub mod cmd;
pub mod commands;
pub mod completion;
pub mod config;
pub mod counters;
pub mod crash;
pub mod demo;
pub mod exit;
pub mod help;
#[cfg(feature = "native")]
pub mod hosted;
pub mod http;
pub mod identity;
pub mod install;
pub mod key;
pub(crate) mod launch_cache;
pub(crate) mod launcher;
pub mod machine;
pub(crate) mod mcp_wiring;
pub mod onboard;
pub mod parse;
pub mod preflight;
pub mod publish;
pub mod registry;
#[cfg(feature = "native")]
pub mod relay;
pub mod report;
#[cfg(feature = "native")]
pub mod sandbox;
pub mod schema;
pub mod sort;
pub mod spawn;
pub mod spinner;
pub mod team;
pub mod telemetry;
pub mod term;
#[cfg(test)]
pub(crate) mod test_dir;
#[cfg(feature = "native")]
pub(crate) mod tls;
#[cfg(feature = "native")]
pub mod tui;
pub mod upgrade;

#[cfg(target_arch = "wasm32")]
pub mod wasm;

// Release linux gnu only: satisfy `_Unwind_*` so the binary does not need
// libgcc_s.so.1. Debug and test builds keep the real unwinder.
#[cfg(all(
    not(debug_assertions),
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu",
))]
mod link_linux;

pub use commands::run;
pub use config::{parse_config, serialize_config};
pub use parse::parse_cli_args;
pub use spawn::{build_tool_env, redact_value, render_dry_run};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The environment as anyr reads it. A name or value that is not UTF-8 is left
/// out (`std::env::vars` panics on one); an agent still inherits it unchanged.
pub fn env_vars() -> impl Iterator<Item = (String, String)> {
    std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
}
