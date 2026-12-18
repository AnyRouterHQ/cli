//! wasm-bindgen entry for the browser terminal on anyrouter.dev/cli.
//!
//! Rust holds the logic that must match the native CLI: command help and
//! dry-runs, device-login parsing, key masking. The page does the fetches.

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn version() -> String {
    crate::VERSION.to_string()
}

/// Run one CLI line in the browser. Returns stdout-like text.
#[wasm_bindgen]
pub fn run_line(line: &str) -> String {
    crate::demo::run_demo(line)
}

/// Body for `POST /v1/auth/cli/device/start`.
#[wasm_bindgen]
pub fn device_start_body(key_label: &str) -> String {
    crate::auth::device_start_body(Some("web"), key_label)
}

/// Parse the device-start reply into JSON, or throw with the reason.
#[wasm_bindgen]
pub fn device_start(body: &str) -> Result<String, String> {
    crate::demo::device_start_json(body)
}

/// Turn one device-token poll (HTTP status and body) into a JSON state.
#[wasm_bindgen]
pub fn device_poll(status: u16, body: &str) -> String {
    crate::demo::device_poll_json(status, body)
}

/// `sk-ar-v1-…7a8b` form, safe to print.
#[wasm_bindgen]
pub fn mask_key(key: &str) -> String {
    crate::key::mask_api_key(Some(key))
}
