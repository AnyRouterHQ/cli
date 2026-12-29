//! The OS sandbox every agent runs in. The agent may read the shared
//! folder, its own home and the system files a program needs to start
//! (programs and libraries under /usr, the resolver and TLS roots in /etc,
//! /dev/null and the like). It may write only its home. Your home folder,
//! other folders, temp dirs, /usr/local's and Homebrew's etc and var, and
//! other processes' /proc are closed to it. No file the daemon has open
//! passes to it: every descriptor above stderr closes when it starts.
//!
//! Linux uses Landlock (version 3, Linux 6.2, or newer), macOS
//! `sandbox-exec`. Where neither can be applied no agent starts: [`check`]
//! fails and so does [`command`].
//!
//! This confines files, not what runs (ask mode is what refuses commands),
//! and keeps the agent off this user's local services over a Unix socket
//! (TCP, 127.0.0.1 included, stays reachable): on Linux a seccomp
//! filter refuses new Unix sockets (Landlock does not cover connecting to
//! one by path: the session bus, systemd --user, gpg-agent and a rootless
//! Docker could start a program outside the sandbox), and the macOS
//! profile lets sockets reach only IP and the resolver.
//! Neither hides that a path exists: the agent can still stat a file by
//! its exact name, but not open it or list the folder it is in.

use std::path::Path;
use std::process::Command;

