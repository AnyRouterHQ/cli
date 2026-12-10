//! Offline adapter for tests: records every call and answers `exec` by what
//! the script does, so the real `flow` runs end to end without a cloud.

use std::collections::BTreeMap;

use super::{Caps, ExecOut, Info, Sandbox, Spec};

pub struct Fake {
    pub caps: Caps,
    pub log: Vec<String>,
    pub specs: Vec<Spec>,
    pub live: Vec<String>,
    /// What the privacy self-test script prints.
    pub selftest_output: String,
    pub pull_output: Vec<u8>,
    pub fail_download: bool,
    pub session: Vec<u8>,
    pub pty_env: Vec<BTreeMap<String, String>>,
    pub exec_envs: Vec<BTreeMap<String, String>>,
    next: u32,
}

impl Fake {
    pub fn new() -> Fake {
        Fake {
            caps: Caps {
                gpu: true,
                pty: true,
                snapshot: false,
                ports: true,
                egress_block: true,
            },
            log: Vec::new(),
            specs: Vec::new(),
            live: Vec::new(),
            selftest_output: super::selftest::healthy_output(),
            pull_output: Vec::new(),
            fail_download: false,
            session: Vec::new(),
            pty_env: Vec::new(),
            exec_envs: Vec::new(),
            next: 0,
        }
    }
}

fn ok(stdout: &[u8]) -> Result<ExecOut, String> {
    Ok(ExecOut {
        code: 0,
        stdout: stdout.to_vec(),
        stderr: Vec::new(),
    })
}

impl Default for Fake {
    fn default() -> Self {
        Self::new()
    }
}

impl Sandbox for Fake {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn caps(&self) -> Caps {
        self.caps
    }
    fn gpu_hourly_usd(&self, gpu: &str) -> Option<f64> {
        (gpu == "L4").then_some(0.74)
    }
    fn create(&mut self, spec: &Spec) -> Result<String, String> {
        self.next += 1;
        let id = format!("sb-{}", self.next);
        self.log.push(format!(
            "create {id} gpu={} block={}",
            spec.gpu.as_deref().unwrap_or("-"),
            spec.block_network
        ));
        self.specs.push(spec.clone());
        self.live.push(id.clone());
        Ok(id)
    }
    fn exec(
        &mut self,
        id: &str,
        argv: &[String],
        env: &BTreeMap<String, String>,
        stdin: &[u8],
    ) -> Result<ExecOut, String> {
        let script = argv.last().cloned().unwrap_or_default();
        self.exec_envs.push(env.clone());
        let kind = if script.contains("snapshot_download") {
            "download"
        } else if script.contains("vllm serve") {
            "serve"
        } else if script.contains("echo EXT") {
            "selftest"
        } else if script.contains("git diff --binary") {
            "pull"
        } else if script.contains("tar -xf -") {
            "unpack"
        } else if script.contains("> /tmp/anyr-session.json") {
            "session-write"
        } else if script.contains("cat /tmp/anyr-session.json") {
            "session-read"
        } else {
            "other"
        };
        self.log.push(format!("exec {id} {kind}"));
        match kind {
            "download" if self.fail_download => Ok(ExecOut {
                code: 1,
                stdout: vec![],
                stderr: b"401 gated".to_vec(),
            }),
            "selftest" => ok(self.selftest_output.clone().as_bytes()),
            "pull" => ok(&self.pull_output.clone()),
            "session-write" => {
                self.session = stdin.to_vec();
                ok(b"")
            }
            "session-read" => ok(&self.session.clone()),
            "unpack" => {
                assert!(!stdin.is_empty(), "workspace tar must be streamed on stdin");
                ok(b"")
            }
            _ => ok(b""),
        }
    }
    fn pty(
        &mut self,
        id: &str,
        argv: &[String],
        env: &BTreeMap<String, String>,
    ) -> Result<i32, String> {
        self.log.push(format!("pty {id} {}", argv.join(" ")));
        self.pty_env.push(env.clone());
        Ok(0)
    }
    fn list(&mut self) -> Result<Vec<Info>, String> {
        Ok(self
            .live
            .iter()
            .map(|id| Info {
                id: id.clone(),
                gpu: "L4".into(),
                started: "now".into(),
            })
            .collect())
    }
    fn destroy(&mut self, id: &str) -> Result<(), String> {
        self.log.push(format!("destroy {id}"));
        self.live.retain(|l| l != id);
        Ok(())
    }
}
