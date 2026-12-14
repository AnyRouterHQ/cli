//! `anyr sandbox up|attach|pull|down|ls`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::json;

use super::cost;
use super::flow::{self, UpOpts};
use super::model;
use super::privacy;
use super::sync;
use super::Sandbox;
use crate::cmd::dispatch::hint;
use crate::cmd::view::{print_json, print_table};
use crate::parse::{FlagValue, ParsedArgs};

pub const SUBCOMMANDS: &[&str] = &["up", "attach", "pull", "down", "ls"];

pub const FLAGS: &[&str] = &[
    "provider",
    "gpu",
    "model",
    "agent",
    "max-hours",
    "idle-stop",
    "region",
    "yes",
    "ok",
    "dry-run",
    "json",
    "apply",
    "out",
    "no-pull",
    "open-egress",
    "include-env",
];

const USAGE: &str = "Usage: {bin} sandbox up --gpu <gpu> --model <hf-id> [--agent claude|opencode] [--provider modal] [--region <r>] [--max-hours 4] [--idle-stop 20m] [--open-egress] [--include-env] [--dry-run] [--yes]\n       {bin} sandbox attach <id> | pull <id> [--apply] [--out <file>] | down <id> [--no-pull] | ls";

fn value<'a>(p: &'a ParsedArgs, name: &str) -> Option<&'a str> {
    match p.flags.get(name) {
        Some(FlagValue::Value(v)) => Some(v.as_str()),
        _ => None,
    }
}

fn need<'a>(p: &'a ParsedArgs, name: &str) -> Result<&'a str, String> {
    value(p, name).ok_or_else(|| hint(&format!("--{name} is required.\n{USAGE}")))
}

fn id_arg(p: &ParsedArgs) -> Result<&str, String> {
    match p.passthrough.get(1).map(String::as_str) {
        Some(id) if p.passthrough.len() == 2 => Ok(id),
        _ => Err(hint(USAGE)),
    }
}

/// 24 random bytes as hex: the per-launch bearer token of the model server.
fn random_token() -> Result<String, String> {
    let mut b = [0u8; 24];
    fill_random(&mut b).map_err(|e| format!("no randomness for the sandbox token: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

#[cfg(not(windows))]
fn fill_random(buf: &mut [u8]) -> std::io::Result<()> {
    use std::io::Read;
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(buf))
}

/// Windows has no `/dev/urandom`; ask the system RNG (CNG) directly.
#[cfg(windows)]
fn fill_random(buf: &mut [u8]) -> std::io::Result<()> {
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(algorithm: *mut u8, buf: *mut u8, len: u32, flags: u32) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x2;
    // SAFETY: `buf` is valid for `len` bytes; a null algorithm handle plus the
    // system-preferred flag is the documented way to use the default RNG.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "BCryptGenRandom: {status:#x}"
        )))
    }
}

