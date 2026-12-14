//! Launch preflight: one tiny chat request before an agent starts, so a
//! rejected launch says what to do instead of flashing and vanishing inside
//! the agent. Design A's cards for 402 (credits), 403 (needs your key) and
//! 429 (rate limited). Anything inconclusive (no network, a slow upstream)
//! launches anyway.

use crate::exit;

/// Longer than this and the upstream is only slow, not refusing.
const BLOCK_MS: u64 = 3_500;

/// The first line of an error card plus its `hint:` and `url:` lines, tagged
/// with the exit code for the status. `None` means launch.
pub(crate) fn card(
    status: u16,
    body: &str,
    retry_after: Option<u64>,
    tool: &str,
    model: &str,
    base: &str,
) -> Option<String> {
    let code = exit::for_response(status, body);
    let origin = origin(base);
    let text = match code {
        exit::PAYMENT_REQUIRED => format!(
            "Out of credits (HTTP {status}). {tool} was not started.\nhint: Top up, or pick a free model: anyr model list\nurl: {origin}/dashboard/credits"
        ),
        exit::BYOK_REQUIRED => {
            let provider = model.split('/').next().unwrap_or(model);
            format!(
                "{model} needs your own {provider} key (HTTP {status}). {tool} was not started.\nhint: anyr byok add {provider}\nurl: {origin}/dashboard/byok"
            )
        }
        exit::RATE_LIMITED => {
            let after = retry_after.map_or("shortly".to_string(), |s| format!("{s}s"));
            let mut t = format!(
                "Rate limited (HTTP {status}). {tool} was not started.\nhint: retry after {after} or pass another -m"
            );
            if let Some(s) = retry_after {
                t.push_str(&format!("\nretry_after_s: {s}"));
            }
            t
        }
        _ => return None,
    };
    Some(exit::tag(code, text))
}

fn origin(base: &str) -> String {
    let b = base.trim_end_matches('/');
    b.strip_suffix("/api").unwrap_or(b).to_string()
}

/// Probe `model` on `base`. `Ok` when it answered or could not be asked.
#[cfg(feature = "native")]
pub(crate) fn probe(base: &str, key: &str, tool: &str, model: &str) -> Result<(), String> {
    let url = crate::http::join_api(base, "/v1/chat/completions");
    // WHY: a BYOK upstream rejects a high output ceiling before generating, so
    // the probe asks for what a coding agent asks for and still costs nothing.
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 32000,
        "messages": [{"role": "user", "content": "ping"}],
    })
    .to_string();
    let agent = crate::http::builder_for(&url)
        .timeout(std::time::Duration::from_millis(BLOCK_MS))
        .build();
    let req = agent
        .post(&url)
        .set("Authorization", &format!("Bearer {key}"))
        .set("Content-Type", "application/json");
    let resp = match req.send_string(&body) {
        Ok(_) => return Ok(()),
        Err(ureq::Error::Status(_, r)) => r,
        Err(_) => return Ok(()),
    };
    let status = resp.status();
    let retry_after = resp
        .header("retry-after")
        .and_then(|v| v.trim().parse().ok());
    let text = resp.into_string().unwrap_or_default();
    match card(status, &text, retry_after, tool, model, base) {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://anyrouter.dev/api";

    #[test]
    fn credits_card_links_the_top_up_page() {
        let err = card(402, "{}", None, "claude", "z-ai/glm-4.7", BASE).unwrap();
        let (code, msg) = exit::classify(&err);
        assert_eq!(exit::number(code), 4);
        assert!(msg.contains("claude was not started"), "{msg}");
        assert!(msg.contains("url: https://anyrouter.dev/dashboard/credits"));
        assert!(msg.contains("anyr model list"));
    }

    #[test]
    fn a_403_with_a_provider_code_asks_for_the_providers_key() {
        let body = r#"{"error":{"code":"byok_required"}}"#;
        let err = card(403, body, None, "codex", "openai/gpt-5.4", BASE).unwrap();
        let (code, msg) = exit::classify(&err);
        assert_eq!(exit::number(code), 5);
        assert!(
            msg.contains("openai/gpt-5.4 needs your own openai key"),
            "{msg}"
        );
        assert!(msg.contains("hint: anyr byok add openai"));
    }

    #[test]
    fn a_rejected_key_is_not_a_launch_card() {
        assert!(card(401, "{}", None, "claude", "m/x", BASE).is_none());
        assert!(card(403, "{}", None, "claude", "m/x", BASE).is_none());
        assert!(card(500, "{}", None, "claude", "m/x", BASE).is_none());
    }

    #[test]
    fn rate_limit_carries_retry_after() {
        let err = card(429, "{}", Some(8), "claude", "m/x", BASE).unwrap();
        let (code, msg) = exit::classify(&err);
        assert_eq!(exit::number(code), 6);
        assert!(msg.contains("retry after 8s"), "{msg}");
        let json: serde_json::Value = serde_json::from_str(&exit::json_line(code, &msg)).unwrap();
        assert_eq!(json["error"]["retry_after_s"], 8);
        assert_eq!(json["error"]["status"], 429);
    }
}
