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
//! This confines files, not what runs (ask mode is what refuses commands).
//! It also keeps the agent off this machine. On Linux a seccomp filter
//! refuses new Unix sockets (Landlock does not cover connecting to one by
//! path) and stops `connect`, `sendto`, `sendmsg` and `sendmmsg` for the
//! parent, which allows only the model gateway's resolved address and port
//! and port 53 to the system resolvers (`net`). Only TCP and UDP sockets
//! can be created, and `setsockopt` cannot name a peer or a source route.
//! On macOS the Seatbelt
//! profile names those same sockets and the system resolver. Where that
//! cannot be applied, no agent starts. Neither hides that a path exists:
//! the agent can still stat a file by its exact name, but not open it or
//! list the folder it is in.

use std::path::Path;
use std::process::Command;

/// Refuse with a message that says what is missing and that nothing runs.
pub(super) fn refused(why: &str) -> String {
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
    pub(super) const ARCH: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    pub(super) const ARCH: u32 = 0xC000_00B7;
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

    /// Unix sockets are a door out (the session bus, systemd --user, gpg-agent,
    /// rootless Docker). IP sockets are not free either: `connect`, `sendto`,
    /// `sendmsg` and `sendmmsg` stop for the parent, which allows only the
    /// model gateway and the resolvers ([`super::super::net`]). `socket` is
    /// only TCP or UDP over IPv4 or IPv6, default protocol or that protocol's
    /// own number: SCTP's `CONNECTX` setsockopt associates without `connect`,
    /// and MPTCP, UDP-Lite and ICMP are the same class of socket. `socketpair`
    /// is only a Unix stream or seqpacket, so a program can still talk to
    /// itself. `setsockopt` allows only the socket, IPv4, IPv6, TCP and UDP
    /// levels, and refuses options that name a peer, a source route, a device
    /// or a BPF program. io_uring, `ptrace`, `process_vm_readv` /
    /// `process_vm_writev` and `pidfd_getfd` are refused: the first opens a
    /// socket past this filter, and the others let the agent rewrite a
    /// trapped call or read the daemon's memory (its keys). A further
    /// seccomp filter is refused too, because a newer notify filter can
    /// `CONTINUE` over this one. Another CPU mode is killed.
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    pub(super) fn filter() -> Result<Vec<libc::sock_filter>, String> {
        const NOTIFY: u32 = 0x7fc0_0000;
        /// `linux/in.h`, not exported by the libc crate. Would retarget a socket.
        const IP_PROTOCOL: i32 = 52;
        let kill = libc::SECCOMP_RET_KILL_PROCESS;
        let allow = libc::SECCOMP_RET_ALLOW;
        let refuse = libc::SECCOMP_RET_ERRNO | libc::EACCES as u32;
        let missing = libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32;
        // `None` falls through to the next instruction. Jumps only go forward.
        let mut p = vec![
            Step::Ld(ARCH_AT),
            Step::Jeq(ARCH, Some("arch_ok"), None),
            Step::Label("arch_kill"),
            Step::Ret(kill),
            Step::Label("arch_ok"),
            Step::Ld(NR),
        ];
        #[cfg(target_arch = "x86_64")]
        p.extend([
            Step::Jge(X32_SYSCALL_BIT, Some("x32_kill"), Some("after_x32")),
            Step::Label("x32_kill"),
            Step::Ret(kill),
            Step::Label("after_x32"),
        ]);
        let stop = [
            (libc::SYS_ptrace, "denied"),
            (libc::SYS_process_vm_readv, "denied"),
            (libc::SYS_process_vm_writev, "denied"),
            (libc::SYS_pidfd_getfd, "denied"),
            (libc::SYS_seccomp, "denied"),
            (libc::SYS_bpf, "denied"),
            (libc::SYS_io_uring_setup, "enosys"),
            (libc::SYS_io_uring_enter, "enosys"),
            (libc::SYS_io_uring_register, "enosys"),
            (libc::SYS_connect, "notify"),
            (libc::SYS_sendto, "notify"),
            (libc::SYS_sendmsg, "notify"),
            (libc::SYS_sendmmsg, "notify"),
            (libc::SYS_socket, "do_socket"),
            (libc::SYS_socketpair, "do_pair"),
            (libc::SYS_setsockopt, "do_sockopt"),
        ];
        for (nr, dest) in stop {
            p.push(Step::Jeq(nr as u32, Some(dest), None));
        }
        // Every option here chooses a peer, a route or a program the trapped
        // calls would not see. Anything not listed under these five levels is
        // refused, which is what drops SCTP, MPTCP and kernel TLS.
        let socket_opts = [
            libc::SO_ATTACH_FILTER,
            libc::SO_DETACH_FILTER,
            libc::SO_LOCK_FILTER,
            libc::SO_ATTACH_BPF,
            libc::SO_ATTACH_REUSEPORT_CBPF,
            libc::SO_ATTACH_REUSEPORT_EBPF,
            libc::SO_DETACH_REUSEPORT_BPF,
            libc::SO_BINDTODEVICE,
            libc::SO_BINDTOIFINDEX,
            libc::SO_MARK,
            libc::SO_SNDBUFFORCE,
            libc::SO_RCVBUFFORCE,
        ];
        let tcp_opts = [
            libc::TCP_MD5SIG,
            libc::TCP_REPAIR,
            libc::TCP_REPAIR_QUEUE,
            libc::TCP_QUEUE_SEQ,
            libc::TCP_REPAIR_OPTIONS,
            libc::TCP_REPAIR_WINDOW,
            libc::TCP_ULP,
            libc::TCP_MD5SIG_EXT,
        ];
        let ip_opts = [
            libc::IP_HDRINCL,
            libc::IP_OPTIONS,
            libc::IP_FREEBIND,
            libc::IP_IPSEC_POLICY,
            libc::IP_XFRM_POLICY,
            libc::IP_TRANSPARENT,
            libc::IP_MULTICAST_IF,
            libc::IP_ADD_MEMBERSHIP,
            libc::IP_ADD_SOURCE_MEMBERSHIP,
            libc::MCAST_JOIN_GROUP,
            libc::MCAST_JOIN_SOURCE_GROUP,
            libc::IP_UNICAST_IF,
            IP_PROTOCOL,
        ];
        let ip6_opts = [
            libc::IPV6_2292HOPOPTS,
            libc::IPV6_2292DSTOPTS,
            libc::IPV6_2292RTHDR,
            libc::IPV6_NEXTHOP,
            libc::IPV6_IPSEC_POLICY,
            libc::IPV6_XFRM_POLICY,
            libc::IPV6_HDRINCL,
            libc::IPV6_ADD_MEMBERSHIP,
            libc::IPV6_JOIN_ANYCAST,
            libc::IPV6_HOPOPTS,
            libc::IPV6_RTHDRDSTOPTS,
            libc::IPV6_RTHDR,
            libc::IPV6_DSTOPTS,
            libc::IPV6_TRANSPARENT,
            libc::IPV6_UNICAST_IF,
            libc::IPV6_FREEBIND,
        ];
        p.extend([
            Step::Jeq(libc::SYS_prctl as u32, Some("do_prctl"), Some("allow")),
            Step::Label("do_socket"),
            Step::Ld(arg(0)),
            Step::Jeq(libc::AF_INET as u32, Some("socket_type"), None),
            Step::Jeq(libc::AF_INET6 as u32, Some("socket_type"), Some("denied")),
            Step::Label("socket_type"),
            Step::Ld(arg(1)),
            Step::AluAnd(0xF),
            Step::Jeq(libc::SOCK_STREAM as u32, Some("socket_stream"), None),
            Step::Jeq(
                libc::SOCK_DGRAM as u32,
                Some("socket_dgram"),
                Some("denied"),
            ),
            Step::Label("socket_stream"),
            Step::Ld(arg(2)),
            Step::Jeq(0, Some("allow"), None),
            Step::Jeq(libc::IPPROTO_TCP as u32, Some("allow"), Some("denied")),
            Step::Label("socket_dgram"),
            Step::Ld(arg(2)),
            Step::Jeq(0, Some("allow"), None),
            Step::Jeq(libc::IPPROTO_UDP as u32, Some("allow"), Some("denied")),
            Step::Label("do_pair"),
            Step::Ld(arg(0)),
            Step::Jeq(libc::AF_UNIX as u32, Some("pair_type"), Some("denied")),
            Step::Label("pair_type"),
            Step::Ld(arg(1)),
            Step::AluAnd(0xF),
            Step::Jeq(libc::SOCK_STREAM as u32, Some("pair_proto"), None),
            Step::Jeq(
                libc::SOCK_SEQPACKET as u32,
                Some("pair_proto"),
                Some("denied"),
            ),
            Step::Label("pair_proto"),
            Step::Ld(arg(2)),
            Step::Jeq(0, Some("allow"), Some("denied")),
            Step::Label("do_prctl"),
            Step::Ld(arg(0)),
            Step::Jeq(libc::PR_SET_SECCOMP as u32, Some("denied"), Some("allow")),
            Step::Label("do_sockopt"),
            Step::Ld(arg(1)),
            Step::Jeq(libc::SOL_SOCKET as u32, Some("opt_socket"), None),
            Step::Jeq(libc::IPPROTO_IP as u32, Some("opt_ip"), None),
            Step::Jeq(libc::IPPROTO_TCP as u32, Some("opt_tcp"), None),
            Step::Jeq(libc::IPPROTO_UDP as u32, Some("opt_udp"), None),
            Step::Jeq(libc::IPPROTO_IPV6 as u32, Some("opt_ip6"), Some("denied")),
            // No UDP option names a peer. Encapsulation still sends to the
            // address `connect` or `sendto` already checked.
            Step::Label("opt_udp"),
            Step::Ret(allow),
        ]);
        push_denied(&mut p, "opt_socket", &socket_opts);
        push_denied(&mut p, "opt_tcp", &tcp_opts);
        push_denied(&mut p, "opt_ip", &ip_opts);
        push_denied(&mut p, "opt_ip6", &ip6_opts);
        p.extend([
            Step::Label("notify"),
            Step::Ret(NOTIFY),
            Step::Label("enosys"),
            Step::Ret(missing),
            Step::Label("denied"),
            Step::Ret(refuse),
            Step::Label("allow"),
            Step::Ret(allow),
        ]);
        assemble(&p)
    }

    /// Load the option name and refuse each of `opts`; any other name is allowed.
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    fn push_denied(p: &mut Vec<Step>, label: &'static str, opts: &[i32]) {
        p.push(Step::Label(label));
        p.push(Step::Ld(arg(2)));
        let last = opts.len() - 1;
        for (i, opt) in opts.iter().enumerate() {
            p.push(Step::Jeq(
                *opt as u32,
                Some("denied"),
                if i == last { Some("allow") } else { None },
            ));
        }
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    pub(super) fn filter() -> Result<Vec<libc::sock_filter>, String> {
        Err(super::refused(
            "anyr's syscall filter knows only x86_64 and aarch64",
        ))
    }

    /// In the child, after fork: no new privileges, the ruleset, the syscall
    /// filter, then the listener fd handed to the parent with `write`/`read`
    /// (those are not trapped; `sendmsg` is). Every descriptor above stderr
    /// closes at exec. Only syscalls here, nothing allocates.
    pub(super) fn restrict(
        ruleset: &OwnedFd,
        filter: &[libc::sock_filter],
        watch: i32,
    ) -> std::io::Result<()> {
        unsafe {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::syscall(libc::SYS_landlock_restrict_self, ruleset.as_raw_fd(), 0u32) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let prog = libc::sock_fprog {
                len: filter.len() as u16,
                filter: filter.as_ptr() as *mut libc::sock_filter,
            };
            // SECCOMP_SET_MODE_FILTER, SECCOMP_FILTER_FLAG_NEW_LISTENER.
            let listener = libc::syscall(libc::SYS_seccomp, 1, 8u32, &prog);
            if listener < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let handed = super::super::net::hand_over(watch, listener as i32);
            libc::close(listener as i32);
            handed?;
            let flags = libc::CLOSE_RANGE_CLOEXEC as libc::c_uint;
            if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, flags) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    enum Step {
        Label(&'static str),
        Ld(u32),
        AluAnd(u32),
        /// `None` is the next instruction.
        Jeq(u32, Option<&'static str>, Option<&'static str>),
        Jge(u32, Option<&'static str>, Option<&'static str>),
        Ret(u32),
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    fn assemble(prog: &[Step]) -> Result<Vec<libc::sock_filter>, String> {
        use libc::{
            BPF_ABS, BPF_ALU, BPF_AND, BPF_JEQ, BPF_JGE, BPF_JMP, BPF_K, BPF_LD, BPF_RET, BPF_W,
        };
        use std::collections::BTreeMap;
        let mut at = BTreeMap::new();
        let mut pc = 0u32;
        for step in prog {
            if let Step::Label(name) = step {
                if at.insert(*name, pc).is_some() {
                    return Err(super::refused("the syscall filter repeats a label"));
                }
            } else {
                pc += 1;
            }
        }
        let hop = |from: u32, name: Option<&str>| -> Result<u8, String> {
            let Some(name) = name else {
                return Ok(0);
            };
            let to = *at
                .get(name)
                .ok_or_else(|| super::refused("the syscall filter jumps nowhere"))?;
            let delta = to as i32 - (from as i32 + 1);
            u8::try_from(delta).map_err(|_| super::refused("the syscall filter jump does not fit"))
        };
        let mut out = Vec::new();
        let mut pc = 0u32;
        for step in prog {
            match step {
                Step::Label(_) => {}
                Step::Ld(off) => {
                    out.push(stmt(BPF_LD | BPF_W | BPF_ABS, *off));
                    pc += 1;
                }
                Step::AluAnd(k) => {
                    out.push(stmt(BPF_ALU | BPF_AND | BPF_K, *k));
                    pc += 1;
                }
                Step::Jeq(k, jt, jf) => {
                    out.push(jump(
                        BPF_JMP | BPF_JEQ | BPF_K,
                        *k,
                        hop(pc, *jt)?,
                        hop(pc, *jf)?,
                    ));
                    pc += 1;
                }
                Step::Jge(k, jt, jf) => {
                    out.push(jump(
                        BPF_JMP | BPF_JGE | BPF_K,
                        *k,
                        hop(pc, *jt)?,
                        hop(pc, *jf)?,
                    ));
                    pc += 1;
                }
                Step::Ret(k) => {
                    out.push(stmt(BPF_RET | BPF_K, *k));
                    pc += 1;
                }
            }
        }
        Ok(out)
    }
}

#[cfg(target_os = "macos")]
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Deny by default; paths come in as parameters, so none is quoted here.
/// Read and run: system software and Homebrew, but not /usr/local's or
/// Homebrew's etc and var (databases, configs with passwords). Read: the
/// folder, /etc, the clock zones. Read and write: the agent's home. Stat
/// works anywhere. Sockets: the gateway, the resolvers, and mDNSResponder.
/// The sysctl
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
"#;

/// The profile plus the network allowlist for this gateway.
#[cfg(target_os = "macos")]
fn profile(gateway: Option<&str>) -> Result<String, String> {
    let policy = super::net::policy(gateway)?;
    Ok(format!("{PROFILE}{}", super::net::macos_network(&policy)))
}

/// Fails, saying why, when this system cannot confine an agent.
pub(crate) fn check() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        linux::filter()?;
        linux::abi()?;
        super::net::notify_ok()
    }
    #[cfg(target_os = "macos")]
    {
        // Apply the profile once, so a macOS that no longer takes it is
        // found before a session, not during one.
        let dir = std::env::temp_dir();
        let ok = sandbox_exec(Path::new("/usr/bin/true"), &dir, &dir, None)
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
fn sandbox_exec(
    agent: &Path,
    folder: &Path,
    home: &Path,
    gateway: Option<&str>,
) -> Result<Command, String> {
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
        .arg(profile(gateway)?)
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
pub(crate) fn command(
    agent: &Path,
    folder: &Path,
    home: &Path,
    gateway: Option<&str>,
) -> Result<Command, String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt as _;
        let policy = super::net::policy(gateway)?;
        super::net::notify_ok()?;
        let watch = super::net::Watch::start(policy)?;
        let sock = watch.child_fd();
        let parent_end = watch.parent_fd();
        let filter = linux::filter()?;
        let ruleset = linux::ruleset(agent, folder, home)?;
        let mut cmd = Command::new(agent);
        // The closure owns the ruleset and the watch socket, so both stay open
        // until the child has handed the listener over and this Command drops.
        unsafe {
            cmd.pre_exec(move || {
                // The child inherited the parent's end of the socketpair.
                libc::close(parent_end);
                // Own the watch socket for as long as this Command lives.
                let _keep = &watch;
                linux::restrict(&ruleset, &filter, sock)
            });
        }
        Ok(cmd)
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = sandbox_exec(agent, folder, home, gateway)?;
        close_inherited(&mut cmd);
        Ok(cmd)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (agent, folder, home, gateway);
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

    /// The classic BPF program really does stop connect. A wrong jump here
    /// lets the agent dial the machine, and the kernel will not say so.
    #[test]
    fn connect_sendto_and_unix_sockets_hit_the_right_action() {
        let prog = super::linux::filter().unwrap();
        let notify = 0x7fc0_0000;
        let allow = libc::SECCOMP_RET_ALLOW;
        let refuse = libc::SECCOMP_RET_ERRNO | libc::EACCES as u32;
        let missing = libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32;
        assert_eq!(run(&prog, libc::SYS_connect, [0, 0]), notify, "connect");
        assert_eq!(run(&prog, libc::SYS_sendto, [0, 0]), notify, "sendto");
        assert_eq!(run(&prog, libc::SYS_sendmsg, [0, 0]), notify, "sendmsg");
        assert_eq!(run(&prog, libc::SYS_sendmmsg, [0, 0]), notify, "sendmmsg");
        assert_eq!(
            run(
                &prog,
                libc::SYS_socket,
                [libc::AF_UNIX as u64, libc::SOCK_STREAM as u64]
            ),
            refuse,
            "unix socket"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_socket,
                [libc::AF_INET as u64, libc::SOCK_STREAM as u64]
            ),
            allow,
            "tcp default protocol"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_socket,
                [
                    libc::AF_INET as u64,
                    (libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK) as u64,
                    libc::IPPROTO_TCP as u64,
                ]
            ),
            allow,
            "explicit tcp"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_socket,
                [
                    libc::AF_INET as u64,
                    libc::SOCK_STREAM as u64,
                    libc::IPPROTO_SCTP as u64,
                ]
            ),
            refuse,
            "sctp"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_socket,
                [
                    libc::AF_INET as u64,
                    libc::SOCK_STREAM as u64,
                    libc::IPPROTO_MPTCP as u64,
                ]
            ),
            refuse,
            "mptcp"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_socket,
                [
                    libc::AF_INET6 as u64,
                    libc::SOCK_DGRAM as u64,
                    libc::IPPROTO_UDP as u64,
                ]
            ),
            allow,
            "udp"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_socket,
                [
                    libc::AF_INET as u64,
                    libc::SOCK_DGRAM as u64,
                    libc::IPPROTO_UDPLITE as u64,
                ]
            ),
            refuse,
            "udp-lite"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_socketpair,
                [libc::AF_UNIX as u64, libc::SOCK_STREAM as u64, 0]
            ),
            allow,
            "unix pair"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_socketpair,
                [libc::AF_INET as u64, libc::SOCK_STREAM as u64, 0]
            ),
            refuse,
            "inet pair"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_setsockopt,
                [0, libc::IPPROTO_TCP as u64, libc::TCP_NODELAY as u64]
            ),
            allow,
            "tcp nodelay"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_setsockopt,
                [0, libc::IPPROTO_SCTP as u64, 110]
            ),
            refuse,
            "sctp connectx"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_setsockopt,
                [0, libc::IPPROTO_TCP as u64, libc::TCP_REPAIR as u64]
            ),
            refuse,
            "tcp repair"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_setsockopt,
                [0, libc::SOL_SOCKET as u64, libc::SO_KEEPALIVE as u64]
            ),
            allow,
            "keepalive"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_setsockopt,
                [0, libc::SOL_SOCKET as u64, libc::SO_ATTACH_BPF as u64]
            ),
            refuse,
            "so_attach_bpf"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_setsockopt,
                [0, libc::IPPROTO_IP as u64, libc::IP_OPTIONS as u64]
            ),
            refuse,
            "ip options"
        );
        assert_eq!(
            run(&prog, libc::SYS_setsockopt, [0, 284, 1]),
            refuse,
            "sol_mptcp"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_socket,
                [
                    libc::AF_INET as u64,
                    libc::SOCK_SEQPACKET as u64,
                    libc::IPPROTO_SCTP as u64,
                ]
            ),
            refuse,
            "sctp seqpacket"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_socket,
                [
                    libc::AF_INET6 as u64,
                    libc::SOCK_STREAM as u64,
                    libc::IPPROTO_SCTP as u64,
                ]
            ),
            refuse,
            "sctp6"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_setsockopt,
                [0, libc::IPPROTO_IPV6 as u64, libc::IPV6_NEXTHOP as u64]
            ),
            refuse,
            "ipv6 nexthop"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_setsockopt,
                [0, libc::IPPROTO_IP as u64, libc::IP_TRANSPARENT as u64]
            ),
            refuse,
            "ip transparent"
        );
        assert_eq!(
            run(&prog, libc::SYS_io_uring_setup, [0, 0]),
            missing,
            "io_uring"
        );
        assert_eq!(run(&prog, libc::SYS_ptrace, [0, 0]), refuse, "ptrace");
        assert_eq!(run(&prog, libc::SYS_read, [0, 0]), allow, "read");
    }

    fn run<const N: usize>(prog: &[libc::sock_filter], nr: i64, args: [u64; N]) -> u32 {
        eval(prog, nr as u32, &args)
    }

    fn eval(prog: &[libc::sock_filter], nr: u32, args: &[u64]) -> u32 {
        let mut mem = [0u8; 64];
        mem[0..4].copy_from_slice(&nr.to_ne_bytes());
        mem[4..8].copy_from_slice(&super::linux::ARCH.to_ne_bytes());
        for (i, arg) in args.iter().enumerate() {
            let at = 16 + i * 8;
            mem[at..at + 8].copy_from_slice(&arg.to_ne_bytes());
        }
        let mut pc = 0usize;
        let mut a = 0u32;
        for _ in 0..prog.len() + 2 {
            let ins = prog[pc];
            let op = ins.code as u32;
            let k = ins.k;
            let class = op & 0x07;
            if class == libc::BPF_RET {
                return k;
            }
            if class == libc::BPF_LD {
                let off = k as usize;
                a = u32::from_ne_bytes(mem[off..off + 4].try_into().unwrap());
                pc += 1;
                continue;
            }
            if class == libc::BPF_ALU {
                a &= k;
                pc += 1;
                continue;
            }
            let take = if (op & 0xf0) == libc::BPF_JEQ {
                a == k
            } else {
                a >= k
            };
            let skip = if take { ins.jt } else { ins.jf };
            pc += 1 + skip as usize;
        }
        panic!("filter did not return");
    }
}
