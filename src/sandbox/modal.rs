//! Modal adapter: the only provider with a hard egress block (`block_network`),
//! region pinning and documented retention.
//!
//! Modal has no REST API and no Rust SDK; its Python, JS and Go SDKs speak
//! gRPC. The lightest path for a Rust CLI is a small JS helper on libmodal
//! (the `modal` npm package), started once per call with JSON over stdin and
//! stdout. Python is not needed. The helper is embedded in the binary and
//! written to the cache dir on first use. See docs/sandbox.md.
//!
//! Credentials: MODAL_TOKEN_ID and MODAL_TOKEN_SECRET from the environment,
//! handed to the helper's own environment, never written to disk or argv.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

use super::cost;
use super::{Caps, ExecOut, Info, Sandbox, Spec};

fn helper_source() -> String {
    crate::help::doc("modal-helper")
}

pub struct Modal {
    env: BTreeMap<String, String>,
}

impl Modal {
    pub fn new(env: &BTreeMap<String, String>) -> Result<Modal, String> {
        Ok(Modal { env: env.clone() })
    }

    fn helper_dir(&self) -> Result<PathBuf, String> {
        let base = match self.env.get("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
            Some(x) => PathBuf::from(x),
            None => ["HOME", "USERPROFILE"]
                .iter()
                .find_map(|k| self.env.get(*k))
                .map(|h| PathBuf::from(h).join(".cache"))
                .ok_or("HOME is not set")?,
        };
        Ok(base.join("anyr").join("sandbox-modal"))
    }

    /// Credentials are checked before anything starts, and the message names
    /// the variables, not their values.
    fn credentials(&self) -> Result<(String, String), String> {
        let get = |k: &str| self.env.get(k).filter(|v| !v.is_empty()).cloned();
        match (get("MODAL_TOKEN_ID"), get("MODAL_TOKEN_SECRET")) {
            (Some(i), Some(s)) => Ok((i, s)),
            _ => Err(crate::exit::tag(
                crate::exit::AUTH,
                "set MODAL_TOKEN_ID and MODAL_TOKEN_SECRET (modal.com/settings/tokens); anyr never stores them",
            )),
        }
    }

