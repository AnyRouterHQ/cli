//! An installer runs in a scratch directory, never in the directory the user
//! launched anyr from.
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

/// `anyr agents install goose --yes` from `work`, with a fake `curl` that
/// prints an installer script. The script records where it ran and drops a
/// file there, as a real download does.
#[test]
fn an_installer_runs_in_a_scratch_directory_not_where_the_user_is() {
    // WHY: the Goose installer left a 57 MB tarball and tar_error.log in the
    // repository the user ran `anyr` from.
    let root = common::unique_temp_dir("anyr-install-cwd");
    let (bin, work, home) = (root.join("bin"), root.join("work"), root.join("home"));
    for dir in [&bin, &work, &home] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let ran_in = root.join("ran-in.txt");
    let curl = bin.join("curl");
    std::fs::write(
        &curl,
        format!(
            "#!/bin/sh\nprintf '%s\\n' 'pwd > {} && echo junk > download.tar'\n",
            ran_in.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .args(["agents", "install", "goose", "--yes"])
        .current_dir(&work)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", &home)
        .env("ANYROUTER_HOME", home.join(".anyrouter"))
        .env("ANYR_NO_UPDATE", "1")
        .output()
        .unwrap();

    let ran = std::fs::read_to_string(&ran_in).unwrap_or_else(|e| {
        panic!(
            "the installer never ran: {e}\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    let ran = std::path::PathBuf::from(ran.trim());
    let work = work.canonicalize().unwrap();
    assert_ne!(
        ran.canonicalize().ok(),
        Some(work.clone()),
        "ran in the user's directory"
    );
    // Not "the directory is empty": a coverage build drops a .profraw there.
    assert!(
        !work.join("download.tar").exists(),
        "the installer wrote its download into the user's directory"
    );
    assert!(
        !ran.exists(),
        "the scratch directory {ran:?} was not removed"
    );
    let _ = std::fs::remove_dir_all(&root);
}
