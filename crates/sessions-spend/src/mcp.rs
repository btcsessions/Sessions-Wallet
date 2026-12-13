//! The transport to Bitrefill's server: JSON-RPC over HTTPS, one request per
//! tool call (the server keeps no session). Answers come back as JSON or as
//! a one-message event stream; the tool's own answer is text inside it, in
//! JSON or TOON.

use std::time::Duration;

use serde_json::{json, Value};

use crate::{toon, Result, SpendError};

pub const ENDPOINT: &str = "https://api.bitrefill.com/mcp";
/// Bitrefill allows 30 requests a minute per sign-in; nothing here comes
/// close, and callers must keep it that way (no polling faster than every
/// few seconds, no loops over the catalogue).
pub const REQUESTS_PER_MINUTE: u32 = 30;

/// A tool's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// The answer as JSON, whichever format it came in.
    pub value: Value,
    /// The answer's text exactly as sent.
    pub text: String,
}

pub fn client() -> Result<reqwest::Client> {
    sessions_tor::route::http(reqwest::Client::builder()
        .user_agent(concat!("SessionsWallet/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(45))
        ).build()
        .map_err(SpendError::from)
}

/// Call one tool with an access token.
pub async fn call(http: &reqwest::Client, endpoint: &str, token: &str, tool: &str, arguments: Value) -> Result<Answer> {
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let response = http
        .post(endpoint)
        .bearer_auth(token)
        // Both are required: the server refuses a request missing either.
        .header("Accept", "application/json, text/event-stream")
        .json(&request)
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    read(status, &body)
}

/// The tools this sign-in may use, each with the arguments it takes. (The
/// list is longer signed in than as a guest, and Bitrefill changes limits
/// without notice: asking beats assuming.)
pub async fn list_tools(http: &reqwest::Client, endpoint: &str, token: &str) -> Result<Vec<Value>> {
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let response = http
        .post(endpoint)
        .bearer_auth(token)
        .header("Accept", "application/json, text/event-stream")
        .json(&request)
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    read_tools(status, &body)
}

pub fn read_tools(status: u16, body: &str) -> Result<Vec<Value>> {
    match status {
        200..=299 => {}
        401 => return Err(SpendError::Unauthorized),
        429 => return Err(SpendError::RateLimited),
        _ => {
            return Err(SpendError::Server {
                code: format!("HTTP {status}"),
                message: format!("the server answered with an error ({status})"),
            })
        }
    }
    let message = rpc_message(body).ok_or_else(|| SpendError::Unreadable("no message".into()))?;
    message
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| SpendError::Unreadable("tool list".into()))
}

/// What one tool takes: its arguments' names with their kinds and limits.
pub fn tool_properties<'a>(tools: &'a [Value], name: &str) -> Option<&'a serde_json::Map<String, Value>> {
    tools
        .iter()
        .find(|t| t.get("name").and_then(Value::as_str) == Some(name))?
        .pointer("/inputSchema/properties")?
        .as_object()
}

/// Make sense of an HTTP answer to a tool call.
pub fn read(status: u16, body: &str) -> Result<Answer> {
    match status {
        200..=299 => {}
        401 => return Err(SpendError::Unauthorized),
        429 => return Err(SpendError::RateLimited),
        _ => {
            return Err(SpendError::Server {
                code: format!("HTTP {status}"),
                message: format!("the server answered with an error ({status})"),
            })
        }
    }
    let message = rpc_message(body).ok_or_else(|| SpendError::Unreadable("no message".into()))?;
    if let Some(error) = message.get("error") {
        return Err(SpendError::Server {
            code: error.get("code").map(|c| c.to_string()).unwrap_or_default(),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("request refused")
                .to_string(),
        });
    }
    let result = message
        .get("result")
        .ok_or_else(|| SpendError::Unreadable("no result".into()))?;
    let text = result
        .get("content")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    let value = match result.get("structuredContent") {
        Some(v) if !v.is_null() => v.clone(),
        _ => parse_text(&text),
    };
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        let pick = |k: &str| value.get(k).and_then(Value::as_str).map(String::from);
        return Err(SpendError::Server {
            code: pick("code").unwrap_or_default(),
            message: pick("error")
                .or_else(|| pick("message"))
                .unwrap_or_else(|| first_line(&text)),
        });
    }
    Ok(Answer { value, text })
}

/// The JSON-RPC message in a body: plain JSON, or the last `data:` line of
/// an event stream that carries a result or an error.
fn rpc_message(body: &str) -> Option<Value> {
    let trimmed = body.trim_start();
    if trimmed.starts_with('{') {
        return serde_json::from_str(trimmed).ok();
    }
    body.lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
        .rfind(|v| v.get("result").is_some() || v.get("error").is_some())
}