pub fn run(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> Result<i32, String> {
    let Some(sub) = parsed.passthrough.first().map(String::as_str) else {
        return Err(hint(USAGE));
    };
    if !SUBCOMMANDS.contains(&sub) {
        return Err(hint(USAGE));
    }
    let provider = value(parsed, "provider").unwrap_or("modal");
    let mut sb = super::adapter(provider, env)?;
    match sub {
        "up" => up(sb.as_mut(), parsed, env),
        "attach" => flow::attach(sb.as_mut(), id_arg(parsed)?),
        "pull" => pull(sb.as_mut(), parsed, false),
        "down" => down(sb.as_mut(), parsed),
        _ => ls(sb.as_mut(), parsed),
    }
}

fn up_opts(
    sb: &dyn Sandbox,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<UpOpts, String> {
    if parsed.passthrough.len() != 1 {
        return Err(hint(USAGE));
    }
    let gpu = need(parsed, "gpu")?;
    let gpu = if sb.gpu_hourly_usd(gpu).is_some() {
        gpu.to_ascii_uppercase()
    } else {
        gpu.to_string()
    };
    Ok(UpOpts {
        gpu,
        model: need(parsed, "model")?.to_string(),
        agent: privacy::parse_agent(value(parsed, "agent").unwrap_or("claude"))
            .map_err(|e| hint(&e))?,
        region: value(parsed, "region").map(str::to_string),
        max_hours: cost::parse_max_hours(value(parsed, "max-hours")).map_err(|e| hint(&e))?,
        idle_mins: cost::parse_idle_mins(value(parsed, "idle-stop")).map_err(|e| hint(&e))?,
        privacy: !parsed.flag_true("open-egress"),
        workspace: Vec::new(),
        local_env: env.clone(),
        token: String::new(),
    })
}

fn up(
    sb: &mut dyn Sandbox,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let mut o = up_opts(sb, parsed, env)?;
    let est = flow::plan(sb, &o)?;
    let plan = json!({
        "provider": sb.name(), "gpu": o.gpu, "model": o.model, "agent": o.agent.id(),
        "region": o.region, "max_hours": o.max_hours, "idle_stop_mins": o.idle_mins,
        "privacy": o.privacy, "gpu_usd_per_hour": est.hourly, "max_gpu_usd": est.max_total,
    });
    eprintln!(
        "sandbox: {} on {}, model {}, agent {}",
        o.gpu,
        sb.name(),
        o.model,
        o.agent.id()
    );
    eprintln!(
        "cost: {}; idle stop after {} min",
        est.describe(),
        o.idle_mins
    );
    eprintln!(
        "privacy: {}",
        if o.privacy {
            "network blocked once the weights are cached; agent telemetry off; self-test must pass"
        } else {
            "OFF (--open-egress): the sandbox keeps internet access"
        }
    );
    if parsed.flag_true("dry-run") {
        if parsed.flag_true("json") {
            print_json(&plan);
        }
        return Ok(0);
    }
    if est.needs_confirm() {
        crate::api::confirm(parsed, &format!("Start it? {}.", est.describe()))?;
    }
    o.workspace = sync::pack(
        &std::env::current_dir().map_err(|e| e.to_string())?,
        parsed.flag_true("include-env"),
    )?;
    o.token = random_token()?;
    let id = flow::up(sb, &o, &mut |m| eprintln!("  {m}"))?;
    eprintln!("sandbox {id} is ready. Leave with the agent's exit; then: anyr sandbox pull {id} | down {id}");
    let code = flow::attach(sb, &id)?;
    eprintln!("sandbox {id} is still running (billing). anyr sandbox pull {id}, then anyr sandbox down {id}");
    Ok(code)
}

fn pull(sb: &mut dyn Sandbox, parsed: &ParsedArgs, quiet_if_empty: bool) -> Result<i32, String> {
    let id = id_arg(parsed)?;
    let patch = flow::pull(sb, id)?;
    if patch.is_empty() {
        if !quiet_if_empty {
            eprintln!("no changes in the sandbox");
        }
        return Ok(0);
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let path = match value(parsed, "out") {
        Some(p) => PathBuf::from(p),
        None => sync::default_patch_path(&cwd, id)?,
    };
    sync::write_patch(&path, &patch)?;
    let (files, add, del) = sync::patch_stat(&patch);
    eprintln!("{files} file(s), +{add} -{del}: {}", path.display());
    if parsed.flag_true("apply") {
        sync::apply_patch(&cwd, &path)?;
        eprintln!("applied to the working tree");
    } else {
        eprintln!(
            "working tree untouched; apply with: git apply {}",
            path.display()
        );
    }
    Ok(0)
}

fn down(sb: &mut dyn Sandbox, parsed: &ParsedArgs) -> Result<i32, String> {
    let id = id_arg(parsed)?.to_string();
    if !parsed.flag_true("no-pull") {
        // A failed pull aborts: destroying the sandbox would lose the work.
        pull(sb, parsed, true).map_err(|e| {
            format!("{e}\nnot destroyed; retry, or pass --no-pull to discard the work")
        })?;
    }
    sb.destroy(&id)?;
    eprintln!(
        "sandbox {id} destroyed (the weights volume {} stays)",
        model::VOLUME
    );
    Ok(0)
}

fn ls(sb: &mut dyn Sandbox, parsed: &ParsedArgs) -> Result<i32, String> {
    if parsed.passthrough.len() != 1 {
        return Err(hint(USAGE));
    }
    let rows = sb.list()?;
    if parsed.flag_true("json") {
        print_json(&json!(rows
            .iter()
            .map(|r| json!({"id": r.id, "gpu": r.gpu, "started": r.started}))
            .collect::<Vec<_>>()));
    } else if rows.is_empty() {
        println!("no running sandboxes");
    } else {
        let t: Vec<Vec<String>> = rows
            .into_iter()
            .map(|r| vec![r.id, r.gpu, r.started])
            .collect();
        print_table(&["id", "gpu", "started"], &t);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_cli_args;
    use crate::sandbox::fake::Fake;

    fn parse(args: &[&str]) -> ParsedArgs {
        let mut v = vec!["sandbox"];
        v.extend(args);
        parse_cli_args(v).unwrap()
    }

    #[test]
    fn up_flags_parse_into_options() {
        let p = parse(&[
            "up",
            "--gpu",
            "l4",
            "--model",
            "Qwen/Qwen2.5-Coder-7B-Instruct",
            "--agent",
            "opencode",
            "--max-hours",
            "2",
            "--idle-stop",
            "30m",
            "--region",
            "us-east",
            "--provider",
            "modal",
        ]);
        let o = up_opts(&Fake::new(), &p, &BTreeMap::new()).unwrap();
        assert_eq!(o.model, "Qwen/Qwen2.5-Coder-7B-Instruct");
        assert_eq!(o.agent, privacy::Agent::OpenCode);
        assert_eq!((o.max_hours, o.idle_mins), (2.0, 30));
        assert_eq!(o.region.as_deref(), Some("us-east"));
        assert_eq!(
            o.gpu, "l4",
            "fake prices only exact L4, so the name is kept"
        );
        assert!(o.privacy);
    }

    #[test]
    fn open_egress_is_the_only_way_to_turn_privacy_off() {
        let p = parse(&["up", "--gpu", "L4", "--model", "a/b", "--open-egress"]);
        assert!(!up_opts(&Fake::new(), &p, &BTreeMap::new()).unwrap().privacy);
    }

    #[test]
    fn missing_model_or_bad_agent_is_a_usage_error() {
        let p = parse(&["up", "--gpu", "L4"]);
        assert!(up_opts(&Fake::new(), &p, &BTreeMap::new())
            .expect_err("an error")
            .contains("--model is required"));
        let p = parse(&["up", "--gpu", "L4", "--model", "a/b", "--agent", "codex"]);
        assert!(up_opts(&Fake::new(), &p, &BTreeMap::new())
            .expect_err("an error")
            .contains("not supported"));
        let p = parse(&["up", "--gpu", "L4", "--model", "a/b", "--max-hours", "99"]);
        assert!(up_opts(&Fake::new(), &p, &BTreeMap::new()).is_err());
    }

    #[test]
    fn pull_and_down_need_exactly_one_id() {
        assert!(id_arg(&parse(&["pull"])).is_err());
        assert!(id_arg(&parse(&["pull", "a", "b"])).is_err());
        assert_eq!(id_arg(&parse(&["pull", "sb-1"])).unwrap(), "sb-1");
    }

    #[test]
    fn down_keeps_the_sandbox_when_the_pull_fails() {
        struct Broken(Fake);
        impl Sandbox for Broken {
            fn name(&self) -> &'static str {
                "broken"
            }
            fn caps(&self) -> super::super::Caps {
                self.0.caps()
            }
            fn gpu_hourly_usd(&self, g: &str) -> Option<f64> {
                self.0.gpu_hourly_usd(g)
            }
            fn create(&mut self, s: &super::super::Spec) -> Result<String, String> {
                self.0.create(s)
            }
            fn exec(
                &mut self,
                _: &str,
                _: &[String],
                _: &BTreeMap<String, String>,
                _: &[u8],
            ) -> Result<super::super::ExecOut, String> {
                Err("link down".into())
            }
            fn pty(
                &mut self,
                i: &str,
                a: &[String],
                e: &BTreeMap<String, String>,
            ) -> Result<i32, String> {
                self.0.pty(i, a, e)
            }
            fn list(&mut self) -> Result<Vec<super::super::Info>, String> {
                self.0.list()
            }
            fn destroy(&mut self, i: &str) -> Result<(), String> {
                self.0.destroy(i)
            }
        }
        let mut b = Broken(Fake::new());
        let e = down(&mut b, &parse(&["down", "sb-1"])).expect_err("an error");
        assert!(e.contains("not destroyed"), "{e}");
        assert!(b.0.log.iter().all(|l| !l.starts_with("destroy")));
        assert_eq!(
            down(&mut b, &parse(&["down", "sb-1", "--no-pull"])).unwrap(),
            0
        );
        assert!(b.0.log.iter().any(|l| l == "destroy sb-1"));
    }

    #[test]
    fn tokens_are_random_hex() {
        let (a, b) = (random_token().unwrap(), random_token().unwrap());
        assert_eq!(a.len(), 48);
        assert_ne!(a, b);
    }
}
