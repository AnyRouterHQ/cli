fn main() {
    println!("cargo:rustc-env=ANYR_BUILD_TIME_UTC={}", utc_now());
    println!("cargo:rustc-check-cfg=cfg(anyr_foundation_model)");
    println!("cargo:rerun-if-changed=src/foundation_relay.swift");
    compile_foundation_helper();
    pack_help();
    shrink_linux_release();
}

/// Two linker settings that only change the size of anyr-linux-x86_64.
///
/// Drop `.eh_frame` and `.eh_frame_hdr` (431 KB, 11.7% of the stripped
/// anyr-linux-x86_64) from the binary. `[profile.release]` sets
/// `panic = "abort"`, so nothing ever unwinds, and the binary is stripped, so
/// a backtrace only has bare addresses to print. Release only: debug and test
/// builds unwind, and their panics must keep reporting. Cargo does not pass
/// the profile's panic strategy to build scripts, hence `PROFILE`; keep
/// `panic = "abort"` in `[profile.release]` or drop this.
///
/// Pack the relative relocations: a bitmap instead of 24 bytes for each of
/// 10,000 pointers (239 KB). The loader needs glibc 2.36 for that; the build
/// already needs 2.39 (setup.sh GLIBC_BASELINE).
///
/// `.gcc_except_table` (about 8 KB) is only read when a panic unwinds, and the
/// release build aborts instead: the same reason as `.eh_frame`.
fn shrink_linux_release() {
    let cfg = |key: &str| std::env::var(key).unwrap_or_default();
    if cfg("PROFILE") != "release"
        || cfg("CARGO_CFG_TARGET_OS") != "linux"
        || cfg("CARGO_CFG_TARGET_ARCH") != "x86_64"
        || cfg("CARGO_CFG_TARGET_ENV") != "gnu"
    {
        return;
    }
    let script = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR"))
        .join("discard-eh-frame.ld");
    std::fs::write(
        &script,
        "SECTIONS { /DISCARD/ : { *(.eh_frame) *(.eh_frame_hdr) *(.gcc_except_table) *(.gcc_except_table.*) } }\nINSERT BEFORE .text;\n",
    )
    .expect("write discard-eh-frame.ld");
    println!("cargo:rustc-link-arg-bins=-Wl,-T,{}", script.display());
    println!("cargo:rustc-link-arg-bins=-Wl,-z,pack-relative-relocs");
    // Drop libgcc_s when nothing in the link needs it. The release binary
    // defines the `_Unwind_*` names itself (`src/link_linux.rs`).
    println!("cargo:rustc-link-arg-bins=-Wl,--as-needed");
    // Keep those stand-ins out of the dynamic symbol table, so a library
    // loaded later (an NSS module, say) still binds to the real unwinder.
    let hide = script.with_file_name("hide-unwind.map");
    std::fs::write(&hide, "{ local: _Unwind_*; };\n").expect("write hide-unwind.map");
    println!(
        "cargo:rustc-link-arg-bins=-Wl,--version-script={}",
        hide.display()
    );
}

