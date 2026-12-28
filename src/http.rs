use std::collections::BTreeMap;

use crate::key::hide_url_password;

#[cfg(feature = "native")]
use crate::VERSION;

/// A request target split into (is https, lowercase host, port).
#[cfg(feature = "native")]
fn split_target(url: &str) -> Option<(bool, String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let https = scheme.eq_ignore_ascii_case("https");
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (host, tail) = v6.split_once(']')?;
            (host, tail.strip_prefix(':'))
        }
        None => match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    let port = port
        .and_then(|p| p.parse().ok())
        .unwrap_or(if https { 443 } else { 80 });
    Some((https, host.to_ascii_lowercase(), port))
}

#[cfg(feature = "native")]
fn is_loopback(host: &str) -> bool {
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Whether a `no_proxy` list names this host: `*`, the host itself, or a
/// parent domain, each with an optional `:port`.
#[cfg(feature = "native")]
fn bypassed(host: &str, port: u16, list: &str) -> bool {
    list.split(',').any(|entry| {
        let entry = entry.trim().to_ascii_lowercase();
        if entry == "*" {
            return true;
        }
        let (name, only_port) = match entry.rsplit_once(':') {
            Some((name, p)) if !name.contains(':') && p.chars().all(|c| c.is_ascii_digit()) => {
                (name, p.parse::<u16>().ok())
            }
            _ => (entry.as_str(), None),
        };
        let name = name.trim_start_matches("*.").trim_start_matches('.');
        !name.is_empty()
            && only_port.is_none_or(|p| p == port)
            && (host == name || host.ends_with(&format!(".{name}")))
    })
}

/// What the environment says about proxying a request to `url`.
#[cfg(feature = "native")]
#[derive(Debug, Default, PartialEq)]
pub(crate) struct ProxyPick {
    /// The variable and the URL ureq will use.
    pub used: Option<(String, String)>,
    /// The first variable that applied but held a proxy anyr cannot use
    /// (`https://`, `socks5://`, a value ureq cannot read). It only matters
    /// when `used` is none: the request then goes direct.
    pub ignored: Option<(String, String)>,
}

/// The proxy URL a variable value names, or none when anyr cannot use it.
/// ureq speaks plain HTTP to an `http://` proxy only: it has no TLS to the
/// proxy, and its SOCKS connect has a race that can hang a fast local proxy
/// for the full timeout.
#[cfg(feature = "native")]
fn usable_proxy(value: &str) -> Option<String> {
    let value = match value.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => format!("http://{rest}"),
        Some(_) => return None,
        None => value.to_string(),
    };
    ureq::Proxy::new(&value).ok().map(|_| value)
}

/// `value` without credentials or a path, for a message.
#[cfg(feature = "native")]
fn masked_proxy(value: &str) -> String {
    let (scheme, rest) = match value.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => (String::new(), value),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    format!(
        "{scheme}{}",
        authority.rsplit('@').next().unwrap_or(authority)
    )
}