    fn ensure_helper(&self) -> Result<PathBuf, String> {
        let dir = self.helper_dir()?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = dir.join("helper.mjs");
        let helper = helper_source();
        if std::fs::read_to_string(&path).ok().as_deref() != Some(helper.as_str()) {
            std::fs::write(&path, helper).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        if !dir.join("node_modules").join("modal").exists() {
            eprintln!(
                "installing the Modal JS SDK into {} (first run)",
                dir.display()
            );
            let ok = Command::new("npm")
                .args(["install", "--silent", "--no-audit", "--no-fund", "--prefix"])
                .arg(&dir)
                .arg("modal")
                .status()
                .map_err(|e| format!("npm is needed once to install the Modal SDK: {e}"))?
                .success();
            if !ok {
                return Err("npm install modal failed".into());
            }
        }
        Ok(path)
    }

    fn command(&self, op: &str) -> Result<Command, String> {
        let (id, secret) = self.credentials()?;
        let helper = self.ensure_helper()?;
        let mut c = Command::new("node");
        c.arg(&helper).arg(op).env_clear();
        for k in [
            "PATH",
            "HOME",
            "TERM",
            "MODAL_ENVIRONMENT",
            "MODAL_SERVER_URL",
        ] {
            if let Some(v) = self.env.get(k) {
                c.env(k, v);
            }
        }
        c.env("MODAL_TOKEN_ID", id)
            .env("MODAL_TOKEN_SECRET", secret);
        c.current_dir(helper.parent().unwrap_or(&PathBuf::from(".")));
        Ok(c)
    }

    fn call(&self, op: &str, req: &Value) -> Result<Value, String> {
        let mut child = self
            .command(op)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("node is needed for the Modal adapter: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("helper: no stdin")?;
        let body = req.to_string();
        let writer = std::thread::spawn(move || stdin.write_all(body.as_bytes()));
        let out = child
            .wait_with_output()
            .map_err(|e| format!("helper: {e}"))?;
        let _ = writer.join();
        if !out.status.success() {
            return Err(format!(
                "modal {op}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("modal {op}: bad helper reply: {e}"))
    }
}

impl Sandbox for Modal {
    fn name(&self) -> &'static str {
        "modal"
    }

    fn caps(&self) -> Caps {
        Caps {
            gpu: true,
            pty: true,
            snapshot: false,
            ports: true,
            egress_block: true,
        }
    }

    fn gpu_hourly_usd(&self, gpu: &str) -> Option<f64> {
        cost::modal_hourly_usd(gpu)
    }

    fn create(&mut self, spec: &Spec) -> Result<String, String> {
        let r = self.call(
            "create",
            &json!({
                "gpu": spec.gpu, "region": spec.region, "max_hours": spec.max_hours,
                "idle_stop_mins": spec.idle_stop_mins, "block_network": spec.block_network,
                "volume": spec.volume,
            }),
        )?;
        r["id"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| "modal create: no id in reply".into())
    }

    fn exec(
        &mut self,
        id: &str,
        argv: &[String],
        env: &BTreeMap<String, String>,
        stdin: &[u8],
    ) -> Result<ExecOut, String> {
        let r = self.call(
            "exec",
            &json!({"id": id, "argv": argv, "env": env, "stdin_b64": base64_encode(stdin)}),
        )?;
        let bytes = |k: &str| base64_decode(r[k].as_str().unwrap_or(""));
        Ok(ExecOut {
            code: r["code"].as_i64().unwrap_or(1) as i32,
            stdout: bytes("stdout_b64")?,
            stderr: bytes("stderr_b64")?,
        })
    }

    fn pty(
        &mut self,
        id: &str,
        argv: &[String],
        env: &BTreeMap<String, String>,
    ) -> Result<i32, String> {
        let req = json!({"id": id, "argv": argv, "env": env});
        // The request carries the model token, so it rides in the environment, not argv.
        let status = self
            .command("pty")?
            .env("ANYR_PTY_REQ", req.to_string())
            .status()
            .map_err(|e| format!("node is needed for the Modal adapter: {e}"))?;
        Ok(status.code().unwrap_or(1))
    }

    fn list(&mut self) -> Result<Vec<Info>, String> {
        let r = self.call("list", &json!({}))?;
        Ok(r["sandboxes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| {
                        Some(Info {
                            id: s["id"].as_str()?.to_string(),
                            gpu: s["gpu"].as_str().unwrap_or("-").to_string(),
                            started: s["started"].as_str().unwrap_or("-").to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn destroy(&mut self, id: &str) -> Result<(), String> {
        self.call("destroy", &json!({"id": id})).map(|_| ())
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

pub fn base64_decode(s: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for b in s.bytes().filter(|b| *b != b'=' && !b.is_ascii_whitespace()) {
        let v = B64
            .iter()
            .position(|c| *c == b)
            .ok_or("bad base64 from helper")? as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits & 0xff) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_every_padding_length() {
        for data in [
            &b""[..],
            b"a",
            b"ab",
            b"abc",
            b"abcd",
            &[0u8, 255, 128, 7, 9],
        ] {
            assert_eq!(base64_decode(&base64_encode(data)).unwrap(), data);
        }
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
    }

    #[test]
    fn missing_tokens_fail_before_anything_runs_and_never_echo_values() {
        let env = BTreeMap::from([("MODAL_TOKEN_ID".to_string(), "ak-secretid".to_string())]);
        let m = Modal::new(&env).unwrap();
        let e = m.credentials().unwrap_err();
        assert!(e.contains("MODAL_TOKEN_SECRET"));
        assert!(!e.contains("ak-secretid"));
    }

    #[test]
    fn caps_advertise_the_hard_egress_block() {
        let m = Modal::new(&BTreeMap::new()).unwrap();
        let c = m.caps();
        assert!(c.gpu && c.pty && c.egress_block && !c.snapshot);
    }
}