/// Refuse with a message that says what is missing and that nothing runs.
fn refused(why: &str) -> String {
    format!("could not confine the agent to the shared folder: {why}. No session starts until it can be")
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::File;
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::path::Path;

    // linux/landlock.h
    const EXECUTE: u64 = 1 << 0;
    const WRITE_FILE: u64 = 1 << 1;
    const READ_FILE: u64 = 1 << 2;
    const READ_DIR: u64 = 1 << 3;
    const TRUNCATE: u64 = 1 << 14;
    const IOCTL_DEV: u64 = 1 << 15;
    const CREATE_RULESET_VERSION: u32 = 1;
    /// Since ABI 6: no connecting to abstract Unix sockets made outside the
    /// sandbox, and no signals to processes outside it.
    const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
    const SCOPE_SIGNAL: u64 = 1 << 1;
    /// Below ABI 3 Landlock cannot stop truncate, so any file this user can
    /// write could be emptied.
    const MIN_ABI: i64 = 3;
    const RULE_PATH_BENEATH: u32 = 1;
    /// Rights a rule on a file (not a folder) may carry.
    const FILE_RIGHTS: u64 = EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE | IOCTL_DEV;
    const READ: u64 = READ_FILE | READ_DIR;

    /// Read and run: programs and their libraries. /usr is added entry by
    /// entry (see [`ruleset`]), so /usr/local/etc and /usr/local/var stay out.
    const PROGRAMS: &[&str] = &["/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32"];
    /// Read only: the loader cache, the resolver, users and groups, the
    /// clock, TLS roots. A link (resolv.conf, often) is followed to its file.
    const SYSTEM: &[&str] = &[
        "/etc/ld.so.cache",
        "/etc/resolv.conf",
        "/etc/hosts",
        "/etc/host.conf",
        "/etc/nsswitch.conf",
        "/etc/gai.conf",
        "/etc/passwd",
        "/etc/group",
        "/etc/localtime",
        "/etc/ssl",
        "/etc/pki",
        "/etc/ca-certificates",
    ];
    const DEVICES: &[&str] = &["/dev/null", "/dev/zero", "/dev/random", "/dev/urandom"];

    /// `struct landlock_ruleset_attr`: the kernel reads only as many bytes
    /// as it is told, so ABI 1 to 5 get the first field alone.
    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }

    #[repr(C, packed)]
    struct PathBeneath {
        allowed_access: u64,
        parent_fd: i32,
    }

    /// The Landlock ABI this kernel offers.
    pub(super) fn abi() -> Result<i64, String> {
        let v = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<RulesetAttr>(),
                0usize,
                CREATE_RULESET_VERSION,
            )
        };
        if v >= MIN_ABI {
            return Ok(v);
        }
        if v >= 1 {
            return Err(super::refused(&format!(
                "this kernel has Landlock {v}; anyr needs {MIN_ABI} (Linux 6.2 or newer)"
            )));
        }
        Err(super::refused(
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EOPNOTSUPP) => {
                    "Landlock is turned off in this kernel (add landlock to the lsm= boot option)"
                }
                _ => "this kernel has no Landlock (anyr needs Linux 6.2 or newer)",
            },
        ))
    }

    /// Every file-system right the ABI knows, so whatever no rule grants is
    /// denied: v1 has 13, v2 adds REFER, v3 TRUNCATE, v5 IOCTL_DEV.
    pub(super) fn handled(abi: i64) -> u64 {
        let mut all = (1 << 13) - 1;
        for (since, bit) in [(2, 13), (3, 14), (5, 15)] {
            if abi >= since {
                all |= 1 << bit;
            }
        }
        all
    }

    fn add(ruleset: &OwnedFd, path: &Path, access: u64, dir_only: bool) -> Result<(), String> {
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).custom_flags(
            libc::O_PATH
                | if dir_only {
                    libc::O_DIRECTORY | libc::O_NOFOLLOW
                } else {
                    0
                },
        );
        let f: File = opts
            .open(path)
            .map_err(|e| super::refused(&format!("could not open {}: {e}", path.display())))?;
        let is_dir = f.metadata().map(|m| m.is_dir()).unwrap_or(false);
        let rule = PathBeneath {
            allowed_access: if is_dir { access } else { access & FILE_RIGHTS },
            parent_fd: f.as_raw_fd(),
        };
        let r = unsafe {
            libc::syscall(
                libc::SYS_landlock_add_rule,
                ruleset.as_raw_fd(),
                RULE_PATH_BENEATH,
                &rule as *const PathBeneath,
                0u32,
            )
        };
        if r != 0 {
            let e = std::io::Error::last_os_error();
            return Err(super::refused(&format!(
                "Landlock refused the rule for {}: {e}",
                path.display()
            )));
        }
        Ok(())
    }

    /// Each entry of `dir` but `skip`. A link is left out: its target, if
    /// it is in `dir`, has a rule of its own, and one that points elsewhere
    /// must not open that place.
    fn add_entries(
        ruleset: &OwnedFd,
        dir: &Path,
        skip: &[&str],
        access: u64,
    ) -> Result<(), String> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Ok(());
        };
        for e in entries.flatten() {
            let link = e.file_type().map(|t| t.is_symlink()).unwrap_or(true);
            if !link && !skip.iter().any(|s| e.file_name() == *s) {
                add(ruleset, &e.path(), access, false)?;
            }
        }
        Ok(())
    }

    /// The ruleset for one agent, built here in the parent: the child only
    /// calls `landlock_restrict_self` on it, which allocates nothing.
    pub(super) fn ruleset(agent: &Path, folder: &Path, home: &Path) -> Result<OwnedFd, String> {
        let abi = abi()?;
        let all = handled(abi);
        let attr = RulesetAttr {
            handled_access_fs: all,
            handled_access_net: 0,
            scoped: SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL,
        };
        let size = if abi >= 6 {
            std::mem::size_of::<RulesetAttr>()
        } else {
            std::mem::size_of::<u64>()
        };
        let fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &attr as *const RulesetAttr,
                size,
                0u32,
            )
        };
        if fd < 0 {
            let e = std::io::Error::last_os_error();
            return Err(super::refused(&format!("Landlock refused a ruleset: {e}")));
        }
        let ruleset = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        add(&ruleset, agent, READ_FILE | EXECUTE, false)?;
        add(&ruleset, folder, READ, true)?;
        add(&ruleset, home, all, true)?;
        add_entries(&ruleset, Path::new("/usr"), &["local"], READ | EXECUTE)?;
        add_entries(
            &ruleset,
            Path::new("/usr/local"),
            &["etc", "var"],
            READ | EXECUTE,
        )?;
        let optional = PROGRAMS
            .iter()
            .map(|p| (*p, READ | EXECUTE))
            .chain(SYSTEM.iter().map(|p| (*p, READ)))
            .chain(
                DEVICES
                    .iter()
                    .map(|p| (*p, READ_FILE | WRITE_FILE | TRUNCATE | IOCTL_DEV)),
            );
        for (p, access) in optional {
            if Path::new(p).exists() {
                add(&ruleset, Path::new(p), access & all, false)?;
            }
        }
        Ok(ruleset)
    }

    // linux/audit.h, linux/seccomp.h
    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xC000_00B7;
    /// x32 numbers reach the same kernel under the same arch value.
    #[cfg(target_arch = "x86_64")]
    const X32_SYSCALL_BIT: u32 = 0x4000_0000;
    const NR: u32 = 0;
    const ARCH_AT: u32 = 4;
    /// The low half of an argument (both CPUs are little-endian).
    const fn arg(i: u32) -> u32 {
        16 + 8 * i
    }

    fn stmt(code: u32, k: u32) -> libc::sock_filter {
        libc::sock_filter {
            code: code as u16,
            jt: 0,
            jf: 0,
            k,
        }
    }

    fn jump(code: u32, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
        libc::sock_filter {
            code: code as u16,
            jt,
            jf,
            k,
        }
    }

    /// Landlock does not cover connecting to a Unix socket by path, so the
    /// agent could reach the session bus, systemd --user, gpg-agent or a
    /// rootless Docker, and some of them start programs outside the sandbox.
    /// This filter refuses `socket(AF_UNIX)` and every `socketpair` but a
    /// stream or seqpacket one, which talks only to itself (an end of a
    /// datagram pair, which SOCK_RAW also makes, can `sendto` any named
    /// socket). io_uring could open a socket past the filter,
    /// so it reads as missing. Another CPU mode (i386, x32) would number
    /// syscalls differently and is killed.
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    pub(super) fn filter() -> Result<Vec<libc::sock_filter>, String> {
        use libc::{BPF_ABS, BPF_ALU, BPF_AND, BPF_JEQ, BPF_JMP, BPF_K, BPF_LD, BPF_RET, BPF_W};
        let ld = |at| stmt(BPF_LD | BPF_W | BPF_ABS, at);
        let ret = |v| stmt(BPF_RET | BPF_K, v);
        let eq = |k: i64, jt, jf| jump(BPF_JMP | BPF_JEQ | BPF_K, k as u32, jt, jf);
        let kill = libc::SECCOMP_RET_KILL_PROCESS;
        let allow = libc::SECCOMP_RET_ALLOW;
        let refuse = libc::SECCOMP_RET_ERRNO | libc::EACCES as u32;
        let missing = libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32;
        let mut f = vec![ld(ARCH_AT), eq(ARCH as i64, 1, 0), ret(kill), ld(NR)];
        #[cfg(target_arch = "x86_64")]
        f.extend([
            jump(BPF_JMP | libc::BPF_JGE | BPF_K, X32_SYSCALL_BIT, 0, 1),
            ret(kill),
        ]);
        f.extend([
            eq(libc::SYS_io_uring_setup, 0, 1),
            ret(missing),
            eq(libc::SYS_socket, 2, 0),
            eq(libc::SYS_socketpair, 5, 0),
            ret(allow),
            // socket(domain, ..)
            ld(arg(0)),
            eq(libc::AF_UNIX as i64, 0, 1),
            ret(refuse),
            ret(allow),
            // socketpair(domain, type | flags, ..)
            ld(arg(1)),
            stmt(BPF_ALU | BPF_AND | BPF_K, 0xF),
            eq(libc::SOCK_STREAM as i64, 2, 0),
            eq(libc::SOCK_SEQPACKET as i64, 1, 0),
            ret(refuse),
            ret(allow),
        ]);
        Ok(f)
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    pub(super) fn filter() -> Result<Vec<libc::sock_filter>, String> {
        Err(super::refused(
            "anyr's syscall filter knows only x86_64 and aarch64",
        ))
    }

    /// In the child, after fork: no new privileges, the ruleset, every
    /// descriptor above stderr closes at exec (std's own error pipe already
    /// does), so none the daemon inherited reaches the agent, and last the
    /// syscall filter. Only syscalls here, nothing allocates.
    pub(super) fn restrict(ruleset: &OwnedFd, filter: &[libc::sock_filter]) -> std::io::Result<()> {
        unsafe {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::syscall(libc::SYS_landlock_restrict_self, ruleset.as_raw_fd(), 0u32) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let flags = libc::CLOSE_RANGE_CLOEXEC as libc::c_uint;
            if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, flags) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let prog = libc::sock_fprog {
                len: filter.len() as u16,
                filter: filter.as_ptr() as *mut libc::sock_filter,
            };
            if libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &prog) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Deny by default; paths come in as parameters, so none is quoted here.
/// Read and run: system software and Homebrew, but not /usr/local's or
/// Homebrew's etc and var (databases, configs with passwords). Read: the
/// folder, /etc, the clock zones. Read and write: the agent's home. Stat
/// works anywhere. Sockets: IP and the system resolver only. The sysctl
/// list is Codex's (no kern.procargs2, which shows other processes' env).
#[cfg(target_os = "macos")]
const PROFILE: &str = r#"(version 1)
(deny default)
(allow process-fork)
(allow process-exec
  (literal (param "AGENT"))
  (subpath "/usr") (subpath "/bin") (subpath "/sbin") (subpath "/System")
  (subpath "/opt/homebrew") (subpath "/Library/Frameworks")
  (subpath "/Library/Developer/CommandLineTools"))
(allow signal (target same-sandbox))
(allow process-info* (target same-sandbox))
(allow sysctl-read
  (sysctl-name "hw.activecpu") (sysctl-name "hw.busfrequency_compat")
  (sysctl-name "hw.byteorder") (sysctl-name "hw.cacheconfig")
  (sysctl-name "hw.cachelinesize_compat") (sysctl-name "hw.cpufamily")
  (sysctl-name "hw.cpufrequency_compat") (sysctl-name "hw.cputype")
  (sysctl-name "hw.l1dcachesize_compat") (sysctl-name "hw.l1icachesize_compat")
  (sysctl-name "hw.l2cachesize_compat") (sysctl-name "hw.l3cachesize_compat")
  (sysctl-name "hw.logicalcpu_max") (sysctl-name "hw.machine") (sysctl-name "hw.model")
  (sysctl-name "hw.memsize") (sysctl-name "hw.ncpu") (sysctl-name "hw.nperflevels")
  (sysctl-name-prefix "hw.optional.arm.") (sysctl-name-prefix "hw.optional.armv8_")
  (sysctl-name "hw.packages") (sysctl-name "hw.pagesize_compat") (sysctl-name "hw.pagesize")
  (sysctl-name "hw.physicalcpu") (sysctl-name "hw.physicalcpu_max")
  (sysctl-name "hw.logicalcpu") (sysctl-name "hw.cpufrequency")
  (sysctl-name "hw.tbfrequency_compat") (sysctl-name "hw.vectorunit")
  (sysctl-name "machdep.cpu.brand_string") (sysctl-name "kern.argmax")
  (sysctl-name "kern.hostname") (sysctl-name "kern.maxfilesperproc")
  (sysctl-name "kern.maxproc") (sysctl-name "kern.osproductversion")
  (sysctl-name "kern.osrelease") (sysctl-name "kern.ostype")
  (sysctl-name "kern.osvariant_status") (sysctl-name "kern.osversion")
  (sysctl-name "kern.secure_kernel") (sysctl-name "kern.sysv.semmns")
  (sysctl-name "kern.usrstack64") (sysctl-name "kern.version")
  (sysctl-name "sysctl.proc_cputype") (sysctl-name "vm.loadavg")
  (sysctl-name-prefix "hw.perflevel") (sysctl-name-prefix "kern.proc.pgrp.")
  (sysctl-name-prefix "kern.proc.pid.") (sysctl-name-prefix "net.routetable."))
(allow file-read-metadata file-test-existence)
(allow file-read* file-map-executable
  (require-all
    (require-any (subpath "/usr") (subpath "/opt/homebrew"))
    (require-not (subpath "/usr/local/etc")) (require-not (subpath "/usr/local/var"))
    (require-not (subpath "/opt/homebrew/etc")) (require-not (subpath "/opt/homebrew/var"))))
(allow file-read* file-map-executable
  (literal (param "AGENT"))
  (subpath "/bin") (subpath "/sbin") (subpath "/System")
  (subpath "/Library/Apple") (subpath "/Library/Frameworks")
  (subpath "/Library/Developer/CommandLineTools")
  (subpath "/private/var/db/dyld") (subpath "/private/var/select"))
(allow file-read*
  (literal "/")
  (subpath "/private/etc") (subpath "/private/var/db/timezone")
  (literal "/dev/random") (literal "/dev/urandom")
  (subpath (param "FOLDER")))
(allow file-read* file-write* (subpath (param "HOME_DIR")))
(allow file-read* file-write-data file-ioctl
  (literal "/dev/null") (literal "/dev/zero"))
(allow mach-lookup
  (global-name "com.apple.system.opendirectoryd.libinfo")
  (global-name "com.apple.system.DirectoryService.libinfo_v1")
  (global-name "com.apple.system.opendirectoryd.membership")
  (global-name "com.apple.system.notification_center")
  (global-name "com.apple.system.logger")
  (global-name "com.apple.logd")
  (global-name "com.apple.trustd")
  (global-name "com.apple.trustd.agent")
  (global-name "com.apple.bsd.dirhelper")
  (global-name "com.apple.secinitd")
  (global-name "com.apple.SecurityServer")
  (global-name "com.apple.ocspd")
  (global-name "com.apple.networkd")
  (global-name "com.apple.dnssd.service")
  (global-name "com.apple.SystemConfiguration.DNSConfiguration")
  (global-name "com.apple.SystemConfiguration.configd"))
(allow ipc-posix-shm-read* (ipc-posix-name "apple.shm.notification_center"))
(allow system-socket)
(allow network-outbound (remote ip "*:*"))
(allow network-outbound (literal "/private/var/run/mDNSResponder"))
"#;

/// Fails, saying why, when this system cannot confine an agent.
pub(crate) fn check() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        linux::filter()?;
        linux::abi().map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        // Apply the profile once, so a macOS that no longer takes it is
        // found before a session, not during one.
        let dir = std::env::temp_dir();
        let ok = sandbox_exec(Path::new("/usr/bin/true"), &dir, &dir)
            .and_then(|mut c| {
                c.stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                c.status()
                    .map_err(|e| refused(&format!("{SANDBOX_EXEC}: {e}")))
            })?
            .success();
        if ok {
            Ok(())
        } else {
            Err(refused("sandbox-exec did not apply the profile"))
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Err(refused("this system has no sandbox anyr can use"))
    }
}

