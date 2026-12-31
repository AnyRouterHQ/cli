//! Who the sandboxed agent may talk to.
//!
//! The agent shares the host's network namespace (a private one needs a user
//! namespace with `CAP_NET_ADMIN`, which AppArmor withholds from unprivileged
//! processes on current Ubuntu). Enforcement is an allowlist checked on every
//! `connect`, `sendto`, `sendmsg` and `sendmmsg`, including those a child makes:
//!
//! - TCP to the model gateway's resolved address and port, snapshotted here
//!   before the agent starts;
//! - TCP and UDP port 53 to the nameservers in `/etc/resolv.conf`, so the agent
//!   can resolve that gateway and nothing else is a useful answer: a name that
//!   resolves to some other address still fails at connect.
//!
//! Loopback, the host's other addresses, LAN, link-local and metadata are not
//! special cases to block one by one. They are simply not on the list, so a
//! redirect, a proxy, or a DNS answer that points at them cannot be opened.
//! IPv4-mapped IPv6 is the same address as the IPv4 it carries.
//!
//! A gateway the user pointed at localhost or a LAN address is reached only at
//! that exact socket. `0.0.0.0`, `::`, multicast, link-local and cloud metadata
//! addresses are never a gateway: metadata is the thing this closes, not a
//! model server. Proxy variables are dropped by the session, and a proxy would
//! be a second destination anyway.
//!
//! Linux applies the list in the parent. The filter returns
//! `SECCOMP_RET_USER_NOTIF`; the parent reads the arguments and performs the
//! call itself on a duplicate of the socket, then tells the kernel the result.
//! The kernel never runs the syscall with the agent's pointers, which is the
//! race `SECCOMP_USER_NOTIF_FLAG_CONTINUE` cannot close. That flag is used only
//! for `sendto` with a NULL destination: there is no address pointer, the peer
//! was fixed by a `connect` already performed here, and that peer is read back
//! and checked again (a UDP connect is not a TCP one). `ptrace` is refused so
//! another thread cannot rewrite the saved registers. A further seccomp filter
//! is refused too: a newer notify filter can `CONTINUE` over this one. Where
//! the kernel cannot notify, [`notify_ok`] fails and no session starts.
//!
//! macOS cannot put that list in the Seatbelt profile. A `(remote tcp)` or
//! `(remote udp)` host must be `localhost` or `*`, never an address, so a
//! loopback gateway is `localhost` on its port and any other gateway is every
//! host on that port. DNS is port 53 only, `localhost` when every resolver is
//! loopback and `*` otherwise. The agent can still reach other hosts,
//! including this machine and the LAN, on the gateway's port and on port 53.
//! The profile also allows the system resolver socket. `sandbox-exec` applies
//! it; if it rejects the profile, no session starts.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs as _};
#[cfg(target_os = "linux")]
use std::os::fd::FromRawFd as _;

/// TCP endpoints and DNS servers the agent may use.
#[derive(Clone, Debug)]
pub(super) struct Policy {
    tcp: Vec<SocketAddr>,
    dns: Vec<IpAddr>,
}

impl Policy {
    pub(super) fn allows(&self, addr: SocketAddr, tcp: bool) -> bool {
        let addr = SocketAddr::new(normalize(addr.ip()), addr.port());
        if !routable(addr.ip()) {
            return false;
        }
        if tcp && self.tcp.contains(&addr) {
            return true;
        }
        addr.port() == 53 && self.dns.iter().any(|ip| *ip == addr.ip())
    }
}

/// `gateway` is the model base URL anyr resolved (`resolve_base_url`), or none
/// in a test that should have no network. It is not read from the agent's
/// environment. Names are resolved here, in the parent.
pub(super) fn policy(gateway: Option<&str>) -> Result<Policy, String> {
    let dns = resolvers()?;
    let Some(gateway) = gateway.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Policy {
            tcp: Vec::new(),
            dns,
        });
    };
    let (host, port) = endpoint(gateway)?;
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !routable(normalize(ip)) || is_link_local_or_metadata(normalize(ip)) {
            return Err(super::confine::refused(&format!(
                "the model gateway {gateway} is an unspecified, link-local or metadata address, which the agent must not reach"
            )));
        }
    }
    let mut tcp = Vec::new();
    let found = (host.as_str(), port).to_socket_addrs().map_err(|e| {
        super::confine::refused(&format!(
            "could not resolve the model gateway {gateway}: {e}"
        ))
    })?;
    for addr in found {
        let ip = normalize(addr.ip());
        if routable(ip) && !is_link_local_or_metadata(ip) {
            let addr = SocketAddr::new(ip, addr.port());
            if !tcp.contains(&addr) {
                tcp.push(addr);
            }
        }
    }
    if tcp.is_empty() {
        return Err(super::confine::refused(&format!(
            "the model gateway {gateway} resolves only to an address the agent must not reach (link-local or metadata). Point it at a public, LAN or loopback host"
        )));
    }
    Ok(Policy { tcp, dns })
}

fn normalize(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    }
}

/// Not a destination: "any address", multicast, or broadcast. Connecting to
/// `0.0.0.0` on Linux reaches this host's loopback.
fn routable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => !v.is_unspecified() && !v.is_multicast() && !v.is_broadcast(),
        IpAddr::V6(v) => !v.is_unspecified() && !v.is_multicast(),
    }
}

