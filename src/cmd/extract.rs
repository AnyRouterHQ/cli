//! `anyr extract <path>...`: structured data out of text files, with a model
//! (`POST /v1/chat/completions`, JSON mode). One request per file.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::api::{context, read_file_capped, send};
use crate::cmd::dispatch::{hint, USAGE};
use crate::cmd::view::print_json;
use crate::key::load_config_if_present;
use crate::parse::{get_string_flag, ParsedArgs};
use crate::spawn::catalog_model_id;

const USAGE_LINE: &str = "Usage: {bin} extract <path>... [--schema <file.json>|--fields a,b,c] [--prompt <text>] [--model <id>]";

const INSTRUCTION: &str = "Extract structured data from the document the user sends. \
Reply with one JSON object and nothing else. Use null for anything the document does not state. \
Never invent values.";

/// What the reply must look like.
#[derive(Debug, PartialEq)]
pub(crate) enum Shape {
    /// Any JSON object.
    Free,
    /// A flat object with these keys, each a string or null.
    Fields(Vec<String>),
    /// A caller-supplied JSON Schema.
    Schema(Value),
}

pub(crate) fn fields_schema(fields: &[String]) -> Value {
    let props: Map<String, Value> = fields
        .iter()
        .map(|f| (f.clone(), json!({"type": ["string", "null"]})))
        .collect();
    json!({"type": "object", "properties": props, "required": fields, "additionalProperties": false})
}

pub(crate) fn request_body(model: &str, shape: &Shape, prompt: Option<&str>, text: &str) -> Value {
    let mut system = INSTRUCTION.to_string();
    if let Some(p) = prompt {
        system.push_str("\n\n");
        system.push_str(p);
    }
    let schema = match shape {
        Shape::Free => None,
        Shape::Fields(f) => Some(fields_schema(f)),
        Shape::Schema(s) => Some(s.clone()),
    };
    let response_format = match schema {
        None => json!({"type": "json_object"}),
        Some(s) => {
            json!({"type": "json_schema", "json_schema": {"name": "extraction", "schema": s}})
        }
    };
    json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": text},
        ],
        "response_format": response_format,
        "stream": false,
    })
}

/// The JSON object in a reply, tolerating a markdown code fence around it.
pub(crate) fn parse_reply(resp: &Value) -> Result<Value, String> {
    let content = resp
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .ok_or("the model sent no content")?;
    let trimmed = content.trim();
    let inner = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .map_or(trimmed, str::trim);
    match serde_json::from_str::<Value>(inner) {
        Ok(v) if v.is_object() => Ok(v),
        Ok(_) => Err("the model did not return a JSON object".into()),
        Err(e) => Err(format!("the model did not return JSON: {e}")),
    }
}

fn shape(parsed: &ParsedArgs) -> Result<Shape, String> {
    let schema = get_string_flag(&parsed.flags, "schema");
    let fields = get_string_flag(&parsed.flags, "fields");
    if schema.is_some() && fields.is_some() {
        return Err(format!("{USAGE}Use --schema or --fields, not both."));
    }
    if let Some(path) = schema {
        let raw = read_file_capped(&path)?;
        let v: Value =
            serde_json::from_str(&raw).map_err(|e| format!("{path} is not valid JSON: {e}"))?;
        return Ok(Shape::Schema(v));
    }
    if let Some(list) = fields {
        let names: Vec<String> = list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if names.is_empty() {
            return Err(format!("{USAGE}--fields needs at least one name."));
        }
        return Ok(Shape::Fields(names));
    }
    Ok(Shape::Free)
}

/// The model `anyr chat` would use: the profile's default, else the gateway's.
fn default_model(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> String {
    let path = crate::config::resolve_config_path(
        get_string_flag(&parsed.flags, "config").as_deref(),
        env,
    );
    let cfg = load_config_if_present(&path);
    let name = get_string_flag(&parsed.flags, "profile")
        .or_else(|| env.get("ANYROUTER_PROFILE").cloned())
        .or_else(|| cfg.as_ref().map(|c| c.active_profile.clone()));
    cfg.as_ref()
        .zip(name)
        .and_then(|(c, n)| c.profiles.get(&n))
        .map_or_else(
            || crate::config::DEFAULT_MODEL.to_string(),
            |p| p.default_model().to_string(),
        )
}

pub(crate) fn run_extract(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let paths = &parsed.passthrough;
    if paths.is_empty() {
        return Err(hint(USAGE_LINE));
    }
    let shape = shape(parsed)?;
    let prompt = get_string_flag(&parsed.flags, "prompt");
    // Read every file before the first request: a typo costs nothing.
    let texts: Vec<String> = paths
        .iter()
        .map(|p| read_file_capped(p))
        .collect::<Result<_, _>>()?;
    let ctx = context(parsed, env);
    ctx.key()?;
    let model = catalog_model_id(
        &get_string_flag(&parsed.flags, "model").unwrap_or_else(|| default_model(parsed, env)),
    );
    let mut results = Map::new();
    for (path, text) in paths.iter().zip(&texts) {
        let body = request_body(&model, &shape, prompt.as_deref(), text).to_string();
        let resp = send(&ctx, "POST", "/v1/chat/completions", Some(&body), true)
            .map_err(|e| format!("{path}: {e}"))?;
        let data = parse_reply(&resp).map_err(|e| format!("{path}: {e}"))?;
        results.insert(path.clone(), data);
    }
    if paths.len() == 1 {
        print_json(&results.into_iter().next().expect("one result").1);
    } else {
        print_json(&Value::Object(results));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schema_or_fields_become_json_schema_mode_and_neither_is_plain_json_mode() {
        let free = request_body("m", &Shape::Free, None, "doc");
        assert_eq!(free["response_format"]["type"], "json_object");
        let f = request_body(
            "m",
            &Shape::Fields(vec!["total".into(), "date".into()]),
            Some("USD only"),
            "doc",
        );
        assert_eq!(f["response_format"]["type"], "json_schema");
        let s = &f["response_format"]["json_schema"]["schema"];
        assert_eq!(s["required"], json!(["total", "date"]));
        assert_eq!(s["properties"]["total"]["type"], json!(["string", "null"]));
        assert!(f["messages"][0]["content"]
            .as_str()
            .unwrap()
            .ends_with("USD only"));
        assert_eq!(f["messages"][1]["content"], "doc");
    }

    #[test]
    fn a_fenced_or_non_object_reply_is_handled_not_passed_through() {
        let reply = |c: &str| json!({"choices": [{"message": {"content": c}}]});
        assert_eq!(parse_reply(&reply("{\"a\":1}")).unwrap(), json!({"a": 1}));
        assert_eq!(
            parse_reply(&reply("```json\n{\"a\":1}\n```")).unwrap(),
            json!({"a": 1})
        );
        assert!(parse_reply(&reply("[1]"))
            .unwrap_err()
            .contains("JSON object"));
        assert!(parse_reply(&reply("sorry"))
            .unwrap_err()
            .contains("not return JSON"));
        assert!(parse_reply(&json!({})).unwrap_err().contains("no content"));
    }
}
