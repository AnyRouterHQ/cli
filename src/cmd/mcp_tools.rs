//! `anyr mcp tools | call`: a small MCP client for the gateway in search mode.
//! The gateway is stateless, so there is no `initialize` step.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::api::{context, Ctx};
use crate::cmd::view::{parse_limit, print_json, print_table};
use crate::exit::{tag, ERROR, NOT_FOUND};
use crate::parse::{get_string_flag, ParsedArgs};

const SEARCH: &str = "tools_search";
const CALL: &str = "tools_call";
/// The most `tools_search` returns.
const SEARCH_MAX: u32 = 20;

/// One tool as `tools/list` or `tools_search` describes it.
struct Tool {
    name: String,
    description: String,
    input_schema: Value,
    /// MCP annotations; null when the gateway sent none.
    hints: Value,
}

impl Tool {
    fn parse(row: &Value) -> Tool {
        let text = |k: &str| row[k].as_str().unwrap_or_default().to_string();
        let schema = row.get("inputSchema").or_else(|| row.get("input_schema"));
        Tool {
            name: text("name"),
            description: text("description"),
            input_schema: schema.cloned().unwrap_or(Value::Null),
            hints: row["annotations"].clone(),
        }
    }

    /// Runs without asking: it says it only reads, or that it destroys
    /// nothing. MCP's defaults for a missing hint are the unsafe ones.
    fn is_safe(&self) -> bool {
        self.hints["readOnlyHint"] == true || self.hints["destructiveHint"] == false
    }
}

/// The JSON-RPC message in a reply: plain JSON, or an SSE `data:` line.
fn parse_reply(body: &str) -> Option<Value> {
    let answer = |text: &str| {
        serde_json::from_str::<Value>(text.trim())
            .ok()
            .filter(|v| v.get("result").is_some() || v.get("error").is_some())
    };
    answer(body).or_else(|| {
        body.lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .find_map(answer)
    })
}

/// One request; the `result` of its reply.
fn rpc(ctx: &Ctx, method: &str, params: Value) -> Result<Value, String> {
    let url = format!("{}?tools=search", crate::cmd::mcp::mcp_url(&ctx.base));
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let (status, body) = crate::http::http_post_mcp(&url, ctx.key()?, &request.to_string())?;
    if !(200..300).contains(&status) {
        return Err(crate::http::status_error(status, &body));
    }
    let mut reply = parse_reply(&body)
        .ok_or_else(|| format!("The MCP gateway at {url} sent a reply anyr cannot read."))?;
    if let Some(error) = reply.get("error") {
        let message = error["message"].as_str().unwrap_or("unknown error");
        let kind = if error["code"] == -32602 && message.contains("not found") {
            NOT_FOUND
        } else {
            ERROR
        };
        return Err(tag(kind, format!("MCP {method} failed: {message}")));
    }
    Ok(reply["result"].take())
}

fn call_tool(ctx: &Ctx, name: &str, arguments: Value) -> Result<Value, String> {
    rpc(
        ctx,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )
}

/// The text blocks of a tool result.
fn texts(result: &Value) -> Vec<&str> {
    result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect()
}

fn listed(ctx: &Ctx) -> Result<Vec<Tool>, String> {
    let result = rpc(ctx, "tools/list", json!({}))?;
    Ok(result["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .map(Tool::parse)
        .collect())
}

fn search(ctx: &Ctx, query: &str, limit: Option<u32>) -> Result<Vec<Tool>, String> {
    let mut arguments = json!({ "query": query });
    if let Some(limit) = limit {
        arguments["limit"] = limit.into();
    }
    let result = call_tool(ctx, SEARCH, arguments)?;
    let text = texts(&result).join("\n");
    let found: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    match found["tools"].as_array() {
        Some(rows) if result["isError"] != true => Ok(rows.iter().map(Tool::parse).collect()),
        _ => Err(format!("Tool search failed: {text}")),
    }
}

/// `mcp tools [query]`.
pub(crate) fn tools(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    query: &[&str],
) -> Result<i32, String> {
    let query = query.join(" ");
    let max = if query.is_empty() { 1000 } else { SEARCH_MAX };
    let limit = parse_limit(get_string_flag(&parsed.flags, "limit").as_deref(), max)?;
    let ctx = context(parsed, env)?;
    let tools = if query.is_empty() {
        let mut all = listed(&ctx)?;
        all.truncate(limit.map_or(all.len(), |n| n as usize));
        all
    } else {
        let mut found = search(&ctx, &query, limit)?;
        // Search results carry no hints; the listed tools have theirs.
        if ctx.json {
            let known = listed(&ctx)?;
            for tool in &mut found {
                if let Some(same) = known.iter().find(|k| k.name == tool.name) {
                    tool.hints = same.hints.clone();
                }
            }
        }
        found
    };
    if ctx.json {
        let rows: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({ "name": t.name, "description": t.description,
                        "input_schema": t.input_schema, "hints": t.hints })
            })
            .collect();
        print_json(&json!({ "tools": rows }));
    } else if tools.is_empty() {
        println!("No tool matches \"{query}\".");
    } else {
        let rows: Vec<Vec<String>> = tools
            .iter()
            .map(|t| {
                let first = t.description.lines().next().unwrap_or_default();
                vec![t.name.clone(), first.chars().take(100).collect()]
            })
            .collect();
        print_table(&["name", "description"], &rows);
    }
    Ok(0)
}