/// Which proxy variable serves a request to `url`.
///
/// A scheme's own variable wins (`https_proxy` for https, `http_proxy` for
/// http), then `all_proxy`; lowercase before uppercase, as curl reads them. An
/// empty value is unset. A value anyr cannot use is skipped for the next
/// variable, and remembered in `ignored`. `no_proxy` is a comma list of hosts
/// (a name also matches its subdomains, with or without a leading dot or
/// `*.`), each with an optional port, or `*`; CIDR ranges are not read.
/// Loopback never goes through a proxy: a gateway or relay on this machine is
/// not reachable from one.
#[cfg(feature = "native")]
pub(crate) fn pick_proxy(url: &str, var: &dyn Fn(&str) -> Option<String>) -> ProxyPick {
    let Some((https, host, port)) = split_target(url) else {
        return ProxyPick::default();
    };
    let read = |name: &str| {
        var(name)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    if is_loopback(&host) {
        return ProxyPick::default();
    }
    if ["no_proxy", "NO_PROXY"]
        .iter()
        .find_map(|n| read(n))
        .is_some_and(|list| bypassed(&host, port, &list))
    {
        return ProxyPick::default();
    }
    let own: [&str; 2] = if https {
        ["https_proxy", "HTTPS_PROXY"]
    } else {
        ["http_proxy", "HTTP_PROXY"]
    };
    let mut pick = ProxyPick::default();
    for name in own.into_iter().chain(["all_proxy", "ALL_PROXY"]) {
        let Some(value) = read(name) else { continue };
        match usable_proxy(&value) {
            Some(usable) => {
                pick.used = Some((name.to_string(), usable));
                return pick;
            }
            None => {
                pick.ignored
                    .get_or_insert_with(|| (name.to_string(), masked_proxy(&value)));
            }
        }
    }
    pick
}

/// The proxy URL the environment names for a request to `url`, or none.
#[cfg(feature = "native")]
pub(crate) fn proxy_for(url: &str, var: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    pick_proxy(url, var).used.map(|(_, proxy)| proxy)
}

#[cfg(feature = "native")]
fn env_pick(url: &str) -> ProxyPick {
    pick_proxy(url, &|k| std::env::var(k).ok())
}

/// Said when a request that got no answer went direct because the proxy the
/// environment names for it is not one anyr can use.
pub const PROXY_IGNORED: &str = "is not supported; anyr went direct";

/// Said when the proxy itself, not the gateway, turned a request down.
pub const PROXY_REFUSED: &str = "the proxy ";

/// `HTTPS_PROXY=socks5://host:1 is not supported; anyr went direct`, for a
/// request to `url` that the environment would have proxied.
#[cfg(feature = "native")]
fn ignored_proxy_note_with(url: &str, var: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let pick = pick_proxy(url, var);
    if pick.used.is_some() {
        return None;
    }
    pick.ignored
        .map(|(name, value)| format!("{name}={value} {PROXY_IGNORED}"))
}

/// The proxy note inside `why`, if `unreachable` put one there.
pub fn ignored_proxy_in(why: &str) -> Option<&str> {
    let end = why.find(PROXY_IGNORED)? + PROXY_IGNORED.len();
    let start = why[..end].rfind('(')? + 1;
    Some(&why[start..end])
}

/// What the proxy did, from `the proxy ` to the end of `why`, if it was the
/// proxy that turned the request down.
pub fn proxy_refusal_in(why: &str) -> Option<&str> {
    why.find(PROXY_REFUSED)
        .map(|i| why[i..].trim_end_matches('.'))
}

/// `%xx` turned back into the byte it stands for.
#[cfg(feature = "native")]
fn percent_decode(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        let escaped = tail
            .get(..2)
            .filter(|hex| first == b'%' && hex.iter().all(u8::is_ascii_hexdigit))
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        out.push(escaped.unwrap_or(first));
        rest = if escaped.is_some() { &tail[2..] } else { tail };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A proxy value split as ureq splits it: `user:password` if it has one, and
/// the server.
#[cfg(feature = "native")]
fn proxy_parts(proxy: &str) -> (Option<(&str, &str)>, &str) {
    let rest = proxy.split_once("://").map_or(proxy, |(_, rest)| rest);
    match rest.trim_end_matches('/').rsplit_once('@') {
        Some((sign_in, server)) => (sign_in.split_once(':'), server),
        None => (None, rest),
    }
}

#[cfg(feature = "native")]
fn is_plain_http(url: &str) -> bool {
    split_target(url).is_some_and(|(https, _, _)| !https)
}

/// The `[v6]:port` of a proxy named by an IPv6 address. ureq splits a proxy's
/// host from its port at the first colon, so it would look up `[`.
#[cfg(feature = "native")]
fn ipv6_proxy(proxy: &str) -> Option<String> {
    let authority = proxy_parts(proxy).1.split(['/', '?', '#']).next()?;
    if !authority.starts_with('[') {
        return None;
    }
    Some(if authority.ends_with(']') {
        format!("{authority}:80")
    } else {
        authority.to_string()
    })
}

/// A builder for requests to `url`: our user agent, and the proxy the
/// environment names for it.
#[cfg(feature = "native")]
#[allow(clippy::result_large_err)] // ureq's middleware fixes the closure type
pub(crate) fn builder_for(url: &str) -> ureq::AgentBuilder {
    let mut builder = ureq::AgentBuilder::new()
        .tls_connector(crate::tls::connector())
        .user_agent(&format!("anyr-cli/{VERSION}"));
    let Some((_, value)) = env_pick(url).used else {
        return builder;
    };
    let (sign_in, server) = proxy_parts(&value);
    let sign_in = sign_in
        .map(|(user, password)| format!("{}:{}", percent_decode(user), percent_decode(password)));
    // ureq takes the two as written, and signs in only on a CONNECT.
    let decoded = match &sign_in {
        Some(both) => format!("http://{both}@{server}"),
        None => value.clone(),
    };
    if let Ok(proxy) = ureq::Proxy::new(decoded) {
        builder = builder.proxy(proxy);
    }
    if let Some(both) = sign_in.filter(|_| is_plain_http(url)) {
        let header = format!(
            "Basic {}",
            crate::sandbox::modal::base64_encode(both.as_bytes())
        );
        // ureq keeps the header across a redirect, so one to https would send
        // it through the tunnel to another server: follow none.
        builder = builder.redirects(0).middleware(
            move |request: ureq::Request, next: ureq::MiddlewareNext| {
                next.handle(request.set("Proxy-Authorization", &header))
            },
        );
    }
    // Behind a proxy, the proxy's address is the only one ureq resolves.
    if let Some(at) = ipv6_proxy(&value) {
        builder = builder.resolver(move |_: &str| {
            std::net::ToSocketAddrs::to_socket_addrs(at.as_str()).map(Iterator::collect)
        });
    }
    builder
}

/// `ureq::get`, `post` and the rest, through the proxy that fits `url`.
#[cfg(feature = "native")]
pub(crate) fn request(method: &str, url: &str) -> ureq::Request {
    builder_for(url).build().request(method, url)
}

/// The shared 30 s agent for `url`. One per proxy and scheme (a plain http one
/// may sign in to its proxy), so connections are reused. `follow` is false for
/// a write: ureq would resend 301/302/303 as a GET and the command would exit 0.
#[cfg(feature = "native")]
fn shared_agent(url: &str, follow: bool) -> ureq::Agent {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type Key = (Option<String>, bool, bool);
    static AGENTS: OnceLock<Mutex<HashMap<Key, ureq::Agent>>> = OnceLock::new();
    let proxy = proxy_for(url, &|k| std::env::var(k).ok());
    let mut agents = AGENTS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    agents
        .entry((proxy, is_plain_http(url), follow))
        .or_insert_with(|| {
            let mut builder = builder_for(url).timeout(std::time::Duration::from_secs(30));
            // Do not turn redirects back on. A plain-http proxy sign-in already
            // set 0 so the password cannot follow a redirect.
            if !follow {
                builder = builder.redirects(0);
            }
            builder.build()
        })
        .clone()
}

#[cfg(feature = "native")]
fn agent_for(url: &str) -> ureq::Agent {
    shared_agent(url, true)
}

/// Writes do not follow redirects. Relay calls `builder_for` itself and is unchanged.
#[cfg(feature = "native")]
fn agent_noredir(url: &str) -> ureq::Agent {
    shared_agent(url, false)
}

/// Join a CLI profile `base_url` (`https://anyrouter.dev/api`, no `/v1`) with
/// an SDK path. JS `createClient` appends `/v1`, so credits is
/// `https://anyrouter.dev/api/v1/credits`.
pub fn join_api(base_url: &str, path: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    format!("{base}{path}")
}

#[cfg(feature = "native")]
fn with_auth(mut req: ureq::Request, api_key: Option<&str>) -> ureq::Request {
    crate::crash::http_crumb(req.url());
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        req = req.set("Authorization", &format!("Bearer {key}"));
    }
    req
}

/// `Could not reach <service>: <url>: <reason>` for a request that got no
/// HTTP answer. ureq nests an I/O error inside its own kind, so its text
/// repeats itself ("Network Error: Network Error: …"); name the cause once.
#[cfg(feature = "native")]
fn unreachable(service: &str, err: &ureq::Error) -> String {
    hide_url_password(&unreachable_with(service, err, &|k| std::env::var(k).ok()))
}

/// `unreachable` reading proxy variables through `var`.
#[cfg(feature = "native")]
fn unreachable_with(
    service: &str,
    err: &ureq::Error,
    var: &dyn Fn(&str) -> Option<String>,
) -> String {
    crate::exit::set_request_id(None);
    let ureq::Error::Transport(t) = err else {
        return format!("Could not reach {service}: {err}");
    };
    // A bad URL, scheme or proxy setting never reaches the network; it is
    // not a network failure (exit 7) and retrying cannot fix it.
    if matches!(
        t.kind(),
        ureq::ErrorKind::InvalidUrl
            | ureq::ErrorKind::UnknownScheme
            | ureq::ErrorKind::InvalidProxyUrl
            | ureq::ErrorKind::InsecureRequestHttpsOnly
            | ureq::ErrorKind::TooManyRedirects
    ) {
        return format!("Could not call {service}: {err}");
    }
    let proxy_error = matches!(
        t.kind(),
        ureq::ErrorKind::ProxyConnect | ureq::ErrorKind::ProxyUnauthorized
    );
    if proxy_error {
        return format!(
            "Could not reach {service}: {}{}",
            t.url().map(|u| format!("{u}: ")).unwrap_or_default(),
            proxy_refusal(
                t.url().map(|u| u.as_str()),
                t.kind() == ureq::ErrorKind::ProxyUnauthorized
            )
        );
    }
    let full = err.to_string();
    // A write that times out is a plain I/O error: EAGAIN on Unix, and
    // WSAETIMEDOUT with its own wording on Windows.
    let io_timeout = std::error::Error::source(err)
        .and_then(|e| e.downcast_ref::<std::io::Error>())
        .is_some_and(|e| {
            use std::io::ErrorKind::{TimedOut, WouldBlock};
            matches!(e.kind(), TimedOut | WouldBlock)
        });
    let reason = if io_timeout
        || full.to_ascii_lowercase().contains("timed out")
        || full.contains("os error 10060")
    {
        "timed out".to_string()
    } else {
        match t.kind() {
            ureq::ErrorKind::Dns => "DNS lookup failed".to_string(),
            ureq::ErrorKind::ConnectionFailed => "could not connect".to_string(),
            _ => {
                let deepest = std::error::Error::source(err)
                    .map(|e| e.to_string())
                    .or_else(|| t.message().map(str::to_string))
                    .unwrap_or_else(|| t.kind().to_string());
                let kind = format!("{}: ", t.kind());
                let mut d = deepest.as_str();
                while let Some(rest) = d.strip_prefix(&kind) {
                    d = rest;
                }
                d.to_string()
            }
        }
    };
    // A request that went direct because its proxy is not one anyr can use
    // fails like any other; name the proxy, or the user never learns why.
    let note = t
        .url()
        .and_then(|u| ignored_proxy_note_with(u.as_str(), var))
        .map(|n| format!(" ({n})"))
        .unwrap_or_default();
    match t.url() {
        Some(url) => format!("Could not reach {service}: {url}: {reason}{note}"),
        None => format!("Could not reach {service}: {reason}{note}"),
    }
}

/// What the proxy for `url` did, for a CONNECT it turned down: `PROXY_REFUSED`
/// and the proxy, so the failure is not read as the gateway's.
#[cfg(feature = "native")]
fn proxy_refusal(url: Option<&str>, unauthorized: bool) -> String {
    let who = url
        .and_then(|u| env_pick(u).used)
        .map(|(name, value)| format!("{PROXY_REFUSED}{} ({name})", masked_proxy(&value)))
        .unwrap_or_else(|| format!("{PROXY_REFUSED}you set"));
    if unauthorized {
        format!("{who} wants a user and password; put them in the proxy URL")
    } else {
        format!("{who} would not open a tunnel to the gateway")
    }
}

/// The proxy, not the gateway, answered a plain-http request with `status`:
/// a 407 only a proxy sends, or a 5xx with none of the ids the gateway puts on
/// its own answers. (A request to an https gateway is tunnelled, so a proxy
/// that refuses it surfaces as `proxy_refusal` instead.)
#[cfg(feature = "native")]
fn proxy_status(service: &str, status: u16, resp: &ureq::Response) -> Option<String> {
    let url = resp.get_url();
    if split_target(url)?.0 {
        return None;
    }
    let (name, value) = env_pick(url).used?;
    let from_gateway = resp
        .header("x-request-id")
        .or_else(|| resp.header("cf-ray"));
    if !(status == 407 || matches!(status, 502..=504) && from_gateway.is_none()) {
        return None;
    }
    crate::exit::set_request_id(None);
    let url = hide_url_password(url);
    Some(format!(
        "Could not reach {service}: {url}: {PROXY_REFUSED}{} ({name}) answered {status}, not the gateway",
        masked_proxy(&value)
    ))
}

/// Keep a failed response's request id for the error envelope; forget it on
/// success so it never labels an unrelated error.
#[cfg(feature = "native")]
fn note_request_id(resp: &ureq::Response) {
    let id = (!(200..300).contains(&resp.status()))
        .then(|| {
            resp.header("x-request-id")
                .or_else(|| resp.header("cf-ray"))
        })
        .flatten()
        .map(str::to_string);
    crate::exit::set_request_id(id);
}

/// ureq already inflates one `Content-Encoding: gzip`. The models list is
/// gzip again inside that, and `into_string` turns the leftover into "".
#[cfg(feature = "native")]
const RESPONSE_BYTE_LIMIT: usize = 10 * 1024 * 1024;

#[cfg(feature = "native")]
fn response_text(resp: ureq::Response) -> std::io::Result<String> {
    use std::io::Read;
    // ureq takes a connection lost inside a chunk for the end of the body, so
    // only the JSON itself can tell.
    let has = |name: &str, what: &str| {
        resp.header(name)
            .is_some_and(|v| v.to_ascii_lowercase().contains(what))
    };
    let chunked = has("transfer-encoding", "chunked");
    let mut raw = Vec::new();
    let mut reader = resp.into_reader().take(RESPONSE_BYTE_LIMIT as u64 + 1);
    reader.read_to_end(&mut raw)?;
    if raw.len() > RESPONSE_BYTE_LIMIT {
        return Err(std::io::Error::other("it is larger than 10 MB"));
    }
    let bytes = inflate_gzip_layers(&raw, RESPONSE_BYTE_LIMIT);
    let text =
        String::from_utf8(bytes).map_err(|_| std::io::Error::other("it is not UTF-8 text"))?;
    if chunked && ends_early(&text) {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok(text)
}

/// Whether `text` is JSON that stops before its end.
#[cfg(feature = "native")]
fn ends_early(text: &str) -> bool {
    text.trim_start().starts_with(['{', '['])
        && serde_json::from_str::<serde::de::IgnoredAny>(text).is_err_and(|e| e.is_eof())
}

/// Status and body. A success whose body stops short is an error, or half a
/// reply would pass for all of it; a failed status says enough without one.
#[cfg(feature = "native")]
fn read_reply(service: &str, resp: ureq::Response) -> Result<(u16, String), String> {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionReset, InvalidInput, UnexpectedEof};
    let status = resp.status();
    let url = hide_url_password(resp.get_url());
    match response_text(resp) {
        Ok(body) => Ok((status, body)),
        Err(e) if (200..300).contains(&status) => {
            let why = match e.kind() {
                ConnectionAborted | ConnectionReset | InvalidInput | UnexpectedEof => {
                    "the reply was cut off".to_string()
                }
                _ => e.to_string(),
            };
            Err(format!(
                "Could not read the reply from {service}: {url}: {why}"
            ))
        }
        Err(_) => Ok((status, String::new())),
    }
}

/// Inflate a gzip member that is still sitting in the body, at most twice.
fn inflate_gzip_layers(raw: &[u8], limit: usize) -> Vec<u8> {
    let mut cur = raw.to_vec();
    for _ in 0..2 {
        match gunzip_member(&cur, limit) {
            Some(next) => cur = next,
            None => break,
        }
    }
    cur
}

fn gunzip_member(raw: &[u8], limit: usize) -> Option<Vec<u8>> {
    if raw.len() < 18 || raw[0] != 0x1f || raw[1] != 0x8b || raw[2] != 8 {
        return None;
    }
    let flags = raw[3];
    let mut i = 10usize;
    if flags & 0x04 != 0 {
        if i + 2 > raw.len() {
            return None;
        }
        let xlen = u16::from_le_bytes([raw[i], raw[i + 1]]) as usize;
        i += 2 + xlen;
    }
    if flags & 0x08 != 0 {
        let end = raw[i..].iter().position(|b| *b == 0)?;
        i += end + 1;
    }
    if flags & 0x10 != 0 {
        let end = raw[i..].iter().position(|b| *b == 0)?;
        i += end + 1;
    }
    if flags & 0x02 != 0 {
        i += 2;
    }
    if i + 8 > raw.len() {
        return None;
    }
    miniz_oxide::inflate::decompress_to_vec_with_limit(&raw[i..raw.len() - 8], limit).ok()
}

#[cfg(feature = "native")]
fn into_status_body(result: Result<ureq::Response, ureq::Error>) -> Result<(u16, String), String> {
    if let Ok(resp) | Err(ureq::Error::Status(_, resp)) = &result {
        note_request_id(resp);
    }
    match result {
        Ok(resp) => read_reply("AnyRouter", resp),
        Err(ureq::Error::Status(code, resp)) => {
            if let Some(why) = proxy_status("AnyRouter", code, &resp) {
                return Err(why);
            }
            read_reply("AnyRouter", resp)
        }
        Err(err) => Err(unreachable("AnyRouter", &err)),
    }
}

#[cfg(feature = "native")]
fn is_read(method: &str) -> bool {
    method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD")
}

/// Where a `Location` points, with any `user:password@` removed.
#[cfg(feature = "native")]
fn redirect_target(from: &str, location: &str) -> String {
    let location = location.trim();
    let joined = if let Some(rest) = location.strip_prefix("//") {
        let scheme = from.split("://").next().unwrap_or("http");
        format!("{scheme}://{rest}")
    } else if location.contains("://") {
        location.to_string()
    } else if let Some((origin, path)) = split_origin(from) {
        if location.starts_with('/') {
            format!("{origin}{location}")
        } else if location.starts_with(['?', '#']) {
            let path_only = path.split(['?', '#']).next().unwrap_or("/");
            let path_only = if path_only.is_empty() { "/" } else { path_only };
            format!("{origin}{path_only}{location}")
        } else {
            let path_only = path.split(['?', '#']).next().unwrap_or("/");
            let dir = match path_only.rfind('/') {
                Some(i) => &path_only[..=i],
                None => "/",
            };
            format!("{origin}{dir}{location}")
        }
    } else {
        location.to_string()
    };
    hide_url_password(&joined)
}

#[cfg(feature = "native")]
fn split_origin(url: &str) -> Option<(&str, &str)> {
    let i = url.find("://")?;
    let rest = &url[i + 3..];
    let auth = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some((&url[..i + 3 + auth], &url[i + 3 + auth..]))
}

/// 301/302/303 on a write. ureq would send it again as a GET with no key.
#[cfg(feature = "native")]
fn redirected_write(method: &str, resp: &ureq::Response) -> Option<String> {
    if is_read(method) || !matches!(resp.status(), 301..=303) {
        return None;
    }
    let loc = resp.header("location")?;
    Some(format!(
        "The gateway redirected the request to {} (HTTP {}).",
        redirect_target(resp.get_url(), loc),
        resp.status()
    ))
}

#[cfg(feature = "native")]
fn stop_write_redirect(
    method: &str,
    result: Result<ureq::Response, ureq::Error>,
) -> Result<Result<ureq::Response, ureq::Error>, String> {
    if let Ok(resp) | Err(ureq::Error::Status(_, resp)) = &result {
        if let Some(msg) = redirected_write(method, resp) {
            note_request_id(resp);
            return Err(msg);
        }
    }
    Ok(result)
}

#[cfg(feature = "native")]
fn finish(
    method: &str,
    result: Result<ureq::Response, ureq::Error>,
) -> Result<(u16, String), String> {
    into_status_body(stop_write_redirect(method, result)?)
}

#[cfg(feature = "native")]
pub fn http_get(url: &str, api_key: Option<&str>) -> Result<(u16, String), String> {
    into_status_body(with_auth(agent_for(url).get(url), api_key).call())
}

/// Wait before the one retry of an idempotent GET.
#[cfg(feature = "native")]
const RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_millis(300);

/// A retry that would get less than this of a lookup's limit is not worth it.
#[cfg(feature = "native")]
const MIN_RETRY_BUDGET: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether an idempotent GET that ended this way may be sent once more: a
/// gateway that answered 502/503/504, or a connection the peer reset. A
/// timeout is not retried; that would double the wait.
#[cfg(feature = "native")]
fn is_transient(result: &Result<ureq::Response, ureq::Error>) -> bool {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionReset};
    match result {
        Err(ureq::Error::Status(502..=504, _)) => true,
        Err(ureq::Error::Transport(t)) => std::error::Error::source(t)
            .and_then(|e| e.downcast_ref::<std::io::Error>())
            .is_some_and(|e| matches!(e.kind(), ConnectionReset | ConnectionAborted)),
        _ => false,
    }
}

