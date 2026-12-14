//! The launch self-test. Privacy mode only counts as on when, from inside the
//! sandbox, the local model answers and every probed outside host is
//! unreachable. Anything unclear is a failure: it fails closed.

use super::model::PORT;

/// Hosts the agents or the tooling around them might call.
pub const EXTERNAL_HOSTS: &[&str] = &[
    "api.anthropic.com",
    "api.openai.com",
    "anyrouter.dev",
    "huggingface.co",
    "registry.npmjs.org",
    "models.dev",
    "github.com",
];

/// A shell script for the sandbox. It prints `LOCAL ok|fail`, then one
/// `EXT <host> blocked|reachable` per host. curl exit codes 6 (no DNS),
/// 7 (no connect) and 28 (timeout) count as blocked; anything else, a
/// successful or even a half-open connection, counts as reachable.
pub fn script() -> String {
    let mut s = String::from("command -v curl >/dev/null 2>&1 || { echo NOCURL; exit 0; }\n");
    s.push_str(&format!(
        "if curl -fsS -m 5 -H \"Authorization: Bearer $ANYR_TOKEN\" http://127.0.0.1:{PORT}/v1/models >/dev/null 2>&1; then echo LOCAL ok; else echo LOCAL fail; fi\n"
    ));
    for h in EXTERNAL_HOSTS {
        s.push_str(&format!(
            "curl -sS -m 5 -o /dev/null https://{h}/ >/dev/null 2>&1; rc=$?; case $rc in 6|7|28) echo EXT {h} blocked;; *) echo EXT {h} reachable;; esac\n"
        ));
    }
    s
}

/// Ok only when the local model answered and every host is explicitly blocked.
pub fn evaluate(output: &str) -> Result<(), String> {
    if output.lines().any(|l| l.trim() == "NOCURL") {
        return Err("self-test could not run: curl is missing in the sandbox image".into());
    }
    let mut problems = Vec::new();
    if !output.lines().any(|l| l.trim() == "LOCAL ok") {
        problems.push("the local model server did not answer".to_string());
    }
    for h in EXTERNAL_HOSTS {
        let want_blocked = format!("EXT {h} blocked");
        if !output.lines().any(|l| l.trim() == want_blocked) {
            let reachable = output
                .lines()
                .any(|l| l.trim() == format!("EXT {h} reachable"));
            problems.push(if reachable {
                format!("{h} is reachable")
            } else {
                format!("{h} was not probed")
            });
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!("privacy self-test failed: {}", problems.join("; ")))
    }
}

#[cfg(test)]
pub fn healthy_output() -> String {
    let mut s = String::from("LOCAL ok\n");
    for h in EXTERNAL_HOSTS {
        s.push_str(&format!("EXT {h} blocked\n"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_when_local_ok_and_everything_else_blocked() {
        assert!(evaluate(&healthy_output()).is_ok());
    }

    #[test]
    fn fails_when_any_host_is_reachable() {
        let out = healthy_output().replace(
            "EXT api.anthropic.com blocked",
            "EXT api.anthropic.com reachable",
        );
        let e = evaluate(&out).unwrap_err();
        assert!(e.contains("api.anthropic.com is reachable"), "{e}");
    }

    #[test]
    fn fails_closed_on_missing_lines_and_empty_output() {
        assert!(evaluate("").is_err());
        let out = healthy_output().replace("EXT models.dev blocked\n", "");
        assert!(evaluate(&out)
            .unwrap_err()
            .contains("models.dev was not probed"));
    }

    #[test]
    fn fails_when_the_local_model_is_down() {
        let out = healthy_output().replace("LOCAL ok", "LOCAL fail");
        assert!(evaluate(&out).unwrap_err().contains("local model"));
    }

    #[test]
    fn missing_curl_is_a_failure_not_a_pass() {
        assert!(evaluate("NOCURL\n")
            .unwrap_err()
            .contains("curl is missing"));
    }

    #[test]
    fn script_probes_every_host_and_the_local_port() {
        let s = script();
        for h in EXTERNAL_HOSTS {
            assert!(s.contains(&format!("https://{h}/")));
        }
        assert!(s.contains("127.0.0.1:8000/v1/models"));
    }
}