/// Cloud metadata and link-local. Never a model gateway; a nameserver on one
/// of these is still only port 53.
fn is_link_local_or_metadata(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            v.is_link_local() || v == Ipv4Addr::new(100, 100, 100, 200) // Alibaba metadata
        }
        IpAddr::V6(v) => {
            (v.segments()[0] & 0xffc0) == 0xfe80 // fe80::/10
                || v == "fd00:ec2::254".parse::<Ipv6Addr>().unwrap()
        }
    }
}

fn endpoint(url: &str) -> Result<(String, u16), String> {
    let (body, default_port) = if let Some(r) = url.strip_prefix("https://") {
        (r, 443)
    } else if let Some(r) = url.strip_prefix("http://") {
        (r, 80)
    } else if let Some(r) = url.strip_prefix("wss://") {
        (r, 443)
    } else if let Some(r) = url.strip_prefix("ws://") {
        (r, 80)
    } else {
        return Err(super::confine::refused(&format!(
            "the model gateway {url} is not an http(s) URL"
        )));
    };
    let authority = body.split(['/', '?', '#', '\\']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(super::confine::refused(&format!(
            "the model gateway {url} has no host, or names a user"
        )));
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (addr, tail) = rest.split_once(']').ok_or_else(|| {
            super::confine::refused(&format!("the model gateway {url} has a bad IPv6 host"))
        })?;
        let port = if let Some(p) = tail.strip_prefix(':') {
            parse_port(url, p)?
        } else if tail.is_empty() {
            default_port
        } else {
            return Err(super::confine::refused(&format!(
                "the model gateway {url} has a bad IPv6 host"
            )));
        };
        (addr.to_string(), port)
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if host.is_empty() {
            return Err(super::confine::refused(&format!(
                "the model gateway {url} has no host"
            )));
        }
        (host.to_string(), parse_port(url, port)?)
    } else {
        (authority.to_string(), default_port)
    };
    if host.is_empty() {
        return Err(super::confine::refused(&format!(
            "the model gateway {url} has no host"
        )));
    }
    Ok((host, port))
}

fn parse_port(url: &str, port: &str) -> Result<u16, String> {
    port.parse::<u16>().map_err(|_| {
        super::confine::refused(&format!(
            "the model gateway {url} has a port that is not 1 to 65535"
        ))
    })
}

fn resolvers() -> Result<Vec<IpAddr>, String> {
    let text = match std::fs::read_to_string("/etc/resolv.conf") {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(super::confine::refused(&format!(
                "could not read /etc/resolv.conf: {e}"
            )))
        }
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("nameserver") else {
            continue;
        };
        if rest.starts_with(|c: char| c.is_whitespace()) {
            if let Ok(ip) = rest.trim().parse::<IpAddr>() {
                let ip = normalize(ip);
                if routable(ip) && !out.contains(&ip) {
                    out.push(ip);
                }
            }
        }
    }
    Ok(out)
}