/// GET that is sent a second time after a short pause when the first try hit
/// a transient failure. Only for idempotent reads: never a POST. With a
/// `timeout`, the retry gets what is left of it and is skipped when too
/// little is.
#[cfg(feature = "native")]
#[allow(clippy::result_large_err)]
fn get_retrying(
    url: &str,
    api_key: Option<&str>,
    timeout: Option<std::time::Duration>,
) -> Result<(u16, String), String> {
    let start = std::time::Instant::now();
    let send = |limit: Option<std::time::Duration>| {
        let agent = limit.map_or_else(|| agent_for(url), |t| lookup_agent(url, t));
        with_auth(agent.get(url), api_key).call()
    };
    let first = send(timeout);
    let left = timeout.map(|t| t.saturating_sub(start.elapsed() + RETRY_BACKOFF));
    if !is_transient(&first) || left.is_some_and(|l| l < MIN_RETRY_BUDGET) {
        return into_status_body(first);
    }
    std::thread::sleep(RETRY_BACKOFF);
    into_status_body(send(left))
}

/// What a lookup reads when its deadline passed before it started: the same
/// words as one that timed out on the wire, with the ignored proxy named.
pub fn lookup_expired(url: &str) -> String {
    #[cfg(feature = "native")]
    return expired_with(url, &|k| std::env::var(k).ok());
    #[cfg(not(feature = "native"))]
    format!(
        "Could not reach AnyRouter: {}: timed out",
        hide_url_password(url)
    )
}

#[cfg(feature = "native")]
fn expired_with(url: &str, var: &dyn Fn(&str) -> Option<String>) -> String {
    let note = ignored_proxy_note_with(url, var)
        .map(|n| format!(" ({n})"))
        .unwrap_or_default();
    let url = hide_url_password(url);
    format!("Could not reach AnyRouter: {url}: timed out{note}")
}

/// `http_get`, retried once on a transient failure. For reads the CLI shows.
#[cfg(feature = "native")]
pub fn http_get_retrying(url: &str, api_key: Option<&str>) -> Result<(u16, String), String> {
    get_retrying(url, api_key, None)
}

/// `http_get_timeout`, retried once inside the same overall limit.
#[cfg(feature = "native")]
pub fn http_get_retrying_within(
    url: &str,
    api_key: Option<&str>,
    timeout: std::time::Duration,
) -> Result<(u16, String), String> {
    get_retrying(url, api_key, Some(timeout))
}

/// An agent for one optional lookup. ureq bounds a connect by `timeout_connect`
/// (30 s unless set), not by a request's overall `timeout`, so a blackholed
/// host would hold the lookup for 30 s past its limit. Here both share one limit.
#[cfg(feature = "native")]
fn lookup_agent(url: &str, timeout: std::time::Duration) -> ureq::Agent {
    let proxy_at = env_pick(url).used.and_then(|(_, p)| ipv6_proxy(&p));
    builder_for(url)
        .timeout(timeout)
        .timeout_connect(timeout)
        .resolver(move |netloc: &str| {
            resolve_within(proxy_at.as_deref().unwrap_or(netloc), timeout, |name| {
                std::net::ToSocketAddrs::to_socket_addrs(name).map(Iterator::collect)
            })
        })
        .build()
}

/// `host` of `host:port` or `[v6]:port` is an IP, so resolving it cannot block.
#[cfg(feature = "native")]
fn host_is_ip_literal(netloc: &str) -> bool {
    let host = if let Some(rest) = netloc.strip_prefix('[') {
        let Some((host, _)) = rest.split_once(']') else {
            return false;
        };
        host
    } else {
        let Some((host, port)) = netloc.rsplit_once(':') else {
            return false;
        };
        if port.parse::<u16>().is_err() {
            return false;
        }
        host
    };
    host.parse::<std::net::IpAddr>().is_ok()
}

/// `lookup` of a host name, given up after `limit`. ureq starts its timeouts
/// after the name is resolved, and the system resolver has none of its own, so
/// a dead DNS server held a lookup for as long as it liked. The lookup keeps
/// running on its thread; its answer is dropped.
#[cfg(feature = "native")]
fn resolve_within(
    netloc: &str,
    limit: std::time::Duration,
    lookup: impl FnOnce(&str) -> std::io::Result<Vec<std::net::SocketAddr>> + Send + 'static,
) -> std::io::Result<Vec<std::net::SocketAddr>> {
    // An IP literal cannot block in the resolver. Spawning a thread to parse
    // `127.0.0.1:port` was pure startup cost on every timed lookup.
    if host_is_ip_literal(netloc) {
        return lookup(netloc);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let name = netloc.to_string();
    std::thread::spawn(move || {
        let _ = tx.send(lookup(&name));
    });
    rx.recv_timeout(limit).unwrap_or_else(|_| {
        Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!("timed out resolving {netloc}"),
        ))
    })
}

/// GET with its own overall timeout, for optional lookups a launch must not wait on.
#[cfg(feature = "native")]
pub fn http_get_timeout(
    url: &str,
    api_key: Option<&str>,
    timeout: std::time::Duration,
) -> Result<(u16, String), String> {
    into_status_body(with_auth(lookup_agent(url, timeout).get(url), api_key).call())
}

#[cfg(feature = "native")]
fn into_status_body_labeled(
    result: Result<ureq::Response, ureq::Error>,
    service: &str,
) -> Result<(u16, String), String> {
    if let Ok(resp) | Err(ureq::Error::Status(_, resp)) = &result {
        note_request_id(resp);
    }
    match result {
        Ok(resp) => read_reply(service, resp),
        Err(ureq::Error::Status(code, resp)) => {
            if let Some(why) = proxy_status(service, code, &resp) {
                return Err(why);
            }
            read_reply(service, resp)
        }
        Err(err) => Err(unreachable(service, &err)),
    }
}

/// Authenticated GitHub REST GET. `token` must be non-empty — never call
/// `api.github.com` without it (unauth quota returns 403 from shared IPs).
#[cfg(feature = "native")]
pub fn http_get_github(url: &str, token: &str) -> Result<(u16, String), String> {
    let req = agent_for(url)
        .get(url)
        .set("Accept", "application/vnd.github+json")
        .set("X-GitHub-Api-Version", "2022-11-28")
        .set("Authorization", &format!("Bearer {token}"));
    into_status_body_labeled(req.call(), "GitHub Releases")
}

/// Unauthenticated GitHub REST GET for public repos. Works from home
/// networks (60 req/hour); shared IPs (CI) may get 403 and should use
/// `http_get_github` with a token instead.
#[cfg(feature = "native")]
pub fn http_get_github_unauth(url: &str) -> Result<(u16, String), String> {
    let req = agent_for(url)
        .get(url)
        .set("Accept", "application/vnd.github+json")
        .set("X-GitHub-Api-Version", "2022-11-28")
        .set("User-Agent", &format!("anyr-cli/{VERSION}"));
    into_status_body_labeled(req.call(), "GitHub Releases")
}

/// `github.com` HTML (releases listing / expanded_assets). Not the REST API.
#[cfg(feature = "native")]
pub fn http_get_web(url: &str) -> Result<(u16, String), String> {
    into_status_body_labeled(agent_for(url).get(url).call(), "GitHub")
}

#[cfg(feature = "native")]
pub fn http_post(
    url: &str,
    api_key: Option<&str>,
    json_body: Option<&str>,
) -> Result<(u16, String), String> {
    let req =
        with_auth(agent_noredir(url).post(url), api_key).set("Content-Type", "application/json");
    finish("POST", req.send_string(json_body.unwrap_or("{}")))
}

/// Connect and per-read limits for a call that may run a model. There is no
/// overall timeout: a long answer must not be cut off at 30s.
#[cfg(feature = "native")]
fn model_agent(url: &str) -> ureq::Agent {
    builder_for(url)
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(300))
        // ureq waits this long twice: for the write, and again when it closes.
        .timeout_write(std::time::Duration::from_secs(150))
        .redirects(0)
        .build()
}

/// POST for a path that may run a model (`anyr api`, decisions), with any
/// extra headers.
#[cfg(feature = "native")]
pub fn http_post_model(
    url: &str,
    api_key: Option<&str>,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let mut req = with_auth(model_agent(url).post(url), api_key);
    for (k, v) in headers {
        req = req.set(k, v);
    }
    let req = req.set("Content-Type", "application/json");
    finish("POST", req.send_string(body.unwrap_or("{}")))
}

/// POST JSON and hand back the status plus the unread body, for SSE streams.
/// No overall timeout: a long answer must not be cut off at 30s.
#[cfg(feature = "native")]
pub fn http_post_stream(
    url: &str,
    api_key: &str,
    json_body: &str,
) -> Result<(u16, Box<dyn std::io::Read + Send + Sync>), String> {
    http_post_stream_headers(url, api_key, json_body).map(|(status, _, reader)| (status, reader))
}

/// `http_post_stream` that also returns the response headers (lowercased names).
#[cfg(feature = "native")]
pub fn http_post_stream_headers(
    url: &str,
    api_key: &str,
    json_body: &str,
) -> Result<StreamReply, String> {
    // The read limit also makes a reader thread left behind by a cancel give up.
    let req = with_auth(model_agent(url).post(url), Some(api_key))
        .set("Content-Type", "application/json")
        .set("Accept", "text/event-stream");
    let resp = match req.send_string(json_body) {
        Ok(resp) => resp,
        Err(ureq::Error::Status(_, resp)) => resp,
        Err(err) => return Err(unreachable("AnyRouter", &err)),
    };
    if let Some(msg) = redirected_write("POST", &resp) {
        note_request_id(&resp);
        return Err(msg);
    }
    note_request_id(&resp);
    let status = resp.status();
    let headers = resp
        .headers_names()
        .into_iter()
        .filter_map(|n| {
            resp.header(&n)
                .map(|v| (n.to_ascii_lowercase(), v.to_string()))
        })
        .collect();
    Ok((status, headers, resp.into_reader()))
}

/// Status, headers and the unread body of a streamed reply.
#[cfg(feature = "native")]
pub type StreamReply = (
    u16,
    Vec<(String, String)>,
    Box<dyn std::io::Read + Send + Sync>,
);

/// `HTTP <status>: <server message>` for a failed API call.
pub fn error_message(status: u16, body: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    let msg = v
        .pointer("/error/message")
        .or_else(|| v.get("error"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            body.split_whitespace()
                .take(30)
                .collect::<Vec<_>>()
                .join(" ")
        });
    format!("HTTP {status}: {msg}")
}

