//! Anthropic Messages API (`/v1/messages`) adapter.
//! Translates between OpenAI-compatible chat payloads/responses and Anthropic's
//! wire format so callers and agents share a single interface.

use serde_json::{Value, json};

pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Returns the root API URL (without trailing `/v1` or `/`).
pub fn root_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    trimmed.strip_suffix("/v1").unwrap_or(trimmed).trim_end_matches('/').to_owned()
}

pub fn messages_url(base_url: &str) -> String {
    format!("{}/v1/messages", root_url(base_url))
}

pub fn models_url(base_url: &str) -> String {
    format!("{}/v1/models", root_url(base_url))
}

/// Converts an OpenAI-compatible `/chat/completions` JSON body to an Anthropic
/// `/v1/messages` request body.
pub fn to_messages_body(openai_body: &Value) -> Value {
    let model = openai_body["model"].as_str().unwrap_or_default();
    let max_tokens = openai_body["max_tokens"]
        .as_u64()
        .or_else(|| openai_body["max_completion_tokens"].as_u64())
        .unwrap_or(8192);

    let mut system_parts: Vec<String> = Vec::new();
    let mut messages: Vec<Value> = Vec::new();

    if let Some(items) = openai_body["messages"].as_array() {
        for msg in items {
            let role = msg["role"].as_str().unwrap_or("user");
            match role {
                "system" | "developer" => {
                    let text = content_to_text(&msg["content"]);
                    if !text.trim().is_empty() {
                        system_parts.push(text);
                    }
                }
                "tool" => {
                    let tool_use_id = msg["tool_call_id"].as_str().unwrap_or("call_0");
                    let block = json!({
                        "type": "tool_result",
                        "tool_use_id": tool_use_id,
                        "content": content_to_text(&msg["content"]),
                    });
                    // Merge consecutive tool results into a single user turn as Anthropic requires.
                    if let Some(last) = messages.last_mut()
                        && last["role"] == "user"
                        && let Some(blocks) = last["content"].as_array_mut()
                        && blocks.iter().all(|b| b["type"] == "tool_result")
                    {
                        blocks.push(block);
                    } else {
                        messages.push(json!({"role": "user", "content": [block]}));
                    }
                }
                "assistant" => {
                    let mut blocks: Vec<Value> = Vec::new();
                    let text = content_to_text(&msg["content"]);
                    if !text.is_empty() {
                        blocks.push(json!({"type": "text", "text": text}));
                    }
                    if let Some(calls) = msg["tool_calls"].as_array() {
                        for tc in calls {
                            let id = tc["id"].as_str().unwrap_or("call_0");
                            let name = tc["function"]["name"].as_str().unwrap_or_default();
                            let input = match &tc["function"]["arguments"] {
                                Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({})),
                                obj @ Value::Object(_) => obj.clone(),
                                _ => json!({}),
                            };
                            blocks.push(json!({
                                "type": "tool_use",
                                "id": id,
                                "name": name,
                                "input": input,
                            }));
                        }
                    }
                    if blocks.is_empty() {
                        continue;
                    }
                    messages.push(json!({"role": "assistant", "content": blocks}));
                }
                _ => {
                    let text = content_to_text(&msg["content"]);
                    if let Some(last) = messages.last_mut()
                        && last["role"] == "user"
                        && let Some(prev) = last["content"].as_str().map(str::to_owned)
                    {
                        last["content"] = Value::String(format!("{prev}\n\n{text}"));
                    } else {
                        messages.push(json!({"role": "user", "content": text}));
                    }
                }
            }
        }
    }

    let mut out = json!({
        "model": model,
        "max_tokens": max_tokens,
        "messages": messages,
    });
    if !system_parts.is_empty() {
        out["system"] = Value::String(system_parts.join("\n\n"));
    }
    if let Some(temp) = openai_body["temperature"].as_f64() {
        // Anthropic accepts temperature in [0.0, 1.0].
        out["temperature"] = json!(temp.clamp(0.0, 1.0));
    }
    if let Some(tools) = openai_body["tools"].as_array().filter(|t| !t.is_empty()) {
        let converted: Vec<Value> = tools
            .iter()
            .filter_map(|t| {
                let func = if t["type"] == "function" { &t["function"] } else { t };
                let name = func["name"].as_str()?;
                let mut schema = func["parameters"].clone();
                if !schema.is_object() {
                    schema = json!({"type": "object", "properties": {}});
                }
                Some(json!({
                    "name": name,
                    "description": func["description"].as_str().unwrap_or_default(),
                    "input_schema": schema,
                }))
            })
            .collect();
        if !converted.is_empty() {
            out["tools"] = Value::Array(converted);
        }
    }
    out
}

