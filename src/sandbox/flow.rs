//! The adapter-independent flow behind `up`, `attach`, `pull` and `down`.
//! It only talks to the `Sandbox` trait.
//!
//! Privacy mode (the default) runs in two sandboxes because a hard network
//! block cannot be lifted: a warm-up sandbox with the network open downloads
//! the weights onto the volume and is destroyed; the run sandbox is created
//! with the network blocked, mounts the volume and serves it offline.

use std::collections::BTreeMap;

use super::cost::{self, Estimate};
use super::model;
use super::privacy::{self, Agent};
use super::selftest;
use super::sync;
use super::{Sandbox, Spec};

const SESSION_FILE: &str = "/tmp/anyr-session.json";

pub struct UpOpts {
    pub gpu: String,
    pub model: String,
    pub agent: Agent,
    pub region: Option<String>,
    pub max_hours: f64,
    pub idle_mins: u32,
    pub privacy: bool,
    /// The tar of the workspace, already built.
    pub workspace: Vec<u8>,
    /// Local env; only HF_TOKEN is read, and only for the download.
    pub local_env: BTreeMap<String, String>,
    /// Per-launch bearer token of the local model server.
    pub token: String,
}

impl std::fmt::Debug for UpOpts {
    // Hand-written: the token and the local env must never reach a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpOpts")
            .field("gpu", &self.gpu)
            .field("model", &self.model)
            .field("agent", &self.agent)
            .field("privacy", &self.privacy)
            .finish_non_exhaustive()
    }
}

fn sh(script: &str) -> Vec<String> {
    vec!["sh".into(), "-c".into(), script.into()]
}

/// Refuse what the adapter cannot do, then price the run. Nothing is created.
pub fn plan(sb: &dyn Sandbox, o: &UpOpts) -> Result<Estimate, String> {
    let caps = sb.caps();
    if !caps.gpu {
        return Err(format!(
            "provider {} has no GPU sandboxes; use --provider modal",
            sb.name()
        ));
    }
    if !caps.pty {
        return Err(format!("provider {} cannot attach a terminal", sb.name()));
    }
    if o.privacy && !caps.egress_block {
        return Err(format!(
            "provider {} cannot block the network, so privacy mode cannot be enforced; \
             use --provider modal, or pass --open-egress to accept that",
            sb.name()
        ));
    }
    model::validate_hf_id(&o.model)?;
    Ok(cost::estimate(sb.gpu_hourly_usd(&o.gpu), o.max_hours))
}

fn spec(o: &UpOpts, gpu: bool, block: bool, max_hours: f64) -> Spec {
    Spec {
        gpu: gpu.then(|| o.gpu.clone()),
        region: o.region.clone(),
        max_hours,
        idle_stop_mins: o.idle_mins,
        block_network: block,
        volume: model::VOLUME.into(),
    }
}