/// A tool's text as JSON: it is JSON already, or TOON.
pub fn parse_text(text: &str) -> Value {
    let t = text.trim();
    if t.starts_with('{') || t.starts_with('[') {
        if let Ok(v) = serde_json::from_str(t) {
            return v;
        }
    }
    toon::decode(t)
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or("request refused").trim();
    line.chars().take(200).collect()
}

/// An answer's outline with every value left out: field names, kinds and
/// sizes only. For "what did Bitrefill actually send?" without showing a
/// code, a link or an address. A few status fields keep their value.
pub fn shape(value: &Value) -> Value {
    const SHOWN: [&str; 9] = [
        "invoice_status",
        "orders_delivery_status",
        "status",
        "type",
        "currency",
        "payment_method",
        "package_currency",
        "payment_currency",
        "recipient_type",
    ];
    fn walk(v: &Value, key: &str) -> Value {
        match v {
            Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), walk(v, k))).collect()),
            Value::Array(a) => json!({ "list": a.len(), "of": a.first().map(|f| walk(f, key)) }),
            Value::String(s) if SHOWN.contains(&key) && s.len() <= 32 => Value::String(format!("= {s}")),
            Value::String(s) => Value::String(format!("text, {} long", s.chars().count())),
            Value::Number(_) => Value::String("number".into()),
            Value::Bool(_) => Value::String("yes/no".into()),
            Value::Null => Value::Null,
        }
    }
    walk(value, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_live_event_stream_answer() {
        let a = read(200, include_str!("../tests/fixtures/search.sse")).unwrap();
        assert_eq!(a.value["found"], 259);
        assert_eq!(a.value["products"][0]["slug"], "amazon_ca-canada");
        assert!(a.text.starts_with("categories[37]"));
    }

    #[test]
    fn reads_the_tool_list() {
        let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"tools\":[{\"name\":\"list-invoices\",\"inputSchema\":{\"type\":\"object\",\"properties\":{\"limit\":{\"type\":\"integer\",\"maximum\":20}}}}]}}\n\n";
        let tools = read_tools(200, body).unwrap();
        assert_eq!(tool_properties(&tools, "list-invoices").unwrap()["limit"]["maximum"], 20);
        assert!(tool_properties(&tools, "update-order").is_none());
        assert!(matches!(read_tools(401, ""), Err(SpendError::Unauthorized)));
        assert!(matches!(read_tools(200, "{\"result\":{}}"), Err(SpendError::Unreadable(_))));
    }

    #[test]
    fn reads_plain_json_answers_and_json_text() {
        let body = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"response\":{\"invoice_id\":\"abc\"}}"}]}}"#;
        assert_eq!(read(200, body).unwrap().value["response"]["invoice_id"], "abc");
        let body = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[],"structuredContent":{"x":1}}}"#;
        assert_eq!(read(200, body).unwrap().value["x"], 1);
    }

    #[test]
    fn errors_are_told_apart() {
        assert!(matches!(read(401, "Unauthorized"), Err(SpendError::Unauthorized)));
        assert!(matches!(read(429, "{}"), Err(SpendError::RateLimited)));
        assert!(matches!(read(500, ""), Err(SpendError::Server { .. })));
        assert!(matches!(read(200, "nonsense"), Err(SpendError::Unreadable(_))));
        let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"isError\":true,\"content\":[{\"type\":\"text\",\"text\":\"error: Product is out of stock\\ncode: INVALID_INPUT\"}]}}\n\n";
        match read(200, body) {
            Err(SpendError::Server { code, message }) => {
                assert_eq!(code, "INVALID_INPUT");
                assert_eq!(message, "Product is out of stock");
            }
            other => panic!("{other:?}"),
        }
        let body = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"Invalid params"}}"#;
        assert!(matches!(read(200, body), Err(SpendError::Server { message, .. }) if message == "Invalid params"));
    }

    #[test]
    fn shapes_keep_no_secrets() {
        let v = serde_json::json!({
            "invoice_status": "complete",
            "orders": [{ "id": "o1", "redemption_info": { "code": "1234-5678-9012", "pin": 4821, "link": "https://x/#secret" } }],
            "payment_info": { "address": "lnbc1secret" },
        });
        let s = shape(&v).to_string();
        assert!(s.contains("= complete"));
        for secret in ["1234", "4821", "secret", "o1", "lnbc"] {
            assert!(!s.contains(secret), "{secret} leaked: {s}");
        }
        assert!(s.contains("redemption_info") && s.contains("text, 14 long"));
    }
}
