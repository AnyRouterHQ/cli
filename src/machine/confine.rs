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
//! can be created. `listen` and `accept` are refused, so the agent cannot
//! take a connection the parent did not check, and route and interface
//! ioctls are refused. `setsockopt` cannot name a peer or a source route.
//! Before exec the child drops its capabilities, including when `anyr` is
//! root.
//! On macOS the Seatbelt
//! profile can only limit by port: the gateway's port and port 53, on
//! `localhost` or any host. Where that cannot be applied, no agent starts. Neither hides that a path exists:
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
    /// and MPTCP, UDP-Lite and ICMP are the same class of socket. `listen`,
    /// `accept` and `accept4` are refused, so a bound socket never becomes a
    /// session the filter did not check. `write`, `writev`, `sendfile` and
    /// `splice` stay allowed: they do not choose a peer, and a normal client
    /// writes on the socket `connect` already checked. `socketpair` is only a
    /// Unix stream or seqpacket, so a program can still talk to itself.
    /// `setsockopt` allows only the socket, IPv4, IPv6, TCP and UDP levels,
    /// and refuses options that name a peer, a source route, a device or a
    /// BPF program. `ioctl` refuses the route, address, neighbour, bridge and
    /// tun requests that would steer the allowed gateway address onto a local
    /// listener; terminal and non-blocking ioctls still pass. io_uring,
    /// `ptrace`, `process_vm_readv` / `process_vm_writev` and `pidfd_getfd`
    /// are refused: the first opens a socket past this filter, and the others
    /// let the agent rewrite a trapped call or read the daemon's memory (its
    /// keys). A further seccomp filter is refused too, because a newer notify
    /// filter can `CONTINUE` over this one. Another CPU mode is killed.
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
            (libc::SYS_listen, "denied"),
            (libc::SYS_accept, "denied"),
            (libc::SYS_accept4, "denied"),
            (libc::SYS_io_uring_setup, "enosys"),
            (libc::SYS_io_uring_enter, "enosys"),
            (libc::SYS_io_uring_register, "enosys"),
            (libc::SYS_connect, "notify"),
            (libc::SYS_ioctl, "do_ioctl"),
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
        push_route_ioctls(&mut p);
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

    /// Refuse ioctls that add a route or change an interface. Getters, tty
    /// ioctls and `FIONBIO` fall through to allow. Numbers are the Linux
    /// sockios and tun ABI (`linux/sockios.h`, `linux/if_tun.h`); libc does
    /// not export the bridge, vlan or tun requests.
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    fn push_route_ioctls(p: &mut Vec<Step>) {
        const DENY: &[u32] = &[
            libc::SIOCADDRT as u32,
            libc::SIOCDELRT as u32,
            libc::SIOCSIFLINK as u32,
            libc::SIOCSIFFLAGS as u32,
            libc::SIOCSIFADDR as u32,
            libc::SIOCSIFDSTADDR as u32,
            libc::SIOCSIFBRDADDR as u32,
            libc::SIOCSIFNETMASK as u32,
            libc::SIOCSIFMETRIC as u32,
            libc::SIOCSIFMEM as u32,
            libc::SIOCSIFMTU as u32,
            libc::SIOCSIFNAME as u32,
            libc::SIOCSIFHWADDR as u32,
            libc::SIOCSIFENCAP as u32,
            libc::SIOCSIFSLAVE as u32,
            libc::SIOCADDMULTI as u32,
            libc::SIOCDELMULTI as u32,
            libc::SIOCSIFPFLAGS as u32,
            libc::SIOCDIFADDR as u32,
            libc::SIOCSIFHWBROADCAST as u32,
            libc::SIOCSIFBR as u32,
            libc::SIOCSIFTXQLEN as u32,
            0x8946, // SIOCETHTOOL
            0x8949, // SIOCSMIIREG
            0x894A, // SIOCWANDEV
            libc::SIOCDARP as u32,
            libc::SIOCSARP as u32,
            libc::SIOCDRARP as u32,
            libc::SIOCSRARP as u32,
            libc::SIOCSIFMAP as u32,
            0x8980,      // SIOCADDDLCI
            0x8981,      // SIOCDELDLCI
            0x8983,      // SIOCSIFVLAN
            0x8990,      // SIOCBONDENSLAVE
            0x8991,      // SIOCBONDRELEASE
            0x8992,      // SIOCBONDSETHWADDR
            0x8995,      // SIOCBONDCHANGEACTIVE
            0x89a0,      // SIOCBRADDBR
            0x89a1,      // SIOCBRDELBR
            0x89a2,      // SIOCBRADDIF
            0x89a3,      // SIOCBRDELIF
            0x89b0,      // SIOCSHWTSTAMP
            0x4004_54ca, // TUNSETIFF
            0x4004_54cb, // TUNSETPERSIST
            0x4004_54cd, // TUNSETLINK
            0x4004_54da, // TUNSETIFINDEX
        ];
        p.push(Step::Label("do_ioctl"));
        p.push(Step::Ld(arg(1)));
        let last = DENY.len() - 1;
        for (i, req) in DENY.iter().enumerate() {
            p.push(Step::Jeq(
                *req,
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

    /// Drop every capability before exec. `PR_SET_NO_NEW_PRIVS` only stops the
    /// process gaining credentials; a root `anyr machine` would still hold
    /// `CAP_NET_ADMIN` and could add a route with `ioctl`. Ambient is cleared
    /// first (a non-empty ambient set makes `capset` fail), then the bounding
    /// set while `CAP_SETPCAP` is still effective, then permitted, effective
    /// and inheritable. An unprivileged agent has nothing to drop:
    /// `PR_CAPBSET_DROP` returns `EPERM` and is ignored so the sandbox still
    /// starts. `capset` itself must succeed.
    pub(super) fn drop_capabilities() -> std::io::Result<()> {
        const VERSION_3: u32 = 0x2008_0522;
        #[repr(C)]
        struct Header {
            version: u32,
            pid: i32,
        }
        #[repr(C)]
        struct Data {
            effective: u32,
            permitted: u32,
            inheritable: u32,
        }
        unsafe {
            if libc::prctl(
                libc::PR_CAP_AMBIENT,
                libc::PR_CAP_AMBIENT_CLEAR_ALL,
                0,
                0,
                0,
            ) != 0
            {
                return Err(std::io::Error::other(format!(
                    "could not clear ambient capabilities: {}",
                    std::io::Error::last_os_error()
                )));
            }
            // v3 capset is two u32 words. Unknown numbers are EINVAL.
            for cap in 0..64 {
                if libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0) != 0 {
                    let err = std::io::Error::last_os_error();
                    let raw = err.raw_os_error();
                    if raw != Some(libc::EPERM) && raw != Some(libc::EINVAL) {
                        return Err(std::io::Error::other(format!(
                            "could not drop capability {cap} from the bounding set: {err}"
                        )));
                    }
                }
            }
            let hdr = Header {
                version: VERSION_3,
                pid: 0,
            };
            let data = [
                Data {
                    effective: 0,
                    permitted: 0,
                    inheritable: 0,
                },
                Data {
                    effective: 0,
                    permitted: 0,
                    inheritable: 0,
                },
            ];
            if libc::syscall(libc::SYS_capset, &hdr, data.as_ptr()) != 0 {
                return Err(std::io::Error::other(format!(
                    "could not clear the capability sets: {}",
                    std::io::Error::last_os_error()
                )));
            }
        }
        Ok(())
    }

    /// In the child, after fork: no new privileges, an empty capability set,
    /// the ruleset, the syscall filter, then the listener fd handed to the
    /// parent with `write`/`read` (those are not trapped; `sendmsg` is).
    /// Every descriptor above stderr closes at exec. Only syscalls here,
    /// nothing allocates.
    pub(super) fn restrict(
        ruleset: &OwnedFd,
        filter: &[libc::sock_filter],
        watch: i32,
    ) -> std::io::Result<()> {
        unsafe {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            drop_capabilities()?;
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
/// That Unix socket is how `getaddrinfo` reaches DNS (Libinfo's `mdns`
/// module); it is not removed. `com.apple.dnssd.service` is a second door
/// the resolver client does not use, so it is not listed. No `system-socket`
/// rule: an `AF_SYSTEM` kernel control socket can open a `utun` and inject
/// packets into host services. The sysctl list is Codex's (no kern.procargs2, which shows other
/// processes' env).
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
  (global-name "com.apple.SystemConfiguration.DNSConfiguration")
  (global-name "com.apple.SystemConfiguration.configd"))
(allow ipc-posix-shm-read* (ipc-posix-name "apple.shm.notification_center"))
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
        let out =
            sandbox_exec(Path::new("/usr/bin/true"), &dir, &dir, None).and_then(|mut c| {
                c.stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped());
                c.output()
                    .map_err(|e| refused(&format!("{SANDBOX_EXEC}: {e}")))
            })?;
        if out.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            let err = err.trim();
            let detail = if err.is_empty() {
                "sandbox-exec did not apply the profile".to_string()
            } else {
                format!("sandbox-exec did not apply the profile: {err}")
            };
            Err(refused(&detail))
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
    use std::os::unix::process::CommandExt as _;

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
        // A client still writes, binds a source port and flips non-blocking.
        // listen/accept would hand back a peer connect never checked, and a
        // route ioctl would point the allowed gateway address at a local port.
        assert_eq!(run(&prog, libc::SYS_write, [0, 0]), allow, "write");
        assert_eq!(run(&prog, libc::SYS_sendfile, [0, 0]), allow, "sendfile");
        assert_eq!(run(&prog, libc::SYS_splice, [0, 0]), allow, "splice");
        assert_eq!(run(&prog, libc::SYS_bind, [0, 0]), allow, "bind");
        assert_eq!(run(&prog, libc::SYS_listen, [0, 0]), refuse, "listen");
        assert_eq!(run(&prog, libc::SYS_accept, [0, 0]), refuse, "accept");
        assert_eq!(run(&prog, libc::SYS_accept4, [0, 0]), refuse, "accept4");
        assert_eq!(
            run(&prog, libc::SYS_ioctl, [0, req_bits(libc::FIONBIO)]),
            allow,
            "fionbio"
        );
        assert_eq!(
            run(&prog, libc::SYS_ioctl, [0, req_bits(libc::TCGETS)]),
            allow,
            "tcgets"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_ioctl,
                [0, req_bits(sockios(libc::SIOCGIFFLAGS))]
            ),
            allow,
            "get flags"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_ioctl,
                [0, req_bits(sockios(libc::SIOCADDRT))]
            ),
            refuse,
            "add route"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_ioctl,
                [0, req_bits(sockios(libc::SIOCSIFADDR))]
            ),
            refuse,
            "set address"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_ioctl,
                [0, req_bits(sockios(libc::SIOCSIFFLAGS))]
            ),
            refuse,
            "set flags"
        );
        assert_eq!(
            run(
                &prog,
                libc::SYS_ioctl,
                [0, req_bits(sockios(libc::SIOCSARP))]
            ),
            refuse,
            "set arp"
        );
        assert_eq!(
            run(&prog, libc::SYS_ioctl, [0, 0x4004_54ca]),
            refuse,
            "tunsetiff"
        );
    }

    /// The interpreter above never asks the kernel. This does: after the real
    /// filter, listen/accept and the route ioctls are EACCES, while FIONBIO
    /// and a notified connect (no supervisor, so ENOSYS) still are not.
    #[test]
    fn listen_accept_and_route_ioctls_fail_in_the_kernel() {
        let prog = super::linux::filter().unwrap();
        let mut cmd = std::process::Command::new("/bin/true");
        unsafe {
            cmd.pre_exec(move || {
                libc::_exit(kernel_probe(&prog));
            });
        }
        let status = cmd.status().expect("probe");
        let code = status.code().unwrap_or(255);
        assert_eq!(
            code,
            0,
            "status {status:?} kernel probe exit {code}: {}",
            probe_why(code)
        );
    }

    #[test]
    fn capabilities_are_cleared_before_exec() {
        let mut cmd = std::process::Command::new("/bin/true");
        unsafe {
            cmd.pre_exec(|| {
                libc::_exit(cap_probe());
            });
        }
        let status = cmd.status().expect("cap probe");
        let code = status.code().unwrap_or(255);
        assert_eq!(code, 0, "cap probe exit {code}: {}", cap_why(code));
    }

    /// glibc's ioctl request is `c_ulong`; musl's is `c_int`. The filter
    /// compares the low 32 bits, which `as u64` keeps for either type.
    fn req_bits(req: libc::Ioctl) -> u64 {
        #[cfg(target_env = "musl")]
        {
            req as u64
        }
        #[cfg(not(target_env = "musl"))]
        {
            req
        }
    }

    /// `SIOC*` is `c_ulong` in both libcs, but musl's `ioctl` takes `c_int`.
    fn sockios(req: libc::c_ulong) -> libc::Ioctl {
        #[cfg(target_env = "musl")]
        {
            req as libc::Ioctl
        }
        #[cfg(not(target_env = "musl"))]
        {
            req
        }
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

    fn errno() -> i32 {
        unsafe { *libc::__errno_location() }
    }

    /// Runs after `fork`, before exec. No allocation: the parent may be
    /// multi-threaded, and only async-signal-safe calls are allowed here.
    fn kernel_probe(prog: &[libc::sock_filter]) -> i32 {
        unsafe {
            libc::alarm(5);
            // write() on the not-yet-connected socket raises SIGPIPE otherwise.
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return 1;
            }
            let fprog = libc::sock_fprog {
                len: prog.len() as u16,
                filter: prog.as_ptr() as *mut libc::sock_filter,
            };
            // SECCOMP_SET_MODE_FILTER, SECCOMP_FILTER_FLAG_NEW_LISTENER.
            let listener = libc::syscall(libc::SYS_seccomp, 1, 8u32, &fprog);
            if listener < 0 {
                return 2;
            }
            libc::close(listener as i32);
            let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
            if fd < 0 {
                return 3;
            }
            let mut on = 1i32;
            if libc::ioctl(fd, libc::FIONBIO, &mut on) != 0 {
                return 4;
            }
            let dst = libc::sockaddr_in {
                sin_family: libc::AF_INET as libc::sa_family_t,
                sin_port: libc::htons(9),
                sin_addr: libc::in_addr {
                    s_addr: libc::htonl(0x7f00_0001),
                },
                sin_zero: [0; 8],
            };
            let dst_len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let connected = libc::connect(
                fd,
                &dst as *const libc::sockaddr_in as *const libc::sockaddr,
                dst_len,
            );
            // The listener is closed, so a notified connect fails closed.
            if connected == 0 || errno() != libc::ENOSYS {
                return 5;
            }
            let local = libc::sockaddr_in {
                sin_family: libc::AF_INET as libc::sa_family_t,
                sin_port: 0,
                sin_addr: libc::in_addr {
                    s_addr: libc::htonl(0x7f00_0001),
                },
                sin_zero: [0; 8],
            };
            if libc::bind(
                fd,
                &local as *const libc::sockaddr_in as *const libc::sockaddr,
                dst_len,
            ) != 0
            {
                return 6;
            }
            if libc::listen(fd, 1) == 0 || errno() != libc::EACCES {
                return 7;
            }
            if libc::accept(fd, std::ptr::null_mut(), std::ptr::null_mut()) >= 0
                || errno() != libc::EACCES
            {
                return 8;
            }
            if libc::accept4(
                fd,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                libc::SOCK_CLOEXEC,
            ) >= 0
                || errno() != libc::EACCES
            {
                return 9;
            }
            if libc::ioctl(fd, sockios(libc::SIOCADDRT), std::ptr::null::<u8>()) == 0
                || errno() != libc::EACCES
            {
                return 10;
            }
            if libc::ioctl(fd, sockios(libc::SIOCSIFADDR), std::ptr::null::<u8>()) == 0
                || errno() != libc::EACCES
            {
                return 11;
            }
            // A getter is not a route change. A null ifreq is EFAULT, not EACCES.
            libc::ioctl(fd, sockios(libc::SIOCGIFFLAGS), std::ptr::null::<u8>());
            if errno() == libc::EACCES {
                return 12;
            }
            let mut byte = [0u8; 1];
            libc::write(fd, byte.as_mut_ptr().cast(), 1);
            if errno() == libc::EACCES {
                return 13;
            }
        }
        0
    }

    fn probe_why(code: i32) -> &'static str {
        match code {
            1 => "PR_SET_NO_NEW_PRIVS failed",
            2 => "seccomp filter was not installed",
            3 => "socket failed",
            4 => "FIONBIO was refused",
            5 => "connect was not notified (expected ENOSYS with no supervisor)",
            6 => "bind of a client source port failed",
            7 => "listen was not EACCES",
            8 => "accept was not EACCES",
            9 => "accept4 was not EACCES",
            10 => "SIOCADDRT was not EACCES",
            11 => "SIOCSIFADDR was not EACCES",
            12 => "SIOCGIFFLAGS was refused",
            13 => "write was refused",
            _ => "probe did not exit",
        }
    }

    fn cap_probe() -> i32 {
        unsafe { libc::alarm(5) };
        if super::linux::drop_capabilities().is_err() {
            return 1;
        }
        let mut buf = [0u8; 4096];
        let path = c"/proc/self/status";
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY) };
        if fd < 0 {
            return 2;
        }
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        unsafe { libc::close(fd) };
        if n <= 0 {
            return 2;
        }
        let buf = &buf[..n as usize];
        let root = unsafe { libc::geteuid() } == 0;
        for (key, code) in [
            ("CapEff:", 3),
            ("CapPrm:", 4),
            ("CapInh:", 5),
            ("CapAmb:", 6),
        ] {
            let Some(v) = cap_field(buf, key) else {
                return 2;
            };
            if v != 0 {
                return code;
            }
        }
        let Some(bound) = cap_field(buf, "CapBnd:") else {
            return 2;
        };
        if root && bound != 0 {
            return 7;
        }
        if !root && bound == 0 {
            // Unprivileged PR_CAPBSET_DROP is EPERM. A zero bounding set here
            // means the probe did not see the real status.
            return 8;
        }
        0
    }

    fn cap_field(buf: &[u8], key: &str) -> Option<u64> {
        let key = key.as_bytes();
        let start = buf.windows(key.len()).position(|w| w == key)? + key.len();
        let mut i = start;
        while i < buf.len() && (buf[i] == b' ' || buf[i] == b'\t' || buf[i] == b':') {
            i += 1;
        }
        let hex = i;
        while i < buf.len() && buf[i].is_ascii_hexdigit() {
            i += 1;
        }
        if i == hex {
            return None;
        }
        let text = std::str::from_utf8(&buf[hex..i]).ok()?;
        u64::from_str_radix(text, 16).ok()
    }

    fn cap_why(code: i32) -> &'static str {
        match code {
            1 => "drop_capabilities failed",
            2 => "could not read capability lines from /proc/self/status",
            3 => "CapEff was not empty",
            4 => "CapPrm was not empty",
            5 => "CapInh was not empty",
            6 => "CapAmb was not empty",
            7 => "root bounding set was not empty",
            8 => "unprivileged bounding set was cleared, which PR_CAPBSET_DROP cannot do",
            _ => "cap probe did not exit",
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use std::io::Error;
    use std::net::TcpListener;
    use std::net::ToSocketAddrs as _;
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    #[test]
    fn the_profile_drops_dnssd_and_unscoped_system_sockets() {
        let text = super::profile(Some("http://127.0.0.1:9/v1")).unwrap();
        assert!(
            !text.contains("dnssd"),
            "com.apple.dnssd.service is not the resolver path"
        );
        assert!(
            !text.contains("system-socket"),
            "a kernel control socket can open a utun"
        );
        assert!(!text.contains("AF_ROUTE"), "a route socket can add a route");
        assert!(text.contains("/private/var/run/mDNSResponder"));
    }

    /// Inside the seatbelt: `getaddrinfo` works, the allowed gateway accepts a
    /// TCP connection, and a local listener that is not the gateway is
    /// refused. The mDNSResponder socket is not refused: Libinfo resolves
    /// through it, so closing it would make the hostname lookup above fail.
    #[test]
    fn seatbelt_resolves_the_gateway_and_refuses_other_sockets() {
        if !Path::new("/usr/bin/sandbox-exec").is_file() {
            return;
        }
        let gateway = TcpListener::bind("127.0.0.1:0").unwrap();
        let blocked = TcpListener::bind("127.0.0.1:0").unwrap();
        let gateway_addr = gateway.local_addr().unwrap();
        let blocked_addr = blocked.local_addr().unwrap();
        let url = format!("http://{gateway_addr}/");
        let exe = std::env::current_exe().unwrap();
        let dir = std::env::temp_dir();
        let mut cmd = super::sandbox_exec(&exe, &dir, &dir, Some(&url)).unwrap();
        cmd.arg("--exact")
            .arg(format!("{}::seatbelt_network_child", module_path!()))
            .arg("--ignored")
            .arg("--nocapture")
            .env("ANYR_SB_GATEWAY", gateway_addr.to_string())
            .env("ANYR_SB_BLOCKED", blocked_addr.to_string())
            .env("ANYR_SB_CHILD", "1");
        let out = cmd.output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("sandbox_apply: Operation not permitted") {
            return;
        }
        assert!(
            out.status.success(),
            "stdout:\n{}\nstderr:\n{stderr}",
            String::from_utf8_lossy(&out.stdout)
        );
        // Keep the listeners until the child has connected.
        drop(gateway);
        drop(blocked);
    }

    #[test]
    #[ignore = "executed inside sandbox-exec by seatbelt_resolves_the_gateway_and_refuses_other_sockets"]
    fn seatbelt_network_child() {
        if std::env::var_os("ANYR_SB_CHILD").is_none() {
            return;
        }
        let gateway = std::env::var("ANYR_SB_GATEWAY").unwrap();
        let blocked = std::env::var("ANYR_SB_BLOCKED").unwrap();
        let found = ("example.com", 443)
            .to_socket_addrs()
            .expect("getaddrinfo example.com");
        assert!(
            found.into_iter().next().is_some(),
            "example.com had no address"
        );
        std::net::TcpStream::connect_timeout(&gateway.parse().unwrap(), Duration::from_secs(5))
            .expect("allowed gateway");
        let err =
            std::net::TcpStream::connect_timeout(&blocked.parse().unwrap(), Duration::from_secs(5))
                .expect_err("a local listener on a different port than the gateway");
        assert!(
            refused(&err),
            "a local listener on a different port than the gateway should be refused, got {err}"
        );
        match UnixStream::connect("/private/var/run/mDNSResponder") {
            Ok(_) => {}
            Err(err) if !refused(&err) => {}
            Err(err) => panic!(
                "mDNSResponder was refused ({err}); getaddrinfo uses this socket and cannot fall back to port 53"
            ),
        }
        // SAFETY: plain socket(2); the descriptor, if any, ends with the process.
        let control =
            unsafe { libc::socket(libc::AF_SYSTEM, libc::SOCK_DGRAM, libc::SYSPROTO_CONTROL) };
        assert!(control < 0, "a kernel control socket can open a utun");
        println!("seatbelt network probes completed");
    }

    fn refused(err: &Error) -> bool {
        matches!(err.raw_os_error(), Some(libc::EPERM | libc::EACCES))
    }
}
