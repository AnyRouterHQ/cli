//! Proxy variables, as a user behind a proxy sets them. Every case runs the
//! real binary against a fake proxy on loopback; nothing leaves the machine.
#![cfg(feature = "native")]

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use common::KEY;

const PROXY_VARS: [&str; 8] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
];

const CREDITS: &str = r#"{"data":{"balance":12.5,"total_credits":20,"total_usage":7.5}}"#;

/// What a fake proxy saw: the first line (CONNECT, or an absolute-form request
/// for a plain http target), then the request tunnelled through it.
#[derive(Debug)]
struct Tunnel {
    connect: String,
    request: String,
}

/// A proxy that accepts one CONNECT. It answers `status` and, on 200, serves
/// one request through the tunnel with the credits JSON.
fn fake_proxy(status: u16) -> (String, mpsc::Receiver<Tunnel>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut connect = String::new();
        reader.read_line(&mut connect).unwrap();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                break;
            }
        }
        let connect = connect.trim().to_string();
        if !connect.starts_with("CONNECT") {
            // A plain http target: the request itself, in absolute form.
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{CREDITS}",
                CREDITS.len()
            );
            let _ = tx.send(Tunnel {
                request: connect.clone(),
                connect,
            });
            return;
        }
        if status != 200 {
            let _ = write!(stream, "HTTP/1.1 {status} No\r\nContent-Length: 0\r\n\r\n");
            let _ = tx.send(Tunnel {
                connect,
                request: String::new(),
            });
            return;
        }
        let _ = write!(stream, "HTTP/1.1 200 Connection established\r\n\r\n");
        let mut request = String::new();
        reader.read_line(&mut request).unwrap();
        let mut len = 0usize;
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                break;
            }
            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
        let _ = reader.read_exact(&mut vec![0u8; len]);
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{CREDITS}",
            CREDITS.len()
        );
        let _ = tx.send(Tunnel {
            connect,
            request: request.trim().to_string(),
        });
    });
    (url, rx)
}

/// `anyr credits --json` against `base` with only `env` set for proxies.
fn credits(base: &str, env: &[(&str, &str)]) -> (i32, String, String) {
    let home = common::unique_temp_dir("anyr-proxy");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    for var in PROXY_VARS {
        cmd.env_remove(var);
    }
    let out = cmd
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYROUTER_API_KEY", KEY)
        .env("ANYROUTER_HOME", &home)
        .envs(env.iter().copied())
        .args(["credits", "--json", "--base-url", base])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&home);
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn http_proxy_carries_a_plain_http_gateway() {
    // WHY: anyr ignored every proxy variable, so a network that only lets
    // the proxy out never loaded the account.
    let (proxy, seen) = fake_proxy(200);
    let (code, out, err) = credits("http://gateway.invalid/api", &[("HTTP_PROXY", &proxy)]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("12.5"), "{out}");
    let tunnel = seen
        .recv_timeout(Duration::from_secs(5))
        .expect("the proxy was never asked");
    assert_eq!(
        tunnel.request,
        "GET http://gateway.invalid/api/v1/credits HTTP/1.1"
    );
}

#[test]
fn https_proxy_is_asked_for_an_https_gateway_and_its_refusal_is_reported() {
    let (proxy, seen) = fake_proxy(403);
    let (code, _, err) = credits("https://gateway.invalid/api", &[("https_proxy", &proxy)]);
    assert_ne!(code, 0);
    assert_eq!(
        seen.recv_timeout(Duration::from_secs(5))
            .expect("the proxy was never asked")
            .connect,
        "CONNECT gateway.invalid:443 HTTP/1.1"
    );
    assert!(err.contains("gateway.invalid"), "{err}");
}

#[test]
fn a_socks_all_proxy_does_not_hide_the_https_proxy() {
    // WHY: Clash and V2Ray set both, `https_proxy=http://…` for HTTP clients
    // and `all_proxy=socks5://…`. The scheme-specific one comes first.
    let (proxy, seen) = fake_proxy(403);
    let (_, _, _) = credits(
        "https://gateway.invalid/api",
        &[
            ("all_proxy", "socks5://127.0.0.1:9"),
            ("https_proxy", &proxy),
        ],
    );
    assert_eq!(
        seen.recv_timeout(Duration::from_secs(5))
            .expect("the proxy was never asked")
            .connect,
        "CONNECT gateway.invalid:443 HTTP/1.1"
    );
}

#[test]
fn a_gateway_on_this_machine_never_goes_through_a_proxy() {
    // WHY: a local gateway and every test fake sit on loopback; a proxy
    // cannot reach them. Port 9 refuses at once.
    let base = common::serve(vec![(200, CREDITS.into())]).0;
    let (code, out, err) = credits(
        &base,
        &[
            ("HTTP_PROXY", "http://127.0.0.1:9"),
            ("ALL_PROXY", "http://127.0.0.1:9"),
        ],
    );
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("12.5"), "{out}");
}

/// A SOCKS5 proxy with no auth. Reports the host and port it was asked to
/// reach and the request line sent through, and answers with the credits JSON.
fn fake_socks5() -> (String, mpsc::Receiver<(String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("socks5://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let byte = |s: &mut std::net::TcpStream, n: usize| {
            let mut buf = vec![0u8; n];
            s.read_exact(&mut buf).unwrap();
            buf
        };
        let greeting = byte(&mut stream, 2);
        byte(&mut stream, greeting[1] as usize);
        stream.write_all(&[5, 0]).unwrap();
        let head = byte(&mut stream, 4);
        let host = match head[3] {
            1 => byte(&mut stream, 4)
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join("."),
            3 => {
                let len = byte(&mut stream, 1)[0] as usize;
                String::from_utf8(byte(&mut stream, len)).unwrap()
            }
            other => panic!("address type {other}"),
        };
        let port = u16::from_be_bytes(byte(&mut stream, 2).try_into().unwrap());
        stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request = String::new();
        reader.read_line(&mut request).unwrap();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                break;
            }
        }
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{CREDITS}",
            CREDITS.len()
        );
        let _ = tx.send((format!("{host}:{port}"), request.trim().to_string()));
    });
    (url, rx)
}

#[test]
fn a_socks5_all_proxy_carries_the_request() {
    // WHY: `all_proxy=socks5://…` is what Clash, V2Ray and `ssh -D` users set.
    let (proxy, seen) = fake_socks5();
    let (code, out, err) = credits("http://gateway.invalid/api", &[("ALL_PROXY", &proxy)]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("12.5"), "{out}");
    let (target, request) = seen
        .recv_timeout(Duration::from_secs(5))
        .expect("the proxy was never asked");
    assert_eq!(target, "gateway.invalid:80");
    assert!(request.starts_with("GET /api/v1/credits"), "{request}");
}