/// `error_message` tagged with the exit code its status maps to (401/403 → 3,
/// 402 → 4, a 403 for a BYOK model → 5, 429 → 6). Use it for an error a command returns; keep
/// `error_message` for text shown inside other output.
pub fn status_error(status: u16, body: &str) -> String {
    crate::exit::tag(
        crate::exit::for_response(status, body),
        error_message(status, body),
    )
}

/// Status, lowercased response headers, body.
pub type HttpReply = (u16, Vec<(String, String)>, String);

/// Non-streaming JSON POST that also returns the response headers (names
/// lowercased), for callers that read `x-anyrouter-*`. 120s total timeout.
#[cfg(feature = "native")]
pub fn http_post_json_headers(
    url: &str,
    api_key: &str,
    json_body: &str,
) -> Result<HttpReply, String> {
    post_json(url, api_key, json_body, None)
}

/// A JSON-RPC POST to the MCP gateway, which refuses a request that does not
/// accept both reply forms. Sent once: a tool call may not be repeatable.
#[cfg(feature = "native")]
pub fn http_post_mcp(url: &str, api_key: &str, json_body: &str) -> Result<(u16, String), String> {
    let accept = Some("application/json, text/event-stream");
    post_json(url, api_key, json_body, accept).map(|(status, _, body)| (status, body))
}

#[cfg(not(feature = "native"))]
pub fn http_post_mcp(
    _url: &str,
    _api_key: &str,
    _json_body: &str,
) -> Result<(u16, String), String> {
    no_network()
}

#[cfg(feature = "native")]
fn post_json(
    url: &str,
    api_key: &str,
    json_body: &str,
    accept: Option<&str>,
) -> Result<HttpReply, String> {
    let agent = builder_for(url)
        .timeout(std::time::Duration::from_secs(120))
        .redirects(0)
        .build();
    let mut req = with_auth(agent.post(url), Some(api_key)).set("Content-Type", "application/json");
    if let Some(accept) = accept {
        req = req.set("Accept", accept);
    }
    let resp = match req.send_string(json_body) {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(err) => return Err(unreachable("AnyRouter", &err)),
    };
    if let Some(msg) = redirected_write("POST", &resp) {
        note_request_id(&resp);
        return Err(msg);
    }
    note_request_id(&resp);
    let status = resp.status();
    let headers = resp
        .headers_names()
        .into_iter()
        .filter_map(|n| {
            resp.header(&n)
                .map(|v| (n.to_ascii_lowercase(), v.to_string()))
        })
        .collect();
    let (_, body) = read_reply("AnyRouter", resp)?;
    Ok((status, headers, body))
}

/// Any method with extra request headers (`anyr api -H k:v`, Idempotency-Key).
#[cfg(feature = "native")]
pub fn http_send(
    method: &str,
    url: &str,
    api_key: Option<&str>,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let agent = if is_read(method) {
        agent_for(url)
    } else {
        agent_noredir(url)
    };
    let mut req = with_auth(agent.request(method, url), api_key);
    for (k, v) in headers {
        req = req.set(k, v);
    }
    match body {
        Some(b) => finish(
            method,
            req.set("Content-Type", "application/json").send_string(b),
        ),
        None => finish(method, req.call()),
    }
}

#[cfg(feature = "native")]
pub fn http_delete(url: &str, api_key: Option<&str>) -> Result<(u16, String), String> {
    finish(
        "DELETE",
        with_auth(agent_noredir(url).delete(url), api_key).call(),
    )
}

#[cfg(feature = "native")]
pub fn http_patch(
    url: &str,
    api_key: Option<&str>,
    json_body: Option<&str>,
) -> Result<(u16, String), String> {
    let req =
        with_auth(agent_noredir(url).patch(url), api_key).set("Content-Type", "application/json");
    finish("PATCH", req.send_string(json_body.unwrap_or("{}")))
}

/// PUT a local file as the raw request body, buffered from disk.
#[cfg(feature = "native")]
pub fn http_put_file(
    url: &str,
    api_key: Option<&str>,
    path: &std::path::Path,
) -> Result<(u16, String), String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let len = file
        .metadata()
        .map_err(|e| format!("Could not stat {}: {e}", path.display()))?
        .len();
    // Buffer first, then check the size (#223). A file that shrinks or grows
    // mid-upload must fail here as "changed while publishing" instead of
    // sending a short body and waiting out the server's timeout.
    let mut body = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut body)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    if body.len() as u64 != len {
        return Err(format!("File {} changed while publishing", path.display()));
    }
    let len = body.len();
    let req = with_auth(agent_noredir(url).put(url), api_key)
        .set("Content-Type", "application/octet-stream")
        .set("Content-Length", &len.to_string());
    finish("PUT", req.send(std::io::Cursor::new(body)))
}

/// POST the native Decisions envelope and return the structured response.
/// The endpoint is intentionally `/v1/decisions`; `/v1/systemone` is an API
/// alias, not a chat-completions fallback.
pub fn create_decision(
    base_url: &str,
    api_key: &str,
    body: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let url = join_api(base_url, "/v1/decisions");
    let json = serde_json::to_string(body)
        .map_err(|err| format!("Could not encode decision request: {err}"))?;
    let (status, response) = http_post_model(&url, Some(api_key), &[], Some(&json))?;
    if !(200..300).contains(&status) {
        return Err(crate::exit::tag(
            crate::exit::for_response(status, &response),
            decision_error(status, &response),
        ));
    }
    serde_json::from_str(&response).map_err(|err| format!("Invalid decision response: {err}"))
}

/// The server's `error.message` says what to fix (for example a question with
/// no `instructions`); a bare status code does not.
fn decision_error(status: u16, body: &str) -> String {
    let detail = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.pointer("/error/message")?.as_str().map(str::to_string));
    match detail {
        Some(msg) => format!("Decision request failed (HTTP {status}): {msg}"),
        None => format!("Decision request failed (HTTP {status})."),
    }
}

#[cfg(not(feature = "native"))]
fn no_network() -> Result<(u16, String), String> {
    Err("network is not available in the browser demo".into())
}

#[cfg(not(feature = "native"))]
pub fn http_get(_url: &str, _api_key: Option<&str>) -> Result<(u16, String), String> {
    no_network()
}

#[cfg(not(feature = "native"))]
pub fn http_get_timeout(
    _url: &str,
    _api_key: Option<&str>,
    _timeout: std::time::Duration,
) -> Result<(u16, String), String> {
    Err("HTTP is not available in the browser demo".into())
}

#[cfg(not(feature = "native"))]
pub use self::{http_get as http_get_retrying, http_get_timeout as http_get_retrying_within};

#[cfg(not(feature = "native"))]
pub fn http_get_github(_url: &str, _token: &str) -> Result<(u16, String), String> {
    no_network()
}

#[cfg(not(feature = "native"))]
pub fn http_get_github_unauth(_url: &str) -> Result<(u16, String), String> {
    no_network()
}

#[cfg(not(feature = "native"))]
pub fn http_get_web(_url: &str) -> Result<(u16, String), String> {
    no_network()
}

#[cfg(not(feature = "native"))]
pub fn http_post(
    _url: &str,
    _api_key: Option<&str>,
    _json_body: Option<&str>,
) -> Result<(u16, String), String> {
    no_network()
}

#[cfg(not(feature = "native"))]
pub fn http_post_model(
    _url: &str,
    _api_key: Option<&str>,
    _headers: &[(String, String)],
    _body: Option<&str>,
) -> Result<(u16, String), String> {
    no_network()
}

#[cfg(not(feature = "native"))]
pub fn http_post_json_headers(
    _url: &str,
    _api_key: &str,
    _json_body: &str,
) -> Result<HttpReply, String> {
    Err("network is not available in the browser demo".into())
}

#[cfg(not(feature = "native"))]
pub fn http_send(
    _method: &str,
    _url: &str,
    _api_key: Option<&str>,
    _headers: &[(String, String)],
    _body: Option<&str>,
) -> Result<(u16, String), String> {
    no_network()
}

#[cfg(not(feature = "native"))]
pub fn http_delete(_url: &str, _api_key: Option<&str>) -> Result<(u16, String), String> {
    no_network()
}

#[cfg(not(feature = "native"))]
pub fn http_patch(
    _url: &str,
    _api_key: Option<&str>,
    _json_body: Option<&str>,
) -> Result<(u16, String), String> {
    no_network()
}

#[cfg(not(feature = "native"))]
pub fn http_put_file(
    _url: &str,
    _api_key: Option<&str>,
    _path: &std::path::Path,
) -> Result<(u16, String), String> {
    no_network()
}

/// GET `{base}/v1/credits`. 401 = rejected. 403 falls back to GET `{base}/v1/models`.
pub fn validate_key(base_url: &str, api_key: &str) -> Result<(), String> {
    let credits_url = join_api(base_url, "/v1/credits");
    let (status, _body) = http_get(&credits_url, Some(api_key))?;
    match status {
        200..=299 => Ok(()),
        401 => Err("AnyRouter key was rejected. Check the key in Dashboard -> Keys.".into()),
        403 => {
            let models_url = join_api(base_url, "/v1/models");
            let (probe, _) = http_get(&models_url, Some(api_key))?;
            if (200..300).contains(&probe) {
                Ok(())
            } else if probe == 401 {
                Err("AnyRouter key was rejected. Check the key in Dashboard -> Keys.".into())
            } else {
                Err("HTTP 403 from GET /credits".into())
            }
        }
        other => Err(format!("Could not validate key (HTTP {other}).")),
    }
}

#[derive(Debug, Clone, Default)]
pub struct CatalogModel {
    pub id: String,
    pub name: Option<String>,
    pub owned_by: Option<String>,
    pub context_length: Option<i64>,
    pub max_completion_tokens: Option<i64>,
    pub capabilities: Vec<String>,
    pub pricing: Option<ModelPricing>,
    /// Unix seconds the model joined the catalog.
    pub created: Option<i64>,
    /// What the gateway says about routing this model for the caller now.
    /// None when the response has no such field (an older gateway).
    pub routable: Option<bool>,
}

/// The `/v1/models` field that says whether the caller can route a model now.
/// A model with `false` here is not offered by any picker or agent model list.
pub const ROUTABLE_FIELD: &str = "can_route";

/// USD per 1M tokens, as the catalog lists it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelPricing {
    pub input: f64,
    pub output: f64,
    /// Cache-read price of an upstream that charges exactly `input`/`output`.
    pub cached_input: Option<f64>,
    pub list_input: Option<f64>,
    pub list_output: Option<f64>,
    /// `free`, `byok` or `credits`.
    pub billing: Option<String>,
}

pub fn fetch_models(base_url: &str, api_key: Option<&str>) -> Result<Vec<CatalogModel>, String> {
    fetch_models_sorted(base_url, api_key, "usage")
}

pub fn fetch_models_sorted(
    base_url: &str,
    api_key: Option<&str>,
    sort: &str,
) -> Result<Vec<CatalogModel>, String> {
    let path = format!("/v1/models?privacy=0&sort={sort}");
    let url = join_api(base_url, &path);
    let (status, body) = http_get_retrying(&url, api_key)?;
    if !(200..300).contains(&status) {
        return Err(status_failure("models", status));
    }
    parse_models_body(&body)
}

/// `fetch_models` with an overall timeout, for a launch that must not wait long.
#[cfg(feature = "native")]
pub fn fetch_models_timeout(
    base_url: &str,
    api_key: Option<&str>,
    timeout: std::time::Duration,
) -> Result<Vec<CatalogModel>, String> {
    let url = join_api(base_url, "/v1/models?privacy=0&sort=usage");
    let (status, body) = http_get_retrying_within(&url, api_key, timeout)?;
    if !(200..300).contains(&status) {
        return Err(status_failure("models", status));
    }
    parse_models_body(&body)
}

/// What `GET /v1/models/{id}` said about one model's context window.
#[cfg(feature = "native")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelWindow {
    Known(i64),
    /// The model exists and lists no window.
    Unlisted,
    /// 404: an alias or an id the gateway does not know by this name.
    NotFound,
}

