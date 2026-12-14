//! The model server inside the sandbox: vLLM, which serves
//! `/v1/messages` (Claude Code) and `/v1/chat/completions` (OpenCode).
//! `/v1/responses` (Codex) is not wired, so Codex is refused.

use std::collections::BTreeMap;

pub const PORT: u16 = 8000;
pub const MODELS_DIR: &str = "/models";
pub const VOLUME: &str = "anyr-models";
pub const LOG: &str = "/tmp/vllm.log";

/// Name the server answers to: the HF id's last path part, lowercased.
pub fn served_name(hf_id: &str) -> String {
    hf_id
        .rsplit('/')
        .next()
        .unwrap_or(hf_id)
        .to_ascii_lowercase()
}

/// `org/name`, letters, digits and `-_.` only: it ends up in a shell word.
pub fn validate_hf_id(id: &str) -> Result<(), String> {
    let ok = id.split('/').count() == 2
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
        && !id.starts_with('/')
        && !id.contains("..");
    if ok {
        Ok(())
    } else {
        Err(format!(
            "--model \"{id}\" is not a Hugging Face id like org/name"
        ))
    }
}

/// vLLM tool-call parser by model family; hermes covers the Qwen2.5 style.
pub fn tool_parser(hf_id: &str) -> &'static str {
    let l = hf_id.to_ascii_lowercase();
    if l.contains("qwen3-coder") {
        "qwen3_coder"
    } else if l.contains("gpt-oss") {
        "openai"
    } else if l.contains("llama") {
        "llama3_json"
    } else if l.contains("glm") {
        "glm45"
    } else {
        "hermes"
    }
}

/// Downloads the weights into the volume. Runs where the network is open.
pub fn download_argv(hf_id: &str) -> Vec<String> {
    vec![
        "python3".into(),
        "-c".into(),
        format!(
            "from huggingface_hub import snapshot_download as d; d('{hf_id}', cache_dir='{MODELS_DIR}')"
        ),
    ]
}

/// Env for the download only; the token never reaches the run sandbox.
pub fn download_env(local_env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    local_env
        .get("HF_TOKEN")
        .map(|t| {
            let mut env = BTreeMap::new();
            env.insert("HF_TOKEN".to_string(), t.clone());
            env
        })
        .unwrap_or_default()
}

/// Starts vLLM in the background on 127.0.0.1 and waits until it answers.
/// The bearer token comes in as `$ANYR_TOKEN`, never on a command line.
pub fn start_script(hf_id: &str, served: &str) -> String {
    let parser = tool_parser(hf_id);
    format!(
        "export VLLM_API_KEY=\"$ANYR_TOKEN\" HF_HUB_OFFLINE=1 HF_HOME={MODELS_DIR}\n\
         nohup vllm serve {hf_id} --served-model-name {served} --host 127.0.0.1 --port {PORT} \
         --download-dir {MODELS_DIR} --enable-auto-tool-choice --tool-call-parser {parser} >{LOG} 2>&1 &\n\
         for i in $(seq 1 120); do\n\
           if curl -fs -m 3 -H \"Authorization: Bearer $ANYR_TOKEN\" http://127.0.0.1:{PORT}/v1/models >/dev/null 2>&1; then exit 0; fi\n\
           sleep 5\n\
         done\n\
         tail -n 20 {LOG} >&2\n\
         exit 1\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hf_id_is_checked_before_it_reaches_a_shell() {
        assert!(validate_hf_id("Qwen/Qwen3-Coder-30B-A3B-Instruct").is_ok());
        assert!(validate_hf_id("x; rm -rf /").is_err());
        assert!(validate_hf_id("../x/y").is_err());
        assert!(validate_hf_id("justname").is_err());
        assert!(validate_hf_id("a/b/c").is_err());
    }

    #[test]
    fn served_name_and_parser() {
        assert_eq!(served_name("Qwen/Qwen3-Coder-30B"), "qwen3-coder-30b");
        assert_eq!(tool_parser("Qwen/Qwen3-Coder-30B"), "qwen3_coder");
        assert_eq!(tool_parser("openai/gpt-oss-20b"), "openai");
        assert_eq!(tool_parser("Qwen/Qwen2.5-Coder-32B-Instruct"), "hermes");
    }

    #[test]
    fn start_script_binds_localhost_offline_and_keeps_the_token_off_argv() {
        let s = start_script(
            "Qwen/Qwen2.5-Coder-32B-Instruct",
            "qwen2.5-coder-32b-instruct",
        );
        assert!(s.contains("--host 127.0.0.1"));
        assert!(s.contains("HF_HUB_OFFLINE=1"));
        assert!(s.contains("VLLM_API_KEY=\"$ANYR_TOKEN\""));
        assert!(!s.contains("--api-key"));
    }

    #[test]
    fn only_hf_token_reaches_the_download() {
        let env = BTreeMap::from([
            ("HF_TOKEN".to_string(), "hf".to_string()),
            ("MODAL_TOKEN_SECRET".to_string(), "s".to_string()),
        ]);
        let d = download_env(&env);
        assert_eq!(d.len(), 1);
        assert_eq!(d["HF_TOKEN"], "hf");
    }
}