/// Seatbelt lines: mDNSResponder, then the gateway ports and DNS.
/// One `allow` per filter, the same shape as the profile's other rules. A
/// single rule with several filters is not the form `sandbox-exec` was given
/// before, and this cannot be checked on Linux.
///
/// `sandbox-exec` rejects any host other than `*` or `localhost`, so an
/// address cannot be named. A port whose every gateway address is loopback is
/// `localhost:port`; any other address on that port forces `*:port`, which
/// also reaches this machine and the LAN. DNS is port 53 only: `localhost`
/// when every resolver is loopback, otherwise `*`. Never `*:*`.
///
/// The mDNSResponder socket stays. macOS `getaddrinfo` does not query port
/// 53: Libinfo-600's default search order is cache, directory, mdns, then
/// file, and `mdns_module.c` resolves with `DNSServiceQueryRecord`, which
/// connects to `/var/run/mDNSResponder`. Chromium's network profile allows
/// that socket for the same reason. The port 53 lines are for a program
/// that talks to a resolver itself. `com.apple.dnssd.service` is not this
/// path and is not in the profile.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn macos_network(policy: &Policy) -> String {
    let mut s =
        String::from("(allow network-outbound (literal \"/private/var/run/mDNSResponder\"))\n");
    let mut ports = Vec::new();
    for addr in &policy.tcp {
        if !ports.contains(&addr.port()) {
            ports.push(addr.port());
        }
    }
    for port in ports {
        let loopback = policy
            .tcp
            .iter()
            .filter(|addr| addr.port() == port)
            .all(|addr| addr.ip().is_loopback());
        push_remote(&mut s, "tcp", seatbelt_host(loopback), port);
    }
    if !policy.dns.is_empty() {
        let host = seatbelt_host(policy.dns.iter().all(|ip| ip.is_loopback()));
        push_remote(&mut s, "udp", host, 53);
        push_remote(&mut s, "tcp", host, 53);
    }
    s
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn seatbelt_host(loopback: bool) -> &'static str {
    if loopback {
        "localhost"
    } else {
        "*"
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn push_remote(out: &mut String, proto: &str, host: &str, port: u16) {
    out.push_str(&format!(
        "(allow network-outbound (remote {proto} \"{host}:{port}\"))\n"
    ));
}

/// The kernel can hand a trapped syscall to a supervisor.
#[cfg(target_os = "linux")]
pub(super) fn notify_ok() -> Result<(), String> {
    let mut action: u32 = 0x7fc0_0000; // SECCOMP_RET_USER_NOTIF
    let avail = unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            2, // SECCOMP_GET_ACTION_AVAIL
            0,
            &mut action,
        )
    };
    if avail != 0 {
        return Err(super::confine::refused(
            "this kernel cannot stop a connect by its destination (it has no seccomp user notification, Linux 5.0 or newer)",
        ));
    }
    #[repr(C)]
    struct Sizes {
        notif: u16,
        resp: u16,
        data: u16,
    }
    let mut sizes = Sizes {
        notif: 0,
        resp: 0,
        data: 0,
    };
    let rc = unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            3, // SECCOMP_GET_NOTIF_SIZES
            0,
            &mut sizes,
        )
    };
    if rc != 0
        || sizes.notif != std::mem::size_of::<Notif>() as u16
        || sizes.resp != std::mem::size_of::<Resp>() as u16
        || sizes.data != std::mem::size_of::<Data>() as u16
    {
        return Err(super::confine::refused(
            "this kernel's seccomp notification is a size anyr does not know, so a connect cannot be checked",
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[repr(C)]
#[derive(Clone, Copy)]
struct Data {
    nr: i32,
    arch: u32,
    instruction_pointer: u64,
    args: [u64; 6],
}

#[cfg(target_os = "linux")]
#[repr(C)]
#[derive(Clone, Copy)]
struct Notif {
    id: u64,
    pid: u32,
    flags: u32,
    data: Data,
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct Resp {
    id: u64,
    val: i64,
    error: i32,
    flags: u32,
}

#[cfg(target_os = "linux")]
fn ioc(dir: u64, nr: u64, size: u64) -> libc::Ioctl {
    ((dir << 30) | (size << 16) | ((b'!' as u64) << 8) | nr) as libc::Ioctl
}

#[cfg(target_os = "linux")]
fn req_recv() -> libc::Ioctl {
    ioc(3, 0, std::mem::size_of::<Notif>() as u64)
}

#[cfg(target_os = "linux")]
fn req_send() -> libc::Ioctl {
    ioc(3, 1, std::mem::size_of::<Resp>() as u64)
}

#[cfg(target_os = "linux")]
fn req_valid() -> libc::Ioctl {
    ioc(1, 2, 8)
}

/// The child's end of a socketpair. The parent thread reads a pid and the
/// notification fd number from it (`write`/`read` only: `sendmsg` is itself
/// trapped, so passing the fd with `SCM_RIGHTS` would deadlock), duplicates
/// that fd, and acks. The thread then runs until the agent and its children
/// have exited.
#[cfg(target_os = "linux")]
pub(super) struct Watch {
    child: std::os::fd::OwnedFd,
    parent_fd: i32,
}

#[cfg(target_os = "linux")]
impl Watch {
    pub(super) fn start(policy: Policy) -> Result<Self, String> {
        let mut sv = [0; 2];
        let flags = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
        if unsafe { libc::socketpair(libc::AF_UNIX, flags, 0, sv.as_mut_ptr()) } != 0 {
            return Err(super::confine::refused(&format!(
                "could not watch the agent's network: {}",
                std::io::Error::last_os_error()
            )));
        }
        let parent = unsafe { std::os::fd::OwnedFd::from_raw_fd(sv[0]) };
        let child = unsafe { std::os::fd::OwnedFd::from_raw_fd(sv[1]) };
        let parent_fd = sv[0];
        std::thread::Builder::new()
            .name("anyr-net".into())
            .spawn(move || {
                let parent_fd = std::os::fd::AsRawFd::as_raw_fd(&parent);
                if let Ok((pid, listen_fd)) = read_handshake(parent_fd) {
                    match take_fd(pid, listen_fd) {
                        Some(listener) => {
                            let _ = write_all(parent_fd, &[1]);
                            supervise(listener, policy);
                        }
                        None => {
                            // No supervisor means a connect would block forever.
                            // Kill the agent instead of running it unconfined.
                            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
                        }
                    }
                }
            })
            .map_err(|e| {
                super::confine::refused(&format!("could not watch the agent's network: {e}"))
            })?;
        Ok(Self { child, parent_fd })
    }

    pub(super) fn child_fd(&self) -> i32 {
        use std::os::fd::AsRawFd as _;
        self.child.as_raw_fd()
    }

    /// The parent's end, which the child inherits and must close.
    pub(super) fn parent_fd(&self) -> i32 {
        self.parent_fd
    }
}

/// In the child, after the filter is installed: tell the parent our pid and
/// the listener fd, and wait until it has duplicated that fd. `read` and
/// `write` are not trapped. Stack only; this runs between fork and exec.
#[cfg(target_os = "linux")]
pub(super) fn hand_over(sock: i32, listener: i32) -> std::io::Result<()> {
    let mut buf = [0u8; 8];
    buf[..4].copy_from_slice(&(unsafe { libc::getpid() } as u32).to_ne_bytes());
    buf[4..].copy_from_slice(&listener.to_ne_bytes());
    write_all(sock, &buf)?;
    let mut ack = [0u8; 1];
    read_full(sock, &mut ack)?;
    if ack[0] != 1 {
        return Err(std::io::Error::other(
            "the network supervisor did not take the listener",
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn read_handshake(sock: i32) -> std::io::Result<(u32, i32)> {
    let mut buf = [0u8; 8];
    read_full(sock, &mut buf)?;
    let pid = u32::from_ne_bytes(buf[..4].try_into().unwrap());
    let fd = i32::from_ne_bytes(buf[4..].try_into().unwrap());
    Ok((pid, fd))
}

#[cfg(target_os = "linux")]
fn write_all(fd: i32, mut buf: &[u8]) -> std::io::Result<()> {
    while !buf.is_empty() {
        let n = unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "the network supervisor pipe closed",
            ));
        }
        buf = &buf[n as usize..];
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn read_full(fd: i32, buf: &mut [u8]) -> std::io::Result<()> {
    let mut got = 0;
    while got < buf.len() {
        let n = unsafe { libc::read(fd, buf[got..].as_mut_ptr().cast(), buf.len() - got) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "the agent did not hand over its network watch",
            ));
        }
        got += n as usize;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn take_fd(pid: u32, fd: i32) -> Option<std::os::fd::OwnedFd> {
    let pidfd = pidfd_of(pid)?;
    let got = unsafe {
        libc::syscall(
            libc::SYS_pidfd_getfd,
            std::os::fd::AsRawFd::as_raw_fd(&pidfd),
            fd,
            0,
        )
    };
    if got < 0 {
        return None;
    }
    let owned = unsafe { std::os::fd::OwnedFd::from_raw_fd(got as i32) };
    unsafe { libc::fcntl(got as i32, libc::F_SETFD, libc::FD_CLOEXEC) };
    Some(owned)
}

#[cfg(target_os = "linux")]
fn supervise(listener: std::os::fd::OwnedFd, policy: Policy) {
    use std::os::fd::AsRawFd as _;
    let fd = listener.as_raw_fd();
    loop {
        // `ioctl(RECV)` does not wake when the filter's last user exits, so
        // poll. `POLLHUP` is reported once that user count hits zero.
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let pr = unsafe { libc::poll(&mut pfd, 1, -1) };
        if pr < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if (pfd.revents & libc::POLLIN) == 0 {
            break;
        }
        let mut notif = unsafe { std::mem::zeroed::<Notif>() };
        if unsafe { libc::ioctl(fd, req_recv(), &mut notif) } != 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            // The agent can exit between poll and recv.
            if err.raw_os_error() == Some(libc::ENOENT) {
                continue;
            }
            break;
        }
        match decide(fd, &notif, &policy) {
            Choice::Drop => {}
            Choice::Continue => respond(fd, notif.id, 0, 0, true),
            Choice::Value(v) => respond(fd, notif.id, 0, v, false),
            Choice::Errno(e) => respond(fd, notif.id, e, 0, false),
        }
    }
}

#[cfg(target_os = "linux")]
enum Choice {
    /// The agent is gone; the kernel already dropped the notification.
    Drop,
    /// Run the syscall as the agent trapped it. No pointer argument.
    Continue,
    Value(i64),
    Errno(i32),
}

#[cfg(target_os = "linux")]
fn respond(listener: i32, id: u64, error: i32, val: i64, cont: bool) {
    if !id_live(listener, id) {
        return;
    }
    // x86_64 and arm64 store a non-zero `error` in the syscall register as
    // itself (`regs->ax = error ?: val`). Userspace treats [-4095, -1] as
    // `-errno`, so a positive value would be a successful return.
    let resp = Resp {
        id,
        val,
        error: if cont || error == 0 { 0 } else { -error },
        flags: if cont { 1 } else { 0 },
    };
    unsafe { libc::ioctl(listener, req_send(), &resp) };
}

#[cfg(target_os = "linux")]
fn id_live(listener: i32, id: u64) -> bool {
    let mut id = id;
    (unsafe { libc::ioctl(listener, req_valid(), &mut id) }) == 0
}

#[cfg(target_os = "linux")]
fn decide(listener: i32, n: &Notif, policy: &Policy) -> Choice {
    let nr = n.data.nr as i64;
    if nr == libc::SYS_connect {
        on_connect(listener, n, policy)
    } else if nr == libc::SYS_sendto {
        on_sendto(listener, n, policy)
    } else if nr == libc::SYS_sendmsg {
        on_sendmsg(listener, n, policy, n.data.args[1])
    } else if nr == libc::SYS_sendmmsg {
        on_sendmmsg(listener, n, policy)
    } else {
        Choice::Errno(libc::EACCES)
    }
}

#[cfg(target_os = "linux")]
fn on_connect(listener: i32, n: &Notif, policy: &Policy) -> Choice {
    let ptr = n.data.args[1];
    let len = n.data.args[2] as usize;
    // One copy. A later change to the agent's memory cannot redirect this.
    // Two bytes is enough to dissolve a UDP association (AF_UNSPEC).
    if ptr == 0 || !(2..=128).contains(&len) {
        return Choice::Errno(libc::EACCES);
    }
    let Some(buf) = read_exact(n.pid, ptr, len) else {
        return Choice::Errno(libc::EACCES);
    };
    // Dissolving a UDP association: no destination. The copy's family is what
    // the kernel sees, so it cannot be swapped for a real address.
    let unspec = u16::from_ne_bytes([buf[0], buf[1]]) == libc::AF_UNSPEC as u16;
    let addr = if unspec {
        None
    } else {
        let Some(addr) = parse_sockaddr(&buf) else {
            return Choice::Errno(libc::EACCES);
        };
        Some(addr)
    };
    if !id_live(listener, n.id) {
        return Choice::Drop;
    }
    let Some(sock) = dup_remote(n.pid, n.data.args[0] as i32) else {
        return Choice::Errno(libc::EACCES);
    };
    // `allows(..., true)` is the TCP list. A datagram connect to that same
    // port is a different socket and used to be allowed, then `send` ran
    // with no second look. AF_UNSPEC dissolves a UDP association only; a
    // stream socket must not skip the address check with a short header.
    let Some(tcp) = ip_transport(std::os::fd::AsRawFd::as_raw_fd(&sock)) else {
        return Choice::Errno(libc::EACCES);
    };
    if let Some(addr) = addr {
        if !policy.allows(addr, tcp) {
            return Choice::Errno(libc::EACCES);
        }
    } else if tcp {
        return Choice::Errno(libc::EACCES);
    }
    let rc = unsafe {
        libc::connect(
            std::os::fd::AsRawFd::as_raw_fd(&sock),
            buf.as_ptr().cast(),
            buf.len() as libc::socklen_t,
        )
    };
    syscall_result(rc as isize)
}

#[cfg(target_os = "linux")]
fn on_sendto(listener: i32, n: &Notif, policy: &Policy) -> Choice {
    let dest = n.data.args[4];
    if dest == 0 {
        // No address pointer. The peer is whatever connect already allowed.
        // Read it back: a UDP socket connected to the gateway port is not the
        // TCP session, and ptrace cannot rewrite the saved registers.
        if !id_live(listener, n.id) {
            return Choice::Drop;
        }
        let Some(sock) = dup_remote(n.pid, n.data.args[0] as i32) else {
            return Choice::Errno(libc::EACCES);
        };
        return match connected_send_ok(std::os::fd::AsRawFd::as_raw_fd(&sock), policy) {
            Ok(()) => Choice::Continue,
            Err(e) => Choice::Errno(e),
        };
    }
    let len = n.data.args[2] as usize;
    if len > 65_536 {
        return Choice::Errno(libc::EMSGSIZE);
    }
    let Some(addr_buf) = read_addr(n.pid, dest, n.data.args[5] as usize) else {
        return Choice::Errno(libc::EACCES);
    };
    let Some(addr) = parse_sockaddr(&addr_buf) else {
        return Choice::Errno(libc::EACCES);
    };
    let Some(payload) = read_exact(n.pid, n.data.args[1], len) else {
        return Choice::Errno(libc::EFAULT);
    };
    if !id_live(listener, n.id) {
        return Choice::Drop;
    }
    let Some(sock) = dup_remote(n.pid, n.data.args[0] as i32) else {
        return Choice::Errno(libc::EACCES);
    };
    // TCP to the gateway (fast open) and UDP to a resolver. The other way
    // around is a different local socket.
    let Some(tcp) = ip_transport(std::os::fd::AsRawFd::as_raw_fd(&sock)) else {
        return Choice::Errno(libc::EACCES);
    };
    if !policy.allows(addr, tcp) {
        return Choice::Errno(libc::EACCES);
    }
    let flags = (n.data.args[3] as i32) | libc::MSG_NOSIGNAL;
    let rc = unsafe {
        libc::sendto(
            std::os::fd::AsRawFd::as_raw_fd(&sock),
            payload.as_ptr().cast(),
            payload.len(),
            flags,
            addr_buf.as_ptr().cast(),
            addr_buf.len() as libc::socklen_t,
        )
    };
    syscall_result(rc)
}

/// A `sendmsg`/`sendmmsg` with a destination is checked like `sendto`: TCP to
/// the gateway or a resolver, UDP only to a resolver. No destination uses the
/// connected peer, which must already be one of those. Ancillary data is
/// refused: those fd numbers would be interpreted in the supervisor, not the
/// agent.
#[cfg(target_os = "linux")]
fn on_sendmsg(listener: i32, n: &Notif, policy: &Policy, hdr: u64) -> Choice {
    const HDR: usize = 56;
    let Some(raw) = read_exact(n.pid, hdr, HDR) else {
        return Choice::Errno(libc::EFAULT);
    };
    let name = u64_at(&raw, 0);
    let name_len = u32_at(&raw, 8) as usize;
    let iov_ptr = u64_at(&raw, 16);
    let iovlen = u64_at(&raw, 24) as usize;
    let controllen = u64_at(&raw, 40) as usize;
    if iovlen > 16 || controllen != 0 {
        return Choice::Errno(libc::EACCES);
    }
    let addr_buf = if name == 0 {
        None
    } else {
        let Some(buf) = read_addr(n.pid, name, name_len) else {
            return Choice::Errno(libc::EACCES);
        };
        if parse_sockaddr(&buf).is_none() {
            return Choice::Errno(libc::EACCES);
        }
        Some(buf)
    };
    let Some(parts) = read_iov(n.pid, iov_ptr, iovlen) else {
        return Choice::Errno(libc::EFAULT);
    };
    if !id_live(listener, n.id) {
        return Choice::Drop;
    }
    let Some(sock) = dup_remote(n.pid, n.data.args[0] as i32) else {
        return Choice::Errno(libc::EACCES);
    };
    let raw = std::os::fd::AsRawFd::as_raw_fd(&sock);
    if let Some(buf) = &addr_buf {
        let Some(addr) = parse_sockaddr(buf) else {
            return Choice::Errno(libc::EACCES);
        };
        let Some(tcp) = ip_transport(raw) else {
            return Choice::Errno(libc::EACCES);
        };
        if !policy.allows(addr, tcp) {
            return Choice::Errno(libc::EACCES);
        }
    } else if let Err(e) = connected_send_ok(raw, policy) {
        return Choice::Errno(e);
    }
    let mut addr_owned = addr_buf;
    let mut iov: Vec<libc::iovec> = parts
        .iter()
        .map(|p| libc::iovec {
            iov_base: p.as_ptr() as *mut libc::c_void,
            iov_len: p.len(),
        })
        .collect();
    // musl's `msghdr` keeps its padding private, and `msg_iovlen` is `c_int`
    // there rather than `size_t` as on glibc. A struct literal does not build
    // for both. The iov count is capped at 16 above, so it fits either type.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_name = addr_owned
        .as_mut()
        .map(|b| b.as_mut_ptr().cast())
        .unwrap_or(std::ptr::null_mut());
    msg.msg_namelen = addr_owned.as_ref().map(|b| b.len()).unwrap_or(0) as libc::socklen_t;
    msg.msg_iov = if iov.is_empty() {
        std::ptr::null_mut()
    } else {
        iov.as_mut_ptr()
    };
    #[cfg(target_env = "musl")]
    {
        msg.msg_iovlen = iov.len() as libc::c_int;
    }
    #[cfg(not(target_env = "musl"))]
    {
        msg.msg_iovlen = iov.len();
    }
    msg.msg_control = std::ptr::null_mut();
    msg.msg_controllen = 0;
    msg.msg_flags = 0;
    let flags = (n.data.args[2] as i32) | libc::MSG_NOSIGNAL;
    let rc = unsafe { libc::sendmsg(std::os::fd::AsRawFd::as_raw_fd(&sock), &msg, flags) };
    syscall_result(rc)
}

#[cfg(target_os = "linux")]
fn on_sendmmsg(listener: i32, n: &Notif, policy: &Policy) -> Choice {
    let vlen = n.data.args[2] as usize;
    if vlen > 32 {
        return Choice::Errno(libc::EMSGSIZE);
    }
    let mut sent = 0i64;
    for i in 0..vlen {
        // struct mmsghdr { msghdr (56); unsigned int msg_len; } padded to 64.
        let at = n.data.args[1] + (i as u64) * 64;
        // sendmsg's flags are args[2] there and args[3] here.
        let mut one = *n;
        one.data.args[1] = at;
        one.data.args[2] = n.data.args[3];
        match on_sendmsg(listener, &one, policy, at) {
            Choice::Value(k) if k >= 0 => {
                let bytes = (k as u32).to_ne_bytes();
                let _ = write_exact(n.pid, at + 56, &bytes);
                sent += 1;
            }
            Choice::Errno(e) if sent == 0 => return Choice::Errno(e),
            Choice::Drop => return Choice::Drop,
            _ => break,
        }
    }
    Choice::Value(sent)
}

#[cfg(target_os = "linux")]
fn syscall_result(rc: isize) -> Choice {
    if rc >= 0 {
        Choice::Value(rc as i64)
    } else {
        Choice::Errno(
            std::io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(libc::EIO),
        )
    }
}

/// `Some(true)` is TCP, `Some(false)` is UDP. `SO_PROTOCOL` is the real
/// number even when `socket` was passed 0. Anything else, including a Unix
/// socketpair, is `None`.
#[cfg(target_os = "linux")]
fn ip_transport(fd: i32) -> Option<bool> {
    let ty = sock_int(fd, libc::SO_TYPE)?;
    let proto = sock_int(fd, libc::SO_PROTOCOL)?;
    match (ty, proto) {
        (t, libc::IPPROTO_TCP) if t == libc::SOCK_STREAM => Some(true),
        (t, libc::IPPROTO_UDP) if t == libc::SOCK_DGRAM => Some(false),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn sock_int(fd: i32, name: i32) -> Option<i32> {
    let mut val: i32 = 0;
    let mut len = std::mem::size_of::<i32>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            name,
            (&mut val as *mut i32).cast(),
            &mut len,
        )
    };
    if rc == 0 {
        Some(val)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn unix_socket(fd: i32) -> bool {
    sock_int(fd, libc::SO_DOMAIN) == Some(libc::AF_UNIX)
}

#[cfg(target_os = "linux")]
enum Peer {
    /// Not connected. The kernel will reject a send, which is not an escape.
    None,
    Ip(SocketAddr),
    /// Unreadable, or not an IP address on a socket that claimed to be one.
    Bad,
}

#[cfg(target_os = "linux")]
fn peer_addr(fd: i32) -> Peer {
    let mut buf = [0u8; 128];
    let mut len = buf.len() as libc::socklen_t;
    let rc = unsafe { libc::getpeername(fd, buf.as_mut_ptr().cast(), &mut len) };
    if rc != 0 {
        return if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOTCONN) {
            Peer::None
        } else {
            Peer::Bad
        };
    }
    let n = len as usize;
    if n > buf.len() {
        return Peer::Bad;
    }
    match parse_sockaddr(&buf[..n]) {
        Some(addr) => Peer::Ip(addr),
        None => Peer::Bad,
    }
}

/// A send with no destination uses the connected peer. That peer has to be
/// one this policy allows for the socket's real type. A Unix socketpair has
/// no IP peer; it never leaves the sandbox.
#[cfg(target_os = "linux")]
fn connected_send_ok(fd: i32, policy: &Policy) -> Result<(), i32> {
    if let Some(tcp) = ip_transport(fd) {
        return match peer_addr(fd) {
            Peer::None => Ok(()),
            Peer::Ip(addr) if policy.allows(addr, tcp) => Ok(()),
            Peer::Ip(_) | Peer::Bad => Err(libc::EACCES),
        };
    }
    if unix_socket(fd) {
        Ok(())
    } else {
        Err(libc::EACCES)
    }
}
#[cfg(target_os = "linux")]
fn read_addr(tid: u32, ptr: u64, len: usize) -> Option<Vec<u8>> {
    if ptr == 0 || !(4..=128).contains(&len) {
        return None;
    }
    read_exact(tid, ptr, len)
}

#[cfg(target_os = "linux")]
fn read_exact(tid: u32, ptr: u64, len: usize) -> Option<Vec<u8>> {
    // A length past this cap is a bug in the caller. Refuse it before allocating.
    if len > 65_536 {
        return None;
    }
    if ptr == 0 && len == 0 {
        return Some(Vec::new());
    }
    if ptr == 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    if len == 0 || read_remote(tid, ptr, &mut buf) {
        Some(buf)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn read_remote(tid: u32, addr: u64, buf: &mut [u8]) -> bool {
    if buf.is_empty() {
        return true;
    }
    let local = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };
    let remote = libc::iovec {
        iov_base: addr as usize as *mut libc::c_void,
        iov_len: buf.len(),
    };
    (unsafe { libc::process_vm_readv(tid as i32, &local, 1, &remote, 1, 0) }) == buf.len() as isize
}

#[cfg(target_os = "linux")]
fn write_exact(tid: u32, addr: u64, buf: &[u8]) -> bool {
    let local = libc::iovec {
        iov_base: buf.as_ptr() as *mut libc::c_void,
        iov_len: buf.len(),
    };
    let remote = libc::iovec {
        iov_base: addr as usize as *mut libc::c_void,
        iov_len: buf.len(),
    };
    (unsafe { libc::process_vm_writev(tid as i32, &local, 1, &remote, 1, 0) }) == buf.len() as isize
}

#[cfg(target_os = "linux")]
/// Add one iovec length to the running total, or refuse. The check has to
/// happen before the add: in a release build `total += len` wraps, the cap
/// then passes, and `read_exact` allocates the wrapped length.
fn iov_budget(total: usize, len: usize) -> Option<usize> {
    let next = total.checked_add(len)?;
    if next > 65_536 {
        None
    } else {
        Some(next)
    }
}

#[cfg(target_os = "linux")]
fn read_iov(tid: u32, ptr: u64, n: usize) -> Option<Vec<Vec<u8>>> {
    let mut out = Vec::with_capacity(n);
    let mut total = 0usize;
    for i in 0..n {
        let mut ent = [0u8; 16];
        if !read_remote(tid, ptr + (i as u64) * 16, &mut ent) {
            return None;
        }
        let base = u64_at(&ent, 0);
        let len = u64_at(&ent, 8) as usize;
        total = iov_budget(total, len)?;
        out.push(read_exact(tid, base, len)?);
    }
    Some(out)
}

#[cfg(target_os = "linux")]
fn parse_sockaddr(buf: &[u8]) -> Option<SocketAddr> {
    if buf.len() < 4 {
        return None;
    }
    let family = u16::from_ne_bytes([buf[0], buf[1]]);
    let port = u16::from_be_bytes([buf[2], buf[3]]);
    if family == libc::AF_INET as u16 && buf.len() >= 8 {
        let ip = IpAddr::V4(Ipv4Addr::new(buf[4], buf[5], buf[6], buf[7]));
        Some(SocketAddr::new(normalize(ip), port))
    } else if family == libc::AF_INET6 as u16 && buf.len() >= 24 {
        let mut o = [0u8; 16];
        o.copy_from_slice(&buf[8..24]);
        Some(SocketAddr::new(
            normalize(IpAddr::V6(Ipv6Addr::from(o))),
            port,
        ))
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn dup_remote(tid: u32, fd: i32) -> Option<std::os::fd::OwnedFd> {
    let pidfd = pidfd_of(tid)?;
    let got = unsafe {
        libc::syscall(
            libc::SYS_pidfd_getfd,
            std::os::fd::AsRawFd::as_raw_fd(&pidfd),
            fd,
            0,
        )
    };
    if got < 0 {
        None
    } else {
        Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(got as i32) })
    }
}

#[cfg(target_os = "linux")]
fn pidfd_of(tid: u32) -> Option<std::os::fd::OwnedFd> {
    fn open(id: u32) -> Option<std::os::fd::OwnedFd> {
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, id, 0) };
        if fd < 0 {
            None
        } else {
            Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd as i32) })
        }
    }
    if let Some(fd) = open(tid) {
        return Some(fd);
    }
    let text = std::fs::read_to_string(format!("/proc/{tid}/status")).ok()?;
    let tgid = text
        .lines()
        .find_map(|l| l.strip_prefix("Tgid:")?.trim().parse::<u32>().ok())?;
    open(tgid)
}

#[cfg(target_os = "linux")]
fn u64_at(b: &[u8], off: usize) -> u64 {
    u64::from_ne_bytes(b[off..off + 8].try_into().unwrap())
}

#[cfg(target_os = "linux")]
fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_ne_bytes(b[off..off + 4].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy_of(url: &str) -> Policy {
        policy(Some(url)).unwrap()
    }

    #[test]
    fn a_loopback_gateway_is_only_that_socket() {
        let p = policy_of("http://127.0.0.1:9/v1");
        let gw = "127.0.0.1:9".parse().unwrap();
        assert!(p.allows(gw, true));
        assert!(!p.allows("127.0.0.1:10".parse().unwrap(), true));
        assert!(!p.allows("127.0.0.2:9".parse().unwrap(), true));
        assert!(!p.allows("[::1]:9".parse().unwrap(), true));
        assert!(!p.allows("[::ffff:127.0.0.1]:10".parse().unwrap(), true));
        // The mapped form of the gateway socket is the same destination.
        assert!(p.allows("[::ffff:127.0.0.1]:9".parse().unwrap(), true));
        assert!(!p.allows("10.1.2.3:9".parse().unwrap(), true));
        assert!(!p.allows("169.254.169.254:80".parse().unwrap(), true));
        assert!(!p.allows("0.0.0.0:9".parse().unwrap(), true));
        assert!(
            !p.allows(gw, false),
            "udp to the gateway is not the model call"
        );
    }

    #[test]
    fn metadata_and_unspecified_are_not_a_gateway() {
        for url in [
            "http://169.254.169.254/",
            "http://169.254.170.2/latest",
            "http://0.0.0.0:80/",
            "http://[::]/",
            "http://[fe80::1]/",
            "http://100.100.100.200/",
        ] {
            let err = policy(Some(url)).unwrap_err();
            assert!(
                err.contains("must not reach") || err.contains("resolves only"),
                "{url}: {err}"
            );
        }
    }

    #[test]
    fn the_seatbelt_names_localhost_or_every_host_by_port() {
        let mut loopback = policy_of("http://127.0.0.1:9/v1");
        loopback.dns = vec!["127.0.0.1".parse().unwrap(), "::1".parse().unwrap()];
        let text = macos_network(&loopback);
        assert!(text
            .contains("(allow network-outbound (literal \"/private/var/run/mDNSResponder\"))\n"));
        assert!(text.contains("(allow network-outbound (remote tcp \"localhost:9\"))\n"));
        assert!(text.contains("(allow network-outbound (remote udp \"localhost:53\"))\n"));
        assert!(text.contains("(allow network-outbound (remote tcp \"localhost:53\"))\n"));
        assert!(!text.contains("\"*:"), "{text}");
        assert!(!text.contains("*:*"), "{text}");

        let mut public = policy_of("http://192.0.2.10:443/v1");
        public.dns = vec!["192.0.2.53".parse().unwrap()];
        let text = macos_network(&public);
        assert!(text.contains("(allow network-outbound (remote tcp \"*:443\"))\n"));
        assert!(text.contains("(allow network-outbound (remote udp \"*:53\"))\n"));
        assert!(text.contains("(allow network-outbound (remote tcp \"*:53\"))\n"));
        assert!(!text.contains("localhost"), "{text}");
        assert!(!text.contains("192.0.2"), "{text}");
        assert!(!text.contains("*:*"), "{text}");

        // A non-loopback address on one port does not widen a loopback port.
        // One non-loopback resolver widens DNS to every host, still on port 53.
        let mut mixed = policy_of("http://[::1]:9/v1");
        mixed.tcp.push("192.0.2.10:8443".parse().unwrap());
        mixed.dns = vec!["127.0.0.1".parse().unwrap(), "192.0.2.53".parse().unwrap()];
        let text = macos_network(&mixed);
        assert!(text.contains("(allow network-outbound (remote tcp \"localhost:9\"))\n"));
        assert!(text.contains("(allow network-outbound (remote tcp \"*:8443\"))\n"));
        assert!(text.contains("(allow network-outbound (remote udp \"*:53\"))\n"));
        assert!(text.contains("(allow network-outbound (remote tcp \"*:53\"))\n"));
        assert!(!text.contains("localhost:53"), "{text}");
        assert!(!text.contains("*:*"), "{text}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_iov_length_cannot_wrap_past_the_cap() {
        assert_eq!(iov_budget(0, 0), Some(0));
        assert_eq!(iov_budget(0, 65_536), Some(65_536));
        assert_eq!(iov_budget(0, 65_537), None);
        assert_eq!(iov_budget(65_536, 1), None);
        assert_eq!(iov_budget(100, usize::MAX - 50), None);
        assert_eq!(iov_budget(usize::MAX, 1), None);
    }

    #[test]
    fn nameservers_are_port_53_only() {
        let p = policy(None).unwrap();
        for ip in &p.dns {
            let a = SocketAddr::new(*ip, 53);
            assert!(p.allows(a, false), "{a}");
            assert!(p.allows(a, true), "{a}");
            assert!(!p.allows(SocketAddr::new(*ip, 80), true));
        }
    }
}