fn download(sb: &mut dyn Sandbox, id: &str, o: &UpOpts) -> Result<(), String> {
    let out = sb.exec(
        id,
        &model::download_argv(&o.model),
        &model::download_env(&o.local_env),
        b"",
    )?;
    if out.code != 0 {
        return Err(format!(
            "weight download failed (gated model? set HF_TOKEN): {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

fn run_ok(
    sb: &mut dyn Sandbox,
    id: &str,
    what: &str,
    argv: &[String],
    env: &BTreeMap<String, String>,
    stdin: &[u8],
) -> Result<super::ExecOut, String> {
    let out = sb.exec(id, argv, env, stdin)?;
    if out.code != 0 {
        return Err(format!(
            "{what} failed (exit {}): {}",
            out.code,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out)
}

/// Create, fill, serve and verify one sandbox. On any error the sandbox is destroyed.
pub fn up(sb: &mut dyn Sandbox, o: &UpOpts, log: &mut dyn FnMut(&str)) -> Result<String, String> {
    plan(sb, o)?;
    if o.privacy {
        log("warm-up: caching weights with the network open (no code uploaded)");
        let warm = sb.create(&spec(o, false, false, 1.0))?;
        let r = download(sb, &warm, o);
        let d = sb.destroy(&warm);
        r?;
        d?;
    }
    log(if o.privacy {
        "creating the sandbox with the network blocked"
    } else {
        "creating the sandbox (network open)"
    });
    let id = sb.create(&spec(o, true, o.privacy, o.max_hours))?;
    match start(sb, &id, o, log) {
        Ok(()) => Ok(id),
        Err(e) => {
            let cleanup = sb.destroy(&id);
            Err(match cleanup {
                Ok(()) => e,
                Err(c) => format!("{e}; and the sandbox {id} could not be destroyed, run: anyr sandbox down {id} ({c})"),
            })
        }
    }
}

fn start(
    sb: &mut dyn Sandbox,
    id: &str,
    o: &UpOpts,
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let mut token_env = BTreeMap::new();
    token_env.insert("ANYR_TOKEN".to_string(), o.token.clone());
    if !o.privacy {
        log("downloading weights");
        download(sb, id, o)?;
    }
    log("uploading the workspace");
    run_ok(
        sb,
        id,
        "workspace upload",
        &sh(&sync::unpack_script()),
        &BTreeMap::new(),
        &o.workspace,
    )?;
    let served = model::served_name(&o.model);
    let session = serde_json::json!({"agent": o.agent.id(), "served": served, "token": o.token, "privacy": o.privacy});
    run_ok(
        sb,
        id,
        "session setup",
        &sh(&format!("umask 077; cat > {SESSION_FILE}")),
        &BTreeMap::new(),
        session.to_string().as_bytes(),
    )?;
    log("starting the model server (first load can take minutes)");
    run_ok(
        sb,
        id,
        "model server",
        &sh(&model::start_script(&o.model, &served)),
        &token_env,
        b"",
    )?;
    if o.privacy {
        log("self-test: the agent must reach only the local model");
        let out = sb.exec(id, &sh(&selftest::script()), &token_env, b"")?;
        selftest::evaluate(&out.stdout_text())?;
    }
    Ok(())
}

fn session(sb: &mut dyn Sandbox, id: &str) -> Result<(Agent, String, String), String> {
    let out = run_ok(
        sb,
        id,
        "reading the session",
        &sh(&format!("cat {SESSION_FILE}")),
        &BTreeMap::new(),
        b"",
    )?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|_| format!("{id} is not an anyr sandbox (no session file)"))?;
    let field = |k: &str| {
        v[k].as_str()
            .map(str::to_string)
            .ok_or(format!("session file lacks {k}"))
    };
    Ok((
        privacy::parse_agent(&field("agent")?)?,
        field("served")?,
        field("token")?,
    ))
}

/// Run the agent in a PTY on the local terminal, in the synced workspace.
pub fn attach(sb: &mut dyn Sandbox, id: &str) -> Result<i32, String> {
    let (agent, served, token) = session(sb, id)?;
    let plan = privacy::launch_plan(agent, &served, &token);
    for (rel, content) in &plan.files {
        run_ok(
            sb,
            id,
            "agent config",
            &[
                "sh".into(),
                "-c".into(),
                "f=\"$HOME/$1\"; mkdir -p \"$(dirname \"$f\")\"; cat > \"$f\"".into(),
                "sh".into(),
                rel.clone(),
            ],
            &BTreeMap::new(),
            content.as_bytes(),
        )?;
    }
    let mut argv = sh(&format!("cd {} && exec \"$@\"", sync::WORK_DIR));
    argv.push("sh".into());
    argv.extend(plan.argv);
    sb.pty(id, &argv, &plan.env)
}

/// The patch of everything changed in the sandbox since upload.
pub fn pull(sb: &mut dyn Sandbox, id: &str) -> Result<Vec<u8>, String> {
    Ok(run_ok(
        sb,
        id,
        "pull",
        &sh(&sync::pull_script()),
        &BTreeMap::new(),
        b"",
    )?
    .stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::fake::Fake;

    fn opts(privacy: bool) -> UpOpts {
        UpOpts {
            gpu: "L4".into(),
            model: "Qwen/Qwen2.5-Coder-7B-Instruct".into(),
            agent: Agent::Claude,
            region: Some("us-east".into()),
            max_hours: 2.0,
            idle_mins: 20,
            privacy,
            workspace: b"tar-bytes".to_vec(),
            local_env: BTreeMap::from([
                ("HF_TOKEN".into(), "hf-secret".into()),
                ("MODAL_TOKEN_SECRET".into(), "modal-secret".into()),
            ]),
            token: "local-tok".into(),
        }
    }

    fn run(f: &mut Fake, o: &UpOpts) -> Result<String, String> {
        up(f, o, &mut |_| {})
    }

    #[test]
    fn privacy_up_warms_with_network_then_blocks_the_run_sandbox() {
        let mut f = Fake::new();
        let id = run(&mut f, &opts(true)).unwrap();
        assert_eq!(id, "sb-2");
        assert!(!f.specs[0].block_network);
        assert_eq!(f.specs[0].gpu, None);
        assert!(f.specs[1].block_network);
        assert_eq!(f.specs[1].gpu.as_deref(), Some("L4"));
        assert_eq!(f.specs[1].max_hours, 2.0);
        assert_eq!(f.specs[1].idle_stop_mins, 20);
        assert_eq!(f.live, vec!["sb-2".to_string()]);
        // Order: download, destroy warm-up, then upload, serve, self-test.
        let want = [
            "download",
            "destroy sb-1",
            "create sb-2",
            "unpack",
            "session-write",
            "serve",
            "selftest",
        ];
        let mut at = 0;
        for w in want {
            at += f.log[at..]
                .iter()
                .position(|l| l.contains(w))
                .unwrap_or_else(|| panic!("{w} missing in {:?}", f.log));
        }
    }

    #[test]
    fn hf_token_reaches_only_the_warmup_and_modal_secrets_never_leave() {
        let mut f = Fake::new();
        run(&mut f, &opts(true)).unwrap();
        let with_hf: Vec<_> = f
            .exec_envs
            .iter()
            .filter(|e| e.contains_key("HF_TOKEN"))
            .collect();
        assert_eq!(with_hf.len(), 1);
        assert!(f
            .exec_envs
            .iter()
            .all(|e| !e.contains_key("MODAL_TOKEN_SECRET")));
    }

    #[test]
    fn failed_selftest_destroys_the_sandbox_and_errors() {
        let mut f = Fake::new();
        f.selftest_output = f
            .selftest_output
            .replace("EXT github.com blocked", "EXT github.com reachable");
        let e = run(&mut f, &opts(true)).unwrap_err();
        assert!(e.contains("github.com is reachable"), "{e}");
        assert!(f.live.is_empty(), "sandbox left running: {:?}", f.live);
        assert!(f.log.last().unwrap().starts_with("destroy sb-2"));
    }

    #[test]
    fn privacy_is_refused_when_the_adapter_cannot_block_the_network() {
        let mut f = Fake::new();
        f.caps.egress_block = false;
        let e = run(&mut f, &opts(true)).unwrap_err();
        assert!(e.contains("cannot block the network"), "{e}");
        assert!(f.log.is_empty(), "nothing may be created: {:?}", f.log);
        // The explicit opt-out is allowed and skips the self-test.
        let mut o = opts(false);
        o.privacy = false;
        assert!(run(&mut f, &o).is_ok());
        assert!(!f.log.iter().any(|l| l.contains("selftest")));
        assert!(!f.specs[0].block_network);
    }

    #[test]
    fn caps_gate_gpu_and_pty() {
        let mut f = Fake::new();
        f.caps.gpu = false;
        assert!(run(&mut f, &opts(true)).unwrap_err().contains("no GPU"));
        let mut f = Fake::new();
        f.caps.pty = false;
        assert!(run(&mut f, &opts(true)).unwrap_err().contains("terminal"));
    }

    #[test]
    fn download_failure_stops_before_any_code_is_uploaded() {
        let mut f = Fake::new();
        f.fail_download = true;
        let e = run(&mut f, &opts(true)).unwrap_err();
        assert!(e.contains("weight download failed"), "{e}");
        assert!(!f.log.iter().any(|l| l.contains("unpack")));
        assert!(f.live.is_empty());
    }

    #[test]
    fn attach_runs_the_agent_in_a_pty_with_the_local_model_env() {
        let mut f = Fake::new();
        let id = run(&mut f, &opts(true)).unwrap();
        assert_eq!(attach(&mut f, &id).unwrap(), 0);
        let env = f.pty_env.last().unwrap();
        assert_eq!(env["ANTHROPIC_BASE_URL"], "http://127.0.0.1:8000");
        assert_eq!(env["ANTHROPIC_MODEL"], "qwen2.5-coder-7b-instruct");
        assert!(f.log.last().unwrap().contains("cd /work && exec"));
    }

    #[test]
    fn attach_to_a_foreign_sandbox_is_an_error() {
        let mut f = Fake::new();
        f.session = b"not json".to_vec();
        assert!(attach(&mut f, "sb-9")
            .unwrap_err()
            .contains("not an anyr sandbox"));
    }

    #[test]
    fn pull_returns_the_patch_bytes() {
        let mut f = Fake::new();
        f.pull_output = b"diff --git a/x b/x\n".to_vec();
        assert_eq!(pull(&mut f, "sb-1").unwrap(), b"diff --git a/x b/x\n");
    }
}