/// Deflate the long text pages (`assets/help/*.txt`: help, onboard prompts)
/// the agents guide and the skills into `$OUT_DIR/help.bin` as `name\0text\0` pairs;
/// `help::doc` inflates them on demand.
fn pack_help() {
    println!("cargo:rerun-if-changed=assets/help");
    println!("cargo:rerun-if-changed=assets/skills");
    println!("cargo:rerun-if-changed=docs/agents.md");
    println!("cargo:rerun-if-changed=assets/schema/outputs.json");
    println!("cargo:rerun-if-changed=src/sandbox/modal_helper.mjs");
    let mut pages: Vec<(String, String)> = std::fs::read_dir("assets/help")
        .expect("assets/help")
        .map(|entry| {
            let path = entry.expect("assets/help entry").path();
            let name = path
                .file_stem()
                .expect("page name")
                .to_string_lossy()
                .into_owned();
            // Same text as the string literals these pages came from, which
            // rustc reads with LF endings even from a CRLF checkout.
            let text = std::fs::read_to_string(&path).expect("help page");
            (name, text.replace("\r\n", "\n"))
        })
        .collect();
    pages.extend(
        std::fs::read_dir("assets/skills")
            .expect("assets/skills")
            .map(|entry| {
                let dir = entry.expect("assets/skills entry").path();
                let name = dir.file_name().expect("skill name").to_string_lossy();
                let text = std::fs::read_to_string(dir.join("SKILL.md")).expect("SKILL.md");
                (format!("skill/{name}"), text.replace("\r\n", "\n"))
            }),
    );
    pages.sort();
    pages.push((
        "agents".into(),
        std::fs::read_to_string("docs/agents.md").expect("docs/agents.md"),
    ));
    // Raw copies of these were a few KB each and are only read on one command.
    pages.push((
        "outputs".into(),
        std::fs::read_to_string("assets/schema/outputs.json").expect("outputs.json"),
    ));
    pages.push((
        "modal-helper".into(),
        std::fs::read_to_string("src/sandbox/modal_helper.mjs").expect("modal helper"),
    ));
    let mut raw = Vec::new();
    for (name, text) in &pages {
        assert!(!text.contains('\0'), "{name}: NUL in a help page");
        raw.extend_from_slice(name.as_bytes());
        raw.push(0);
        raw.extend_from_slice(text.as_bytes());
        raw.push(0);
    }
    let out = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("help.bin");
    std::fs::write(out, miniz_oxide::deflate::compress_to_vec(&raw, 10)).expect("write help.bin");
}

/// Embed the system-model helper on Apple Silicon only. The dylib is bytes
/// inside `anyr`, loaded at runtime when the OS can run it. Intel, Windows,
/// and Linux builds do not compile or advertise it.
///
/// A missing toolchain or a helper that will not compile must not fail the
/// build: warn and build without the helper. The relay then keeps the HTTP
/// (`fm serve`) path and never mentions the in-process model.
fn compile_foundation_helper() {
    let target = std::env::var("TARGET").unwrap_or_default();
    if target != "aarch64-apple-darwin" {
        return;
    }
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR");
    let dylib = std::path::Path::new(&out_dir).join("libanyrfm.dylib");
    let sdk = match xcrun(&["--sdk", "macosx", "--show-sdk-path"]) {
        Ok(sdk) => sdk,
        Err(err) => {
            println!("cargo:warning=building without the system model helper: {err}");
            return;
        }
    };
    if sdk.is_empty() {
        println!("cargo:warning=building without the system model helper: macOS SDK path is empty");
        return;
    }
    let mut cmd = std::process::Command::new("swiftc");
    cmd.args([
        "-emit-library",
        "-parse-as-library",
        "-swift-version",
        "5",
        "-module-name",
        "AnyrFm",
        "-target",
        "arm64-apple-macosx26.0",
        "-sdk",
        sdk.trim(),
        "-o",
    ])
    .arg(&dylib)
    .arg("src/foundation_relay.swift")
    .args([
        "-framework",
        "Foundation",
        "-Xlinker",
        "-weak_framework",
        "-Xlinker",
        "FoundationModels",
        "-Xlinker",
        "-rpath",
        "-Xlinker",
        "/usr/lib/swift",
    ]);
    if std::env::var("PROFILE").ok().as_deref() == Some("release") {
        cmd.arg("-O");
    }
    let output = match cmd.output() {
        Ok(output) => output,
        Err(err) => {
            println!(
                "cargo:warning=building without the system model helper: could not run swiftc: {err}"
            );
            return;
        }
    };
    if !output.status.success() {
        println!(
            "cargo:warning=building without the system model helper: swiftc failed\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    println!("cargo:rustc-cfg=anyr_foundation_model");
}

fn xcrun(args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("xcrun")
        .args(args)
        .output()
        .map_err(|err| format!("could not run xcrun: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "xcrun {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Build time as `YYYY-MM-DDTHH:MM:SSZ` (UTC), std-only — civil-from-days per
/// Howard Hinnant's algorithm. Stored in UTC; the CLI renders it in the
/// viewer's local timezone at runtime.
fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, mo, d, h, mi, s) = civil_from_unix(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// Split a unix timestamp into `(year, month, day, hour, minute, second)` in UTC.
pub fn civil_from_unix(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Shift the civil epoch so March is month 3; the year then starts in March.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    (y, mo as u32, d as u32, h as u32, mi as u32, s as u32)
}
