//! A save does not keep comments in config.yaml; the user is told once.

use std::process::{Command, Stdio};

mod common;

fn config_set(home: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("HOME", home)
        .env("ANYROUTER_HOME", home)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_CATALOG", "1")
        .env("ANYR_TELEMETRY", "0")
        .env("NO_COLOR", "1")
        .args(["config", "set"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_save_over_a_commented_config_says_the_comments_are_lost() {
    let home = common::unique_temp_dir("anyr-comments");
    let path = home.join("config.yaml");
    std::fs::write(&path, "# my notes\nactive_profile: default\n").unwrap();
    let said = config_set(&home, &["update.channel", "beta"]);
    assert_eq!(
        said.trim(),
        "Comments in config.yaml are not kept on save.",
        "{said}"
    );
    // Without comments there is nothing to say.
    let said = config_set(&home, &["update.channel", "stable"]);
    assert!(!said.contains("Comments"), "{said}");
}