/// macOS has no close_range: mark every descriptor above stderr, up to the
/// open-file limit (read here, before the fork), to close at exec.
#[cfg(target_os = "macos")]
fn close_inherited(cmd: &mut Command) {
    use std::os::unix::process::CommandExt as _;
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    let max = if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } == 0 {
        lim.rlim_cur.min(1 << 20) as i32
    } else {
        1 << 20
    };
    unsafe {
        cmd.pre_exec(move || {
            for fd in 3..max {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            Ok(())
        })
    };
}

#[cfg(target_os = "macos")]
fn sandbox_exec(agent: &Path, folder: &Path, home: &Path) -> Result<Command, String> {
    if !Path::new(SANDBOX_EXEC).is_file() {
        return Err(refused(&format!("{SANDBOX_EXEC} is missing")));
    }
    let real = |p: &Path| {
        std::fs::canonicalize(p)
            .map(|r| r.display().to_string())
            .map_err(|e| refused(&format!("could not resolve {}: {e}", p.display())))
    };
    let mut cmd = Command::new(SANDBOX_EXEC);
    cmd.arg("-p")
        .arg(PROFILE)
        .arg("-D")
        .arg(format!("AGENT={}", real(agent)?))
        .arg("-D")
        .arg(format!("FOLDER={}", real(folder)?))
        .arg("-D")
        .arg(format!("HOME_DIR={}", real(home)?))
        .arg(agent);
    Ok(cmd)
}

/// `agent` started in the sandbox; add its arguments to the result.
/// `agent` must be resolved already: the sandbox lets it run by path.
pub(crate) fn command(agent: &Path, folder: &Path, home: &Path) -> Result<Command, String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt as _;
        let filter = linux::filter()?;
        let ruleset = linux::ruleset(agent, folder, home)?;
        let mut cmd = Command::new(agent);
        // The closure owns the ruleset fd, so it closes with the Command.
        unsafe { cmd.pre_exec(move || linux::restrict(&ruleset, &filter)) };
        Ok(cmd)
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = sandbox_exec(agent, folder, home)?;
        close_inherited(&mut cmd);
        Ok(cmd)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (agent, folder, home);
        Err(refused("this system has no sandbox anyr can use"))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::linux::handled;

    #[test]
    fn every_right_of_the_abi_is_handled() {
        assert_eq!(handled(1), (1 << 13) - 1);
        assert_eq!(handled(2), (1 << 14) - 1);
        assert_eq!(handled(4), (1 << 15) - 1);
        assert_eq!(handled(6), (1 << 16) - 1);
    }
}