/// The arguments object from `'{…}'`, `-` (stdin) or `@file`.
fn arguments(tool: &str, raw: Option<&str>) -> Result<Value, String> {
    let bad = |why: String| crate::cmd::dispatch::hint(&format!("Arguments for {tool} {why}."));
    let text = match raw {
        None => return Ok(Value::Object(Map::new())),
        Some("-") => std::io::read_to_string(crate::out::WaitingStdin)
            .map_err(|e| format!("cannot read stdin: {e}"))?,
        Some(raw) => match raw.strip_prefix('@') {
            Some(path) => std::fs::read_to_string(path)
                .map_err(|e| bad(format!("cannot be read from {path}: {e}")))?,
            None => raw.to_string(),
        },
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(v @ Value::Object(_)) => Ok(v),
        Ok(_) => Err(bad(
            "must be a JSON object, such as '{\"query\":\"x\"}'".into()
        )),
        Err(e) => Err(bad(format!("are not valid JSON: {e}"))),
    }
}

/// `mcp call <tool> [args]`.
pub(crate) fn call(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    name: &str,
    raw: Option<&str>,
) -> Result<i32, String> {
    // It would run another tool without that tool's own hints.
    if name == CALL {
        return Err(crate::cmd::dispatch::hint(
            "Name the tool itself: {bin} mcp call <tool> '{…}'",
        ));
    }
    let arguments = arguments(name, raw)?;
    let ctx = context(parsed, env)?;
    let mut direct = true;
    let mut tool = listed(&ctx)?.into_iter().find(|t| t.name == name);
    if tool.is_none() {
        direct = false;
        // An exact name ranks first.
        tool = search(&ctx, name, Some(SEARCH_MAX))?
            .into_iter()
            .find(|t| t.name == name);
    }
    let Some(tool) = tool else {
        let bin = crate::help::invoked_bin();
        let hint = crate::term::dim("hint:");
        return Err(tag(
            NOT_FOUND,
            format!(
                "No tool \"{name}\" for this key.\n\
                 {hint} search with `{bin} mcp tools \"<words>\"`\n\
                 {hint} hub tools need a management key in ANYROUTER_API_KEY (prefix ak_)"
            ),
        ));
    };
    if !tool.is_safe() {
        let why = if tool.hints.is_null() {
            "has no safety hints, so anyr treats it as destructive"
        } else {
            "can delete or overwrite data"
        };
        crate::api::confirm(parsed, &format!("{name} {why}."))?;
    }
    let result = if direct {
        call_tool(&ctx, name, arguments)?
    } else {
        call_tool(&ctx, CALL, json!({ "name": name, "arguments": arguments }))?
    };
    let text = texts(&result);
    if result["isError"] == true {
        // Printed here: the tool's own words must not pick another exit code.
        let said = text.join("\n");
        let message = if said.trim().is_empty() {
            format!("{name} failed without a message.")
        } else {
            said
        };
        crate::exit::print(ERROR, &message);
        return Ok(ERROR);
    }
    if ctx.json {
        print_json(&result);
    } else if text.is_empty() {
        // Images and other blocks: show the result as it came.
        println!(
            "{}",
            serde_json::to_string_pretty(&result).unwrap_or_default()
        );
    } else {
        for block in text {
            println!("{block}");
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_is_read_as_plain_json_or_one_sse_data_line() {
        let want = json!({"jsonrpc": "2.0", "id": 1, "result": {"tools": []}});
        let plain = want.to_string();
        let sse = format!("event: message\ndata: {plain}\n\n");
        assert_eq!(parse_reply(&plain), Some(want.clone()));
        assert_eq!(parse_reply(&sse), Some(want));
        assert_eq!(parse_reply("<html>busy</html>"), None);
    }

    #[test]
    fn only_a_tool_that_says_it_is_harmless_runs_without_yes() {
        let safe =
            |hints: Value| Tool::parse(&json!({"name": "t", "annotations": hints})).is_safe();
        assert!(safe(json!({"readOnlyHint": true})));
        assert!(safe(
            json!({"readOnlyHint": false, "destructiveHint": false})
        ));
        assert!(!safe(
            json!({"readOnlyHint": false, "destructiveHint": true})
        ));
        // MCP reads a missing destructiveHint as true.
        assert!(!safe(json!({"readOnlyHint": false})));
        assert!(!safe(Value::Null));
    }
}