/// One model's context window from `GET /v1/models/{id}` (a few KB, not the
/// whole catalog).
#[cfg(feature = "native")]
pub fn fetch_model_window(
    base_url: &str,
    api_key: Option<&str>,
    id: &str,
    timeout: std::time::Duration,
) -> Result<ModelWindow, String> {
    let path = format!("/v1/models/{}", encode_path(id));
    let (status, body) = http_get_retrying_within(&join_api(base_url, &path), api_key, timeout)?;
    if status == 404 {
        return Ok(ModelWindow::NotFound);
    }
    if !(200..300).contains(&status) {
        return Err(status_failure("model", status));
    }
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("Invalid model response: {e}"))?;
    Ok(value
        .get("context_length")
        .or_else(|| value.pointer("/top_provider/context_length"))
        .and_then(whole_number)
        .filter(|n| *n > 0)
        .map_or(ModelWindow::Unlisted, ModelWindow::Known))
}

/// Percent-encode each path segment, keeping the slashes.
fn encode_path(id: &str) -> String {
    id.split('/')
        .map(|seg| {
            seg.bytes()
                .map(|b| match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                        (b as char).to_string()
                    }
                    _ => format!("%{b:02X}"),
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// First catalog id from a `sort=usage` list (7-day request volume).
pub fn most_used_model_id(models: &[CatalogModel]) -> Option<String> {
    models.iter().find_map(|m| {
        let id = crate::spawn::catalog_model_id(&m.id);
        if id.is_empty() || crate::spawn::is_auto_model(&id) {
            None
        } else {
            Some(id)
        }
    })
}

/// A JSON count as i64, held at the top of the range rather than wrapped to -1.
pub(crate) fn whole_number(v: &serde_json::Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_u64().map(|n| i64::try_from(n).unwrap_or(i64::MAX)))
}

pub(crate) fn parse_models_body(body: &str) -> Result<Vec<CatalogModel>, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("Invalid models response: {e}"))?;
    let list = value
        .as_array()
        .cloned()
        .or_else(|| value.get("data").and_then(|v| v.as_array()).cloned())
        .or_else(|| value.get("models").and_then(|v| v.as_array()).cloned())
        .unwrap_or_default();
    Ok(list
        .into_iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.to_string();
            Some(CatalogModel {
                id,
                name: item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                owned_by: item
                    .get("owned_by")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                context_length: item
                    .get("context_length")
                    .and_then(|v| whole_number(v).or_else(|| v.as_f64().map(|n| n as i64))),
                max_completion_tokens: item
                    .pointer("/top_provider/max_completion_tokens")
                    .and_then(whole_number),
                capabilities: item
                    .get("capabilities")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|c| c.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                pricing: parse_pricing(&item),
                created: item.get("created").and_then(|v| v.as_i64()),
                routable: item.get(ROUTABLE_FIELD).and_then(|v| v.as_bool()),
            })
        })
        .collect())
}

fn parse_pricing(item: &serde_json::Value) -> Option<ModelPricing> {
    let p = item.get("pricing")?;
    let num = |v: &serde_json::Value, k: &str| v.get(k).and_then(|n| n.as_f64());
    let input = num(p, "input_per_1m")?;
    let output = num(p, "output_per_1m")?;
    let list = p.get("list_pricing");
    let cached_input = item
        .get("per_upstream")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|u| u.get("pricing"))
        .filter(|u| {
            num(u, "input_per_1m") == Some(input) && num(u, "output_per_1m") == Some(output)
        })
        .filter_map(|u| num(u, "input_cache_read_per_1m"))
        .reduce(f64::min);
    Some(ModelPricing {
        input,
        output,
        cached_input,
        list_input: list.and_then(|l| num(l, "input_per_1m")),
        list_output: list.and_then(|l| num(l, "output_per_1m")),
        billing: p
            .get("billing")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    })
}

/// Artificial Analysis intelligence index by catalog id. Public and optional:
/// the picker shows a dash for every model this misses.
pub fn fetch_intelligence(base_url: &str) -> Result<BTreeMap<String, f64>, String> {
    let url = join_api(base_url, "/v1/analytics/model-benchmarks");
    let (status, body) = http_get_timeout(&url, None, std::time::Duration::from_secs(2))?;
    if !(200..300).contains(&status) {
        return Err(format!("Could not fetch model benchmarks (HTTP {status})."));
    }
    parse_intelligence_body(&body)
}

pub(crate) fn parse_intelligence_body(body: &str) -> Result<BTreeMap<String, f64>, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("Invalid benchmarks response: {e}"))?;
    Ok(crate::sort::map(
        value
            .get("models")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let id = m.get("model_id")?.as_str()?.to_string();
                let score = m.get("intelligence_index")?.as_f64()?;
                Some((id, score))
            }),
    ))
}

impl CatalogModel {
    /// False only when the gateway says the caller cannot route this model.
    pub fn is_routable(&self) -> bool {
        self.routable != Some(false)
    }

    /// `chat`, `embedding` or `decisions`; launchers only accept `chat`.
    pub fn kind(&self) -> &'static str {
        let has = |c: &str| self.capabilities.iter().any(|x| x == c);
        if has("embedding") {
            "embedding"
        } else if has("systemone") || self.id == "anyrouter/decision" {
            "decisions"
        } else {
            "chat"
        }
    }
}

/// `id\towner\tcontext_length\tpinned\ttype` per model, for pipes.
pub fn format_models_tsv(models: &[CatalogModel], pinned_ids: &[String]) -> String {
    models
        .iter()
        .map(|m| {
            format!(
                "{}\t{}\t{}\t{}\t{}\n",
                m.id,
                m.owned_by.as_deref().unwrap_or(""),
                m.context_length.map(|n| n.to_string()).unwrap_or_default(),
                pinned_ids.iter().any(|id| id == &m.id),
                m.kind()
            )
        })
        .collect()
}

pub fn format_models_list(
    models: &[CatalogModel],
    pinned_ids: &[String],
    pinned_preset: Option<&str>,
    json: bool,
) -> (String, String) {
    let auto_id = pinned_ids.first().cloned();
    if json {
        let payload = serde_json::json!({
            "auto": auto_id,
            "preset": pinned_preset,
            "models": models.iter().map(|m| {
                serde_json::json!({
                    "id": m.id,
                    "name": m.name,
                    "owned_by": m.owned_by,
                    "context_length": m.context_length,
                    "pinned": pinned_ids.iter().any(|id| id == &m.id),
                })
            }).collect::<Vec<_>>(),
        });
        return (
            format!(
                "{}\n",
                serde_json::to_string_pretty(&crate::exit::ok_envelope(&payload))
                    .unwrap_or_else(|_| "{}".into())
            ),
            String::new(),
        );
    }
    let mut out_lines = Vec::new();
    if let Some(auto) = &auto_id {
        out_lines.push(format!(
            "PINNED  {auto}  ← auto · {}",
            pinned_preset.unwrap_or("preset")
        ));
        out_lines.push(String::new());
    }
    let id_w = models
        .iter()
        .map(|m| m.id.chars().count())
        .max()
        .unwrap_or(2)
        .max(2);
    out_lines.push(format!(
        "{:<id_w$}  {:<12}  {:<6}  PIN",
        "ID",
        "OWNER",
        "CTX",
        id_w = id_w
    ));
    for model in models {
        let owner = model.owned_by.as_deref().unwrap_or("—");
        let ctx = fmt_context_length(model.context_length);
        let pin = if pinned_ids.iter().any(|id| id == &model.id) {
            "●"
        } else {
            ""
        };
        let id = if pinned_ids.iter().any(|id| id == &model.id) {
            crate::term::model_id(&model.id)
        } else {
            model.id.clone()
        };
        out_lines.push(format!(
            "{:<id_w$}  {:<12}  {:<6}  {pin}",
            id,
            owner,
            ctx,
            id_w = id_w
        ));
    }
    (format!("{}\n", out_lines.join("\n")), String::new())
}

fn fmt_context_length(n: Option<i64>) -> String {
    match n {
        Some(n) if n >= 1_000_000 => format!("{}m", n / 1_000_000),
        Some(n) if n >= 1_000 => format!("{}k", n / 1_000),
        Some(n) => n.to_string(),
        None => "—".into(),
    }
}

/// Marker in errors from a restricted key; `commands::run` maps it to exit 4.
pub const SCOPE_ERROR: &str = "this key lacks scope";

/// Marker in errors from a key the gateway refused outright (HTTP 401). The
/// launcher turns it into "press l to sign in again"; the command line says
/// `login`.
pub const KEY_REJECTED: &str = "this key was rejected";

/// How every request that got no HTTP answer starts (`exit::refine` → 7).
pub const UNREACHABLE: &str = "Could not reach ";

/// How a 5xx from the gateway reads, in every view that shows it.
pub const BUSY: &str = "AnyRouter is busy right now";

/// What went wrong when a read of `what` got HTTP `status`.
fn status_failure(what: &str, status: u16) -> String {
    if (500..600).contains(&status) {
        format!("{BUSY} (HTTP {status}).")
    } else {
        format!("Could not fetch {what} (HTTP {status}).")
    }
}

/// Clear message for a 401/403 on an endpoint the key is not allowed to call.
pub fn scope_error(scope: &str) -> String {
    crate::exit::tag(
        crate::exit::AUTH,
        format!(
            "{SCOPE_ERROR} `{scope}` (restricted key). Run `{} login` for a full-access CLI key.",
            crate::help::invoked_bin()
        ),
    )
}

/// A 401 on `scope`: the key itself is refused, which no scope can fix, so it
/// does not read as a restricted key.
pub fn key_rejected_error() -> String {
    crate::exit::tag(
        crate::exit::AUTH,
        format!(
            "{KEY_REJECTED} (HTTP 401). Run `{} login` to sign in again.",
            crate::help::invoked_bin()
        ),
    )
}

/// What a 401 or 403 on `scope` means: a rejected key, or one that lacks it.
fn auth_failure(status: u16, scope: &str) -> String {
    if status == 401 {
        key_rejected_error()
    } else {
        scope_error(scope)
    }
}

/// `/v1/keys/{hash}` PATCH and DELETE take a management key (`ak_…`) with
/// `write:llm-keys`, never the `sk-ar-` login key. The server answers a 401
/// with a bare "unauthorized", so name both fixes here: get the right key,
/// and use the dashboard if the user just wants to edit a key.
pub fn key_management_auth_error(what: &str) -> String {
    crate::exit::tag(
        crate::exit::AUTH,
        format!(
            "HTTP 401: {what} needs a management key (ak_…, scope write:llm-keys), not your login key.\n{} create one at {}, then:\n      export ANYROUTER_MANAGEMENT_KEY=ak_…\n{} manage keys at https://anyrouter.dev/dashboard/keys",
            crate::term::dim("hint:"),
            crate::onboard::MANAGEMENT_KEYS_URL,
            crate::term::dim("or:")
        ),
    )
}

pub fn fetch_credits(base_url: &str, api_key: &str) -> Result<serde_json::Value, String> {
    let url = join_api(base_url, "/v1/credits");
    credits_from_response(http_get_retrying(&url, Some(api_key))?)
}

/// `fetch_credits` with an overall deadline, for the launcher's lookup.
pub fn fetch_credits_within(
    base_url: &str,
    api_key: &str,
    timeout: std::time::Duration,
) -> Result<serde_json::Value, String> {
    let url = join_api(base_url, "/v1/credits");
    credits_from_response(http_get_retrying_within(&url, Some(api_key), timeout)?)
}

fn credits_from_response((status, body): (u16, String)) -> Result<serde_json::Value, String> {
    if status == 401 || status == 403 {
        return Err(auth_failure(status, "credits"));
    }
    if !(200..300).contains(&status) {
        return Err(crate::exit::tag(
            crate::exit::for_status(status),
            status_failure("credits", status),
        ));
    }
    serde_json::from_str(&body).map_err(|e| format!("Invalid credits response: {e}"))
}

