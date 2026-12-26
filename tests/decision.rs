//! `anyr decision` against a local scripted server.

mod common;
use common::{run, serve};

/// Scripts branch on the exit code, as with every other command (src/exit.rs).
#[test]
fn http_failures_map_to_the_documented_exit_codes() {
    for (status, code) in [(401, 3), (402, 4), (429, 6)] {
        let (base, _rx) = serve(vec![(status, r#"{"error":{"message":"nope"}}"#.into())]);
        let (got, _, err) = run(
            &base,
            &[
                "decision",
                "--model",
                "typesafe/jev",
                "--state",
                "s",
                "--questions",
                r#"{"q":{"type":"noul"}}"#,
            ],
            None,
        );
        assert_eq!(got, code, "HTTP {status}: {err}");
        assert!(err.contains("nope"), "{err}");
    }
}
