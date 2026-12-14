//! `anyr sandbox`: a coding agent whose workspace and model both live in a
//! cloud sandbox, so code and prompts stay on the user's own sandbox.
//!
//! One `Sandbox` trait, one adapter per provider. Everything the CLI does
//! (`flow`) talks to the trait only, so the fake adapter in the tests drives
//! the same code path as Modal. See docs/sandbox.md.

pub mod cli;
pub mod cost;
pub mod flow;
pub mod modal;
pub mod model;
pub mod privacy;
pub mod selftest;
pub mod sync;

#[cfg(test)]
pub mod fake;

use std::collections::BTreeMap;

/// What an adapter can do. `up` refuses a request the caps rule out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    pub gpu: bool,
    pub pty: bool,
    pub snapshot: bool,
    pub ports: bool,
    /// Can create a sandbox whose network is blocked for good (no way back).
    pub egress_block: bool,
}

/// Everything `create` needs. No secrets: those go per `exec`.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub gpu: Option<String>,
    pub region: Option<String>,
    pub max_hours: f64,
    pub idle_stop_mins: u32,
    /// Hard egress block, set at creation (Modal `block_network`).
    pub block_network: bool,
    /// Persistent volume mounted at `model::MODELS_DIR`.
    pub volume: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecOut {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl ExecOut {
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub id: String,
    pub gpu: String,
    pub started: String,
}

pub trait Sandbox {
    fn name(&self) -> &'static str;
    fn caps(&self) -> Caps;
    /// List price in USD per hour for a GPU name, when known.
    fn gpu_hourly_usd(&self, gpu: &str) -> Option<f64>;
    fn create(&mut self, spec: &Spec) -> Result<String, String>;
    /// Run a command to completion. `env` and `stdin` never reach argv.
    fn exec(
        &mut self,
        id: &str,
        argv: &[String],
        env: &BTreeMap<String, String>,
        stdin: &[u8],
    ) -> Result<ExecOut, String>;
    /// Run a command on the local terminal in a PTY; returns its exit code.
    fn pty(
        &mut self,
        id: &str,
        argv: &[String],
        env: &BTreeMap<String, String>,
    ) -> Result<i32, String>;
    fn list(&mut self) -> Result<Vec<Info>, String>;
    fn destroy(&mut self, id: &str) -> Result<(), String>;
}

/// Adapter by name. `fake` exists only in tests.
pub fn adapter(name: &str, env: &BTreeMap<String, String>) -> Result<Box<dyn Sandbox>, String> {
    match name {
        "modal" => Ok(Box::new(modal::Modal::new(env)?)),
        "e2b" | "vercel" | "cloudflare" | "boat" | "sail" | "runpod" | "daytona" => Err(format!(
            "provider \"{name}\" has no GPU sandbox adapter yet; see docs/sandbox.md. Use --provider modal"
        )),
        other => Err(format!(
            "unknown provider \"{other}\"; one of: {}",
            PROVIDERS.join(", ")
        )),
    }
}

pub const PROVIDERS: &[&str] = &["modal"];