/// Converts an Anthropic `/v1/messages` response back into an OpenAI-compatible
/// `/chat/completions` JSON structure.
pub fn from_messages_response(value: &Value) -> Value {
    let mut texts: Vec<String> = Vec::new();
    let mut reasoning_parts: Vec<String> = Vec::new();
    let mut tool_calls: Vec<Value> = Vec::new();

    if let Some(blocks) = value["content"].as_array() {
        for block in blocks {
            match block["type"].as_str().unwrap_or_default() {
                "text" => {
                    if let Some(t) = block["text"].as_str() {
                        texts.push(t.to_owned());
                    }
                }
                "thinking" => {
                    if let Some(t) = block["thinking"].as_str() {
                        reasoning_parts.push(t.to_owned());
                    }
                }
                "tool_use" => {
                    let id = block["id"].as_str().unwrap_or("call_0");
                    let name = block["name"].as_str().unwrap_or_default();
                    let args = serde_json::to_string(&block["input"]).unwrap_or_else(|_| "{}".into());
                    tool_calls.push(json!({
                        "id": id,
                        "type": "function",
                        "function": {
                            "name": name,
                            "arguments": args,
                        }
                    }));
                }
                _ => {}
            }
        }
    }

    let finish_reason = match value["stop_reason"].as_str() {
        Some("max_tokens") => "length",
        Some("refusal") => "content_filter",
        Some("tool_use") => "tool_calls",
        _ => "stop",
    };

    let mut message = json!({
        "role": "assistant",
        "content": texts.join(""),
    });
    if !reasoning_parts.is_empty() {
        message["reasoning_content"] = Value::String(reasoning_parts.join("\n"));
    }
    if !tool_calls.is_empty() {
        message["tool_calls"] = Value::Array(tool_calls);
    }

    json!({
        "id": value["id"],
        "model": value["model"],
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": finish_reason,
        }],
        "usage": value["usage"],
    })
}

fn content_to_text(content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_owned();
    }
    if let Some(parts) = content.as_array() {
        return parts
            .iter()
            .filter_map(|p| p["text"].as_str().or_else(|| p.as_str()))
            .collect::<Vec<_>>()
            .join("");
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_openai_request_and_tools_to_anthropic_messages() {
        let req = json!({
            "model": "claude-sonnet-4-20250514",
            "max_tokens": 4096,
            "temperature": 1.4,
            "messages": [
                {"role": "system", "content": "Translate to Egyptian Arabic."},
                {"role": "user", "content": "1|Hello"},
                {"role": "assistant", "content": "", "tool_calls": [
                    {"id": "t1", "type": "function", "function": {"name": "lookup", "arguments": "{\"q\":\"hero\"}"}}
                ]},
                {"role": "tool", "tool_call_id": "t1", "content": "{\"role\":\"knight\"}"}
            ],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "lookup",
                    "description": "Find character",
                    "parameters": {"type": "object", "properties": {"q": {"type": "string"}}}
                }
            }]
        });
        let out = to_messages_body(&req);
        assert_eq!(out["model"], "claude-sonnet-4-20250514");
        assert_eq!(out["max_tokens"], 4096);
        assert_eq!(out["temperature"], 1.0);
        assert_eq!(out["system"], "Translate to Egyptian Arabic.");
        assert_eq!(out["messages"].as_array().unwrap().len(), 3);
        assert_eq!(out["messages"][1]["content"][0]["type"], "tool_use");
        assert_eq!(out["messages"][1]["content"][0]["input"]["q"], "hero");
        assert_eq!(out["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(out["tools"][0]["input_schema"]["type"], "object");
    }

    #[test]
    fn converts_anthropic_response_with_thinking_text_and_refusal() {
        let raw = json!({
            "id": "msg_1",
            "model": "claude-sonnet-4-20250514",
            "stop_reason": "end_turn",
            "content": [
                {"type": "thinking", "thinking": "hmm"},
                {"type": "text", "text": "1|أهلاً"}
            ]
        });
        let out = from_messages_response(&raw);
        assert_eq!(out["choices"][0]["message"]["content"], "1|أهلاً");
        assert_eq!(out["choices"][0]["message"]["reasoning_content"], "hmm");
        assert_eq!(out["choices"][0]["finish_reason"], "stop");

        let refused = json!({"stop_reason": "refusal", "content": []});
        assert_eq!(from_messages_response(&refused)["choices"][0]["finish_reason"], "content_filter");
    }

    #[test]
    fn normalizes_anthropic_endpoints() {
        assert_eq!(messages_url("https://api.anthropic.com"), "https://api.anthropic.com/v1/messages");
        assert_eq!(messages_url("https://api.anthropic.com/v1/"), "https://api.anthropic.com/v1/messages");
        assert_eq!(models_url("https://api.anthropic.com/v1"), "https://api.anthropic.com/v1/models");
    }
}