/// Identity from GET `/v1/me` (accepts `sk-ar-` inference keys).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeInfo {
    pub email: Option<String>,
    pub name: Option<String>,
    pub username: Option<String>,
    pub balance: Option<f64>,
    /// Plan name (`free`, `payg`, `enterprise`), once the server sends it.
    pub plan: Option<String>,
}

impl MeInfo {
    /// `username · email` style label, falling back through name/email/username.
    pub fn display_label(&self) -> String {
        let handle = self
            .username
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.name.as_deref().filter(|s| !s.is_empty()))
            .or(self.email.as_deref().filter(|s| !s.is_empty()));
        match (handle, self.email.as_deref()) {
            (Some(h), Some(e)) if !e.eq_ignore_ascii_case(h) => format!("{h} · {e}"),
            (Some(h), _) => h.to_string(),
            (None, _) => "—".into(),
        }
    }
}

pub fn parse_me(body: &str) -> Result<MeInfo, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("Invalid /me response: {e}"))?;
    Ok(MeInfo {
        email: value
            .get("email")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        name: value
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        username: value
            .get("username")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        balance: value.get("balance").and_then(|v| v.as_f64()),
        plan: value
            .get("plan")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

pub fn fetch_me(base_url: &str, api_key: &str) -> Result<MeInfo, String> {
    let url = join_api(base_url, "/v1/me");
    me_from_response(http_get_retrying(&url, Some(api_key))?)
}

/// `fetch_me` with an overall deadline, for views that must not hang offline.
pub fn fetch_me_within(
    base_url: &str,
    api_key: &str,
    timeout: std::time::Duration,
) -> Result<MeInfo, String> {
    let url = join_api(base_url, "/v1/me");
    me_from_response(http_get_retrying_within(&url, Some(api_key), timeout)?)
}

fn me_from_response((status, body): (u16, String)) -> Result<MeInfo, String> {
    if status == 401 || status == 403 {
        return Err(auth_failure(status, "me"));
    }
    if !(200..300).contains(&status) {
        return Err(status_failure("account info", status));
    }
    parse_me(&body)
}

/// The calling key as GET `/v1/key` describes it. Only the fields the CLI shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeyInfo {
    pub name: Option<String>,
    pub is_free_tier: Option<bool>,
    pub last_used_at: Option<String>,
    /// `None` means the key may call every endpoint.
    pub allowed_endpoints: Option<Vec<String>>,
    /// `None` means the key may call every model.
    pub allowed_models: Option<Vec<String>>,
}

pub fn parse_key_info(body: &str) -> Result<KeyInfo, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("Invalid /key response: {e}"))?;
    let data = value.get("data").unwrap_or(&value);
    let text = |k: &str| {
        data.get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let list = |k: &str| {
        data.get(k).and_then(|v| v.as_array()).map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
    };
    Ok(KeyInfo {
        name: text("name"),
        is_free_tier: data.get("is_free_tier").and_then(|v| v.as_bool()),
        last_used_at: text("last_used_at"),
        allowed_endpoints: list("allowed_endpoints").filter(|a| !a.is_empty()),
        allowed_models: list("allowed_models").filter(|a| !a.is_empty()),
    })
}

/// GET `/v1/key` (the bearer key's own row) with an overall deadline.
pub fn fetch_key_within(
    base_url: &str,
    api_key: &str,
    timeout: std::time::Duration,
) -> Result<KeyInfo, String> {
    let url = join_api(base_url, "/v1/key");
    let (status, body) = http_get_retrying_within(&url, Some(api_key), timeout)?;
    if status == 401 || status == 403 {
        return Err(auth_failure(status, "key"));
    }
    if !(200..300).contains(&status) {
        return Err(status_failure("key info", status));
    }
    parse_key_info(&body)
}

pub fn format_usd(n: f64) -> String {
    if !n.is_finite() {
        return "$?".into();
    }
    let abs = n.abs();
    let digits = if abs > 0.0 && abs < 0.01 { 4 } else { 2 };
    format!("${n:.digits$}")
}

pub fn format_usage_report(credits: &serde_json::Value, json: bool) -> String {
    if json {
        return format!(
            "{}\n",
            serde_json::to_string_pretty(&crate::exit::ok_envelope(credits))
                .unwrap_or_else(|_| "{}".into())
        );
    }
    let mut lines = Vec::new();
    if let Some(balance) = credits.get("balance").and_then(|v| v.as_f64()) {
        lines.push(format!(
            "{}  {}",
            crate::term::dim("Credits remaining"),
            crate::term::ok(&format_usd(balance))
        ));
    } else {
        lines.push(format!(
            "{}  {}",
            crate::term::dim("Credits remaining"),
            crate::term::warn("(unknown)")
        ));
    }
    if let Some(used) = credits
        .get("total_usage")
        .or_else(|| credits.get("lifetime_usage"))
        .or_else(|| credits.get("used"))
        .and_then(|v| v.as_f64())
    {
        lines.push(format!(
            "{}  {}",
            crate::term::dim("Lifetime used     "),
            format_usd(used)
        ));
    }
    format!("{}\n", lines.join("\n"))
}

#[derive(Debug, Clone)]
pub struct RemoteKey {
    pub name: String,
    pub hash: String,
    pub masked: String,
    pub created_at: Option<String>,
    pub last_used_at: Option<String>,
    pub active: bool,
    pub id: String,
    /// How the key was made: `cli:<tool>` for device login, null for the dashboard.
    pub origin: Option<String>,
    pub requests_30d: u64,
}

pub fn parse_key_list(body: &str) -> Result<Vec<RemoteKey>, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("Invalid keys response: {e}"))?;
    let list = value
        .as_array()
        .cloned()
        .or_else(|| value.get("data").and_then(|v| v.as_array()).cloned())
        .unwrap_or_default();
    Ok(list
        .into_iter()
        .filter_map(|item| {
            let hash = item.get("hash")?.as_str()?.to_string();
            let label = item
                .get("label")
                .and_then(|v| v.as_str())
                .or_else(|| item.get("key_prefix").and_then(|v| v.as_str()))
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if hash.len() >= 8 {
                        format!("…{}", &hash[hash.len().saturating_sub(6)..])
                    } else {
                        "—".into()
                    }
                });
            Some(RemoteKey {
                name: item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(unnamed)")
                    .to_string(),
                hash,
                masked: label,
                created_at: item
                    .get("created_at")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                last_used_at: item
                    .get("last_used_at")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                active: item.get("disabled").and_then(|v| v.as_bool()) != Some(true),
                id: item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                origin: item
                    .get("origin")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                requests_30d: item
                    .get("real_usage_monthly_requests")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            })
        })
        .collect())
}

pub fn fetch_keys(base_url: &str, credential: &str) -> Result<Vec<RemoteKey>, String> {
    let url = join_api(base_url, "/v1/keys");
    let (status, body) = http_get(&url, Some(credential))?;
    if status == 401 || status == 403 {
        return Err(scope_error("keys"));
    }
    if !(200..300).contains(&status) {
        return Err(format!("Could not list keys (HTTP {status})."));
    }
    parse_key_list(&body)
}

pub fn delete_key(base_url: &str, credential: &str, hash: &str) -> Result<(), String> {
    let url = join_api(base_url, &format!("/v1/keys/{hash}"));
    let (status, _body) = http_delete(&url, Some(credential))?;
    if status == 401 || status == 403 {
        return Err(key_management_auth_error("Key revocation"));
    }
    if !(200..300).contains(&status) {
        return Err(crate::exit::tag(
            crate::exit::for_status(status),
            format!("Could not revoke key (HTTP {status})."),
        ));
    }
    Ok(())
}

/// Is this listed key the one currently in use? The list endpoint returns a
/// mask, never the secret — and masks come in two shapes:
///
///   * label-style `sk-ar-v1-abcd…` — everything before the separator is a
///     literal head of the key; compare with starts_with (≥12 chars so a
///     generic prefix like `sk-ar-v1-` can't match every row).
///   * the server's getKeyPrefix() shape `sk-ar-v1-...x9K2` — head + ASCII
///     dots + the key's LAST 4 characters. The head alone is only 9 chars
///     (below the threshold), but the tail is real key material: match with
///     starts_with(head) && ends_with(tail).
///
/// Treating the whole `head...tail` mask as one prefix never matches anything
/// (the middle chars differ from the real key), which made login decide its
/// own stored key "wasn't the newest" and re-reveal/rotate on every run.
pub fn is_active_key_row(masked: &str, api_key: Option<&str>) -> bool {
    let key = api_key.unwrap_or("");
    if key.is_empty() || masked.is_empty() {
        return false;
    }
    if let Some((head, tail)) = masked.split_once("...") {
        // A clean head+tail mask (no further separators inside the tail).
        if !tail.is_empty() && !tail.contains(['…', '.', '*']) {
            return head.len() + tail.len() >= 12 && key.starts_with(head) && key.ends_with(tail);
        }
    }
    // Label-style: everything before the first separator is the head.
    let head = masked.split(['…', '.', '*']).next().unwrap_or("");
    head.len() >= 12 && key.starts_with(head)
}

/// Newest `created_at` first. Missing timestamps sort last.
pub fn keys_newest_first(mut keys: Vec<RemoteKey>) -> Vec<RemoteKey> {
    crate::sort::sort_by(&mut keys, |a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.hash.cmp(&a.hash))
    });
    keys
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_gzip_models_list_parses_after_the_leftover_layer_is_inflated() {
        // One layer is what ureq leaves after it strips Content-Encoding.
        // Two layers is the body when that strip did not happen.
        let once = [
            31, 139, 8, 0, 0, 0, 0, 0, 2, 3, 139, 174, 86, 202, 76, 81, 178, 82, 74, 204, 171, 44,
            202, 47, 45, 73, 45, 210, 79, 43, 74, 77, 85, 170, 141, 5, 0, 173, 217, 220, 79, 25, 0,
            0, 0,
        ];
        let twice = [
            31, 139, 8, 0, 0, 0, 0, 0, 2, 3, 147, 239, 230, 96, 0, 1, 38, 230, 238, 117, 97, 167,
            124, 2, 55, 5, 121, 157, 89, 173, 115, 74, 95, 215, 83, 247, 146, 191, 182, 151, 111,
            232, 170, 94, 86, 134, 181, 55, 239, 248, 75, 2, 21, 1, 0, 108, 71, 85, 117, 45, 0, 0,
            0,
        ];
        for raw in [once.as_slice(), twice.as_slice()] {
            let text =
                String::from_utf8(super::inflate_gzip_layers(raw, 10 * 1024 * 1024)).expect("json");
            let models = super::parse_models_body(&text).expect(&text);
            assert_eq!(models[0].id, "anyrouter/free");
        }
    }

    #[cfg(feature = "native")]
    #[test]
    fn model_path_encodes_each_segment_and_keeps_the_slash() {
        assert_eq!(
            super::encode_path("subquadratic/subq-savant-1.4"),
            "subquadratic/subq-savant-1.4"
        );
        assert_eq!(super::encode_path("a b/c:d"), "a%20b/c%3Ad");
    }

    #[cfg(feature = "native")]
    #[test]
    fn a_name_lookup_that_hangs_gives_up_at_the_limit_with_a_reason() {
        // WHY: the 8 s account deadline started after the name was resolved,
        // so a dead DNS server held "loading…" for as long as it took.
        use std::time::{Duration, Instant};
        let started = Instant::now();
        let err = super::resolve_within("gateway.example:443", Duration::from_millis(200), |_| {
            std::thread::sleep(Duration::from_secs(3));
            Ok(Vec::new())
        })
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        assert!(err
            .to_string()
            .contains("timed out resolving gateway.example:443"));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        let quick = super::resolve_within("x:1", Duration::from_secs(5), |_| Ok(Vec::new()));
        assert!(
            quick.unwrap().is_empty(),
            "a lookup that answers is not cut short"
        );
    }

    #[test]
    fn a_missing_credits_route_says_credits_not_usage() {
        let err = credits_from_response((404, String::new())).unwrap_err();
        assert!(err.contains("Could not fetch credits (HTTP 404)."), "{err}");
    }

    #[test]
    fn the_gateway_field_is_can_route() {
        assert_eq!(ROUTABLE_FIELD, "can_route");
        let rows = parse_models_body(
            r#"{"data":[{"id":"a","can_route":false,"can_route_reason":"needs_key"},{"id":"b","can_route":true}]}"#,
        )
        .unwrap();
        assert_eq!(
            rows.iter().map(|m| m.is_routable()).collect::<Vec<_>>(),
            vec![false, true]
        );
    }

    #[test]
    fn can_route_false_marks_a_model_not_routable_and_absent_means_routable() {
        let body = format!(
            r#"{{"data":[{{"id":"a","{f}":false}},{{"id":"b","{f}":true}},{{"id":"c"}}]}}"#,
            f = ROUTABLE_FIELD
        );
        let rows = parse_models_body(&body).unwrap();
        assert_eq!(
            rows.iter().map(|m| m.is_routable()).collect::<Vec<_>>(),
            vec![false, true, true]
        );
    }

    #[test]
    fn error_message_prefers_the_server_message() {
        assert_eq!(
            error_message(402, r#"{"error":{"message":"no credits"}}"#),
            "HTTP 402: no credits"
        );
    }

    #[test]
    fn models_tsv_has_type_column_chat_embedding_decisions() {
        let body = r#"{"data":[
            {"id":"a/chat","capabilities":["chat"]},
            {"id":"n/embed","capabilities":["embedding"]},
            {"id":"anyrouter/decision","capabilities":["systemone"]},
            {"id":"b/nocaps"}]}"#;
        let models = super::parse_models_body(body).unwrap();
        let tsv = super::format_models_tsv(&models, &[]);
        let types: Vec<&str> = tsv.lines().map(|l| l.split('\t').nth(4).unwrap()).collect();
        assert_eq!(types, ["chat", "embedding", "decisions", "chat"]);
    }

    #[test]
    fn decision_error_shows_the_server_message() {
        let body = r#"{"error":{"code":"invalid_questions","message":"Question \"urgent\" requires instructions as a string, object, or array."}}"#;
        assert_eq!(
            super::decision_error(400, body),
            "Decision request failed (HTTP 400): Question \"urgent\" requires instructions as a string, object, or array."
        );
        assert_eq!(
            super::decision_error(502, "<html>bad gateway</html>"),
            "Decision request failed (HTTP 502)."
        );
    }

    use super::*;
    use crate::config::DEFAULT_BASE_URL;

    #[cfg(feature = "native")]
    #[test]
    fn a_server_that_never_answers_reads_timed_out_once() {
        // WHY: ureq nests its I/O error in its own kind, and the status row
        // printed "Network Error: Network Error: Error encountered in the
        // status line: timed out reading response".
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/v1/key", listener.local_addr().unwrap());
        let hold = std::thread::spawn(move || listener.accept().map(|(s, _)| s));
        let err = http_get_timeout(&url, None, std::time::Duration::from_millis(300)).unwrap_err();
        assert_eq!(err, format!("Could not reach AnyRouter: {url}: timed out"));
        drop(hold.join());
    }

    #[cfg(feature = "native")]
    #[test]
    fn a_refused_connection_says_so_without_repeating_itself() {
        let err = http_get("http://127.0.0.1:9/api/v1/key", None).unwrap_err();
        assert!(err.starts_with("Could not reach AnyRouter: "), "{err}");
        assert!(!err.contains("Network Error: Network Error"), "{err}");
        assert!(err.ends_with("could not connect"), "{err}");
    }

    #[test]
    fn me_reads_the_plan_when_the_server_sends_it() {
        let me = parse_me(r#"{"email":"a@b.c","balance":1,"plan":"payg"}"#).unwrap();
        assert_eq!(me.plan.as_deref(), Some("payg"));
        let me = parse_me(r#"{"email":"a@b.c","plan":""}"#).unwrap();
        assert_eq!(me.plan, None);
    }

    #[test]
    fn catalog_pricing_takes_cached_input_only_from_a_matching_upstream() {
        // WHY: a cache price from a pricier upstream is a price no route
        // at the headline rate charges; the picker must show a dash instead.
        let body = r#"{"data":[
          {"id":"a/x","created":1790000000,"pricing":{"input_per_1m":4,"output_per_1m":20,
            "billing":"byok","list_pricing":{"input_per_1m":5,"output_per_1m":20}},
           "per_upstream":[
            {"pricing":{"input_per_1m":5,"output_per_1m":25,"input_cache_read_per_1m":0.5}},
            {"pricing":{"input_per_1m":4,"output_per_1m":20,"input_cache_read_per_1m":0.4}}]},
          {"id":"b/y","pricing":{"input_per_1m":1,"output_per_1m":2},
           "per_upstream":[{"pricing":{"input_per_1m":3,"output_per_1m":4,"input_cache_read_per_1m":0.3}}]},
          {"id":"c/z"}
        ]}"#;
        let models = parse_models_body(body).unwrap();
        let p = models[0].pricing.clone().unwrap();
        assert_eq!((p.input, p.output, p.cached_input), (4.0, 20.0, Some(0.4)));
        assert_eq!(
            (p.list_input, p.billing.as_deref()),
            (Some(5.0), Some("byok"))
        );
        assert_eq!(models[0].created, Some(1_790_000_000));
        assert_eq!(models[1].pricing.as_ref().unwrap().cached_input, None);
        assert_eq!(models[2].pricing, None);
    }

    #[test]
    fn intelligence_skips_entries_without_a_score() {
        let body = r#"{"models":[
          {"model_id":"a/x","intelligence_index":59.9},
          {"model_id":"b/y","output_tokens_per_second":0}]}"#;
        let scores = parse_intelligence_body(body).unwrap();
        assert_eq!(scores.len(), 1);
        assert_eq!(scores.get("a/x"), Some(&59.9));
    }

    #[cfg(feature = "native")]
    #[test]
    fn a_proxy_anyr_cannot_use_is_remembered_with_no_credentials() {
        let pick = |vars: &[(&str, &str)]| {
            pick_proxy("https://anyrouter.dev/api", &|k| {
                vars.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            })
        };
        // ureq has no TLS to a proxy, so `https://` is as unusable as socks.
        let p = pick(&[("HTTPS_PROXY", "https://me:pw@p.example:8443/x")]);
        assert_eq!(p.used, None);
        assert_eq!(
            p.ignored,
            Some(("HTTPS_PROXY".into(), "https://p.example:8443".into()))
        );
        // An upper-case scheme is still http, and is spelled the way ureq reads it.
        let p = pick(&[("https_proxy", "HTTP://p.example:3128")]);
        assert_eq!(
            p.used,
            Some(("https_proxy".into(), "http://p.example:3128".into()))
        );
        // A usable proxy further down the list wins; the skipped one is kept
        // but the request does not go direct.
        let p = pick(&[("https_proxy", "socks5://s:1"), ("all_proxy", "http://h:2")]);
        assert_eq!(p.used.map(|u| u.1), Some("http://h:2".into()));
        assert_eq!(p.ignored.map(|i| i.0), Some("https_proxy".into()));
        // Nothing set: nothing to say.
        assert_eq!(pick(&[]), ProxyPick::default());
    }

    #[cfg(feature = "native")]
    #[test]
    fn a_timeout_and_a_refused_connect_both_name_the_ignored_proxy() {
        // WHY: a gateway only the proxy could reach timed out with no word of
        // the https/socks5 proxy anyr had skipped.
        let vars = |k: &str| (k == "HTTP_PROXY").then(|| "socks5://127.0.0.1:1080".to_string());
        let named = "HTTP_PROXY=socks5://127.0.0.1:1080 is not supported; anyr went direct";
        // The name resolves to this machine, so nothing leaves it.
        let call = |addr: std::net::SocketAddr| {
            ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_millis(300))
                .resolver(move |_: &str| Ok(vec![addr]))
                .build()
                .get(&format!("http://gateway.example:{}/api/v1/me", addr.port()))
                .call()
                .unwrap_err()
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let silent = call(listener.local_addr().unwrap());
        let closed = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let a = l.local_addr().unwrap();
            drop(l);
            call(a)
        };
        let timed_out = unreachable_with("AnyRouter", &silent, &vars);
        assert!(timed_out.contains("timed out"), "{timed_out}");
        // A server that never reads a large body.
        let full = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let unread = ureq::AgentBuilder::new()
            .timeout_write(std::time::Duration::from_millis(200))
            .build()
            .post(&format!("http://{}", full.local_addr().unwrap()))
            .send_string(&"p".repeat(16 << 20))
            .unwrap_err();
        let unread = unreachable_with("AnyRouter", &unread, &|_| None);
        assert!(unread.ends_with(": timed out"), "{unread}");
        assert_eq!(ignored_proxy_in(&timed_out), Some(named), "{timed_out}");
        let refused = unreachable_with("AnyRouter", &closed, &vars);
        assert!(refused.contains("could not connect"), "{refused}");
        assert_eq!(ignored_proxy_in(&refused), Some(named), "{refused}");
        // A deadline that passed before the request started says the same.
        let remote = "http://gateway.example/api/v1/me";
        assert_eq!(
            expired_with(remote, &vars),
            format!("Could not reach AnyRouter: {remote}: timed out ({named})")
        );
        assert_eq!(
            expired_with(remote, &|_| None),
            format!("Could not reach AnyRouter: {remote}: timed out")
        );
        drop(listener);
    }

    #[cfg(feature = "native")]
    #[test]
    fn the_ignored_proxy_note_is_found_again_in_the_error_text() {
        let why = format!(
            "Could not reach AnyRouter: https://x/api/v1/me: timed out (HTTPS_PROXY=socks5://s:1 {PROXY_IGNORED})"
        );
        assert_eq!(
            ignored_proxy_in(&why),
            Some("HTTPS_PROXY=socks5://s:1 is not supported; anyr went direct")
        );
        assert_eq!(
            ignored_proxy_in("Could not reach AnyRouter: timed out"),
            None
        );
    }

    #[cfg(feature = "native")]
    fn proxy_of(url: &str, vars: &[(&str, &str)]) -> Option<String> {
        proxy_for(url, &|k| {
            vars.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    }

    #[cfg(feature = "native")]
    #[test]
    fn a_proxy_is_picked_by_the_scheme_of_the_request_then_all_proxy() {
        let vars = [
            ("HTTPS_PROXY", "http://secure:1"),
            ("http_proxy", "http://plain:2"),
            ("ALL_PROXY", "socks5://all:3"),
        ];
        assert_eq!(
            proxy_of("https://anyrouter.dev/api", &vars).as_deref(),
            Some("http://secure:1")
        );
        assert_eq!(
            proxy_of("http://anyrouter.dev/api", &vars).as_deref(),
            Some("http://plain:2")
        );
        // WHY: ureq's own reading takes all_proxy first, so a Clash user
        // with both set had every request go to the socks port.
        assert_eq!(
            proxy_of(
                "https://anyrouter.dev/api",
                &[("https_proxy", "http://h:1"), ("all_proxy", "socks5://s:2")]
            )
            .as_deref(),
            Some("http://h:1")
        );
        assert_eq!(
            proxy_of(
                "https://anyrouter.dev/api",
                &[("ALL_PROXY", "http://all:3")]
            )
            .as_deref(),
            Some("http://all:3")
        );
        // A socks proxy is not supported: it is skipped, so the next one or a
        // direct connection is used instead of failing every request.
        assert_eq!(
            proxy_of(
                "https://anyrouter.dev/api",
                &[("ALL_PROXY", "socks5://all:3")]
            ),
            None
        );
        assert_eq!(
            proxy_of(
                "https://a.dev",
                &[
                    ("https_proxy", "socks5h://s:1"),
                    ("all_proxy", "http://h:2")
                ]
            )
            .as_deref(),
            Some("http://h:2")
        );
        assert_eq!(proxy_of("https://anyrouter.dev/api", &[]), None);
        // Lowercase wins over uppercase, and an empty value is unset.
        assert_eq!(
            proxy_of(
                "https://a.dev",
                &[
                    ("HTTPS_PROXY", "http://up:1"),
                    ("https_proxy", "http://low:2")
                ]
            )
            .as_deref(),
            Some("http://low:2")
        );
        assert_eq!(
            proxy_of(
                "https://a.dev",
                &[("https_proxy", "  "), ("HTTPS_PROXY", "http://up:1")]
            )
            .as_deref(),
            Some("http://up:1")
        );
    }

    #[cfg(feature = "native")]
    #[test]
    fn no_proxy_and_loopback_go_direct() {
        fn on(no: &str) -> [(&str, &str); 2] {
            [("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", no)]
        }
        for (no, host, direct) in [
            ("anyrouter.dev", "https://anyrouter.dev/api", true),
            (".anyrouter.dev", "https://api.anyrouter.dev/x", true),
            ("*.anyrouter.dev", "https://api.anyrouter.dev/x", true),
            ("anyrouter.dev", "https://api.anyrouter.dev/x", true),
            ("router.dev", "https://anyrouter.dev/x", false),
            ("internal, anyrouter.dev ,x", "https://anyrouter.dev", true),
            ("anyrouter.dev:8443", "https://anyrouter.dev/x", false),
            ("anyrouter.dev:8443", "https://anyrouter.dev:8443/x", true),
            ("*", "https://anyrouter.dev", true),
            ("", "https://anyrouter.dev", false),
            ("10.0.0.0/8", "https://anyrouter.dev", false),
        ] {
            assert_eq!(
                proxy_of(host, &on(no)).is_none(),
                direct,
                "NO_PROXY={no:?} for {host}"
            );
        }
        for host in [
            "http://127.0.0.1:8080/api",
            "http://localhost:1976/v1",
            "http://[::1]:9/x",
            "https://127.1.2.3/x",
        ] {
            assert_eq!(proxy_of(host, &on("")), None, "{host}");
        }
        assert_eq!(
            proxy_of(
                "https://a.dev",
                &[("https_proxy", "http://p:1"), ("no_proxy", "a.dev")]
            ),
            None
        );
    }

    #[cfg(feature = "native")]
    #[test]
    fn a_target_is_split_into_scheme_host_and_port() {
        assert_eq!(
            split_target("https://User:pw@Host.Example:8443/a?b#c"),
            Some((true, "host.example".into(), 8443))
        );
        assert_eq!(split_target("http://h/x"), Some((false, "h".into(), 80)));
        assert_eq!(split_target("https://h"), Some((true, "h".into(), 443)));
        assert_eq!(
            split_target("http://[::1]:7/x"),
            Some((false, "::1".into(), 7))
        );
        assert_eq!(split_target("not a url"), None);
    }

    #[test]
    fn join_api_appends_v1_like_js_create_client() {
        assert_eq!(
            join_api(DEFAULT_BASE_URL, "/v1/credits"),
            "https://anyrouter.dev/api/v1/credits"
        );
        assert_eq!(
            join_api(DEFAULT_BASE_URL, "/v1/models"),
            "https://anyrouter.dev/api/v1/models"
        );
        assert_eq!(
            join_api("http://127.0.0.1:9/api", "/v1/credits"),
            "http://127.0.0.1:9/api/v1/credits"
        );
    }

    #[test]
    fn parse_key_list_accepts_data_wrapper() {
        let keys = parse_key_list(
            r#"{"data":[{"id":"key_1","hash":"abc123def456","name":"laptop","key_prefix":"sk-ar-v1-abcd","origin":"cli:cli","real_usage_monthly_requests":12}]}"#,
        )
        .unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].name, "laptop");
        assert_eq!(keys[0].masked, "sk-ar-v1-abcd");
        assert_eq!(keys[0].id, "key_1");
        assert_eq!(keys[0].origin.as_deref(), Some("cli:cli"));
        assert_eq!(keys[0].requests_30d, 12);
    }

    #[test]
    fn parse_me_reads_identity_and_balance() {
        let me = parse_me(
            r#"{"id":"user_1","email":"a@b.co","name":"duyet","image_url":"https://x/y.png","username":"duyet","balance":129.22}"#,
        )
        .unwrap();
        assert_eq!(me.email.as_deref(), Some("a@b.co"));
        assert_eq!(me.username.as_deref(), Some("duyet"));
        assert_eq!(me.balance, Some(129.22));
        assert_eq!(me.display_label(), "duyet · a@b.co");
    }

    #[test]
    fn format_models_list_is_a_table() {
        let models = vec![
            CatalogModel {
                id: "anthropic/claude-sonnet-4.6".into(),
                name: Some("Claude Sonnet 4.6".into()),
                owned_by: Some("anthropic".into()),
                context_length: Some(200_000),
                max_completion_tokens: None,
                ..Default::default()
            },
            CatalogModel {
                id: "openai/gpt-5.4-mini".into(),
                name: None,
                owned_by: Some("openai".into()),
                context_length: Some(128_000),
                max_completion_tokens: None,
                ..Default::default()
            },
        ];
        let pinned = vec!["anthropic/claude-sonnet-4.6".into()];
        let (out, _) = format_models_list(&models, &pinned, Some("@preset/coding-stack"), false);
        assert!(out.contains("PINNED  anthropic/claude-sonnet-4.6"), "{out}");
        assert!(out.contains("ID"), "{out}");
        assert!(out.contains("OWNER"), "{out}");
        assert!(out.contains("200k"), "{out}");
        assert!(out.contains("128k"), "{out}");
        assert!(out.contains('●'), "{out}");
        assert!(!out.contains("auto ->"), "{out}");
    }

    #[test]
    fn parse_models_reads_context_and_most_used_is_first() {
        let models = parse_models_body(
            r#"{"data":[
                {"id":"stealth/ox-alpha","context_length":1000000},
                {"id":"openai/gpt-5.4-mini","context_length":128000}
            ]}"#,
        )
        .unwrap();
        assert_eq!(models[0].id, "stealth/ox-alpha");
        assert_eq!(models[0].context_length, Some(1_000_000));
        assert_eq!(
            most_used_model_id(&models).as_deref(),
            Some("stealth/ox-alpha")
        );
    }

    #[test]
    fn keys_newest_first_orders_by_created_at() {
        let keys = vec![
            RemoteKey {
                name: "old".into(),
                hash: "h1".into(),
                masked: "sk-ar-v1-aaaa".into(),
                created_at: Some("2026-01-01T00:00:00Z".into()),
                last_used_at: None,
                active: true,
                id: String::new(),
                origin: None,
                requests_30d: 0,
            },
            RemoteKey {
                name: "new".into(),
                hash: "h2".into(),
                masked: "sk-ar-v1-bbbb".into(),
                created_at: Some("2026-08-24T12:00:00Z".into()),
                last_used_at: None,
                active: true,
                id: String::new(),
                origin: None,
                requests_30d: 0,
            },
            RemoteKey {
                name: "undated".into(),
                hash: "h0".into(),
                masked: "sk-ar-v1-cccc".into(),
                created_at: None,
                last_used_at: None,
                active: true,
                id: String::new(),
                origin: None,
                requests_30d: 0,
            },
        ];
        let sorted = keys_newest_first(keys);
        assert_eq!(
            sorted.iter().map(|k| k.name.as_str()).collect::<Vec<_>>(),
            vec!["new", "old", "undated"]
        );
    }

    #[test]
    fn key_info_reads_the_data_envelope_and_treats_empty_lists_as_unrestricted() {
        let k = parse_key_info(
            r#"{"data":{"name":"cli","is_free_tier":true,"last_used_at":"2026-10-27T15:31:41Z","allowed_endpoints":[],"allowed_models":["a/b"],"hash":"x"}}"#,
        )
        .unwrap();
        assert_eq!(k.name.as_deref(), Some("cli"));
        assert_eq!(k.is_free_tier, Some(true));
        assert_eq!(k.allowed_endpoints, None);
        assert_eq!(k.allowed_models, Some(vec!["a/b".to_string()]));
        assert!(parse_key_info("nope").is_err());
    }

    #[test]
    fn me_display_label_falls_back_gracefully() {
        let mut me = MeInfo::default();
        assert_eq!(me.display_label(), "—");
        me.email = Some("solo@b.co".into());
        assert_eq!(me.display_label(), "solo@b.co");
        me.name = Some("Solo".into());
        assert_eq!(me.display_label(), "Solo · solo@b.co");
        // Email used as handle should not repeat.
        me.username = Some("solo@b.co".into());
        assert_eq!(me.display_label(), "solo@b.co");
    }

    #[test]
    fn is_active_key_row_matches_prefix_only() {
        assert!(is_active_key_row(
            "sk-ar-v1-abcd…zzzz",
            Some("sk-ar-v1-abcd-secret")
        ));
        assert!(!is_active_key_row(
            "sk-ar-v1-abcd…zzzz",
            Some("sk-ar-v1-zzzz")
        ));
        assert!(!is_active_key_row("short", Some("sk-ar-v1-abcd-secret")));
    }

    #[test]
    fn parse_models_reads_context_and_max_completion_tokens() {
        let body = r#"{"data":[{"id":"minimax/minimax-m3.1-flash","context_length":1000000,"top_provider":{"context_length":1000000,"max_completion_tokens":524288}}]}"#;
        let m = parse_models_body(body).unwrap();
        assert_eq!(m[0].context_length, Some(1_000_000));
        assert_eq!(m[0].max_completion_tokens, Some(524_288));
    }

    #[test]
    fn is_active_key_row_matches_server_getkeyprefix_mask() {
        // Server getKeyPrefix(): first 9 chars + "..." + last 4. The tail is
        // NOT part of the key's head — matching on the whole mask never
        // succeeds and made every login think its stored key was a different
        // one (relogin / re-reveal loop).
        let mask = "sk-ar-v1-...x9K2";
        assert!(is_active_key_row(
            mask,
            Some("sk-ar-v1-Ab3dF7hJ9kLmNpQrStUvWxYz0123456789x9K2")
        ));
        // A different key with the same head must NOT match.
        assert!(!is_active_key_row(
            mask,
            Some("sk-ar-v1-DifferentTail00000000000000000000abcd")
        ));
        // A longer-head ASCII-dot mask matches on head AND literal tail.
        let long = get_key_prefix_style_mask("sk-ar-v1-abcd", "wxyz");
        assert!(is_active_key_row(
            &long,
            Some("sk-ar-v1-abcd-middle-secret-wxyz")
        ));
        assert!(!is_active_key_row(&long, Some("sk-ar-v1-abcd-other-tail")));
    }

    /// Helper mirroring the server's getKeyPrefix() shape for tests.
    fn get_key_prefix_style_mask(head: &str, tail: &str) -> String {
        format!("{head}...{tail}")
    }

    #[test]
    fn a_401_reads_as_a_rejected_key_and_a_403_as_a_missing_scope() {
        // WHY: a revoked key read "this key lacks scope `credits` (restricted
        // key)", which sends the user to ask for a scope they do not need.
        let fail = [
            credits_from_response((401, "{}".into())).unwrap_err(),
            me_from_response((401, "{}".into())).unwrap_err(),
        ];
        for err in fail {
            assert!(err.contains(KEY_REJECTED), "{err}");
            assert!(
                !err.contains("restricted key") && !err.contains(SCOPE_ERROR),
                "{err}"
            );
            assert_eq!(crate::exit::classify(&err).0, crate::exit::AUTH, "{err}");
            assert_eq!(crate::cmd::status::short_reason(&err), "key rejected");
        }
        let scope = credits_from_response((403, "{}".into())).unwrap_err();
        assert!(
            scope.contains(SCOPE_ERROR) && !scope.contains(KEY_REJECTED),
            "{scope}"
        );
        assert_eq!(crate::exit::classify(&scope).0, crate::exit::AUTH);
    }
}
