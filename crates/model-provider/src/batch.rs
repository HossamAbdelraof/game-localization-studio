//! Native asynchronous Cloud Batch API support for bulk translation jobs.
//! Supports:
//! - **Gemini Batch API** (`v1beta/models/{model}:batchGenerateContent` with inline requests)
//! - **OpenAI-compatible Batch API** (`/v1/files` JSONL upload + `/v1/batches`)

use crate::{Client, DEFAULT_MAX_TOKENS, ProviderKind, extract_message_text, http_client, parse_response, runtime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

const BATCH_HTTP_TIMEOUT: Duration = Duration::from_secs(180);

/// One batch request item (typically one 50–150 line translation chunk).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchItem {
    pub custom_id: String,
    pub system_prompt: String,
    pub user_prompt: String,
    #[serde(default)]
    pub max_tokens: Option<u32>,
}

/// Handle returned when submitting or polling an asynchronous cloud batch job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchJobHandle {
    pub provider_kind: ProviderKind,
    pub batch_id: String,
    pub model: String,
    pub state: String,
    pub completed: usize,
    pub total: usize,
    #[serde(default)]
    pub output_file_id: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

impl BatchJobHandle {
    pub fn is_succeeded(&self) -> bool {
        matches!(
            self.state.to_ascii_uppercase().as_str(),
            "COMPLETED" | "JOB_STATE_SUCCEEDED" | "BATCH_STATE_SUCCEEDED" | "SUCCEEDED"
        )
    }

    pub fn is_failed(&self) -> bool {
        matches!(
            self.state.to_ascii_uppercase().as_str(),
            "FAILED" | "EXPIRED" | "CANCELLED" | "CANCELED"
                | "JOB_STATE_FAILED" | "JOB_STATE_EXPIRED" | "JOB_STATE_CANCELLED"
                | "BATCH_STATE_FAILED" | "BATCH_STATE_EXPIRED" | "BATCH_STATE_CANCELLED"
        )
    }

    pub fn is_done(&self) -> bool {
        self.is_succeeded() || self.is_failed()
    }
}

/// One parsed output item returned from a completed batch job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchItemResult {
    pub custom_id: String,
    pub text: Option<String>,
    pub error: Option<String>,
}

/// Returns the Gemini native `v1beta` root URL (stripping `/openai` or `/v1beta/openai`).
fn gemini_v1beta_root(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if let Some(root) = trimmed.strip_suffix("/v1beta/openai") {
        return format!("{root}/v1beta");
    }
    if let Some(root) = trimmed.strip_suffix("/openai") {
        return root.trim_end_matches('/').to_owned();
    }
    if trimmed.ends_with("/v1beta") {
        return trimmed.to_owned();
    }
    format!("{trimmed}/v1beta")
}

/// Builds JSONL content for the OpenAI-compatible Batch API (`/v1/batches`).
pub fn build_openai_jsonl(model: &str, items: &[BatchItem], temperature: f32) -> Result<String, String> {
    let model = model.strip_prefix("models/").unwrap_or(model);
    let mut lines = Vec::with_capacity(items.len());
    for item in items {
        let max_tokens = item.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS);
        let row = json!({
            "custom_id": item.custom_id,
            "method": "POST",
            "url": "/v1/chat/completions",
            "body": {
                "model": model,
                "temperature": temperature,
                "max_tokens": max_tokens,
                "messages": [
                    {"role": "system", "content": item.system_prompt},
                    {"role": "user", "content": item.user_prompt},
                ],
            }
        });
        lines.push(serde_json::to_string(&row).map_err(|e| e.to_string())?);
    }
    Ok(lines.join("\n"))
}

/// Parses OpenAI-compatible Batch API output JSONL lines into `BatchItemResult`s.
pub fn parse_openai_jsonl(jsonl: &str) -> Vec<BatchItemResult> {
    jsonl
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            let value: Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(_) => return None,
            };
            let custom_id = value["custom_id"].as_str().unwrap_or_default().to_owned();
            if let Some(err) = value.get("error").filter(|e| !e.is_null()) {
                let msg = err["message"]
                    .as_str()
                    .or_else(|| err.as_str())
                    .unwrap_or("batch item failed")
                    .to_owned();
                return Some(BatchItemResult { custom_id, text: None, error: Some(msg) });
            }
            let status_code = value["response"]["status_code"].as_u64().unwrap_or(200);
            let body = &value["response"]["body"];
            if status_code >= 400 {
                let msg = body["error"]["message"]
                    .as_str()
                    .or_else(|| body["message"].as_str())
                    .unwrap_or("batch request failed")
                    .to_owned();
                return Some(BatchItemResult {
                    custom_id,
                    text: None,
                    error: Some(format!("HTTP {status_code}: {msg}")),
                });
            }
            match extract_message_text(body) {
                Ok(text) => Some(BatchItemResult { custom_id, text: Some(text), error: None }),
                Err(error) => Some(BatchItemResult { custom_id, text: None, error: Some(error) }),
            }
        })
        .collect()
}

/// Builds the JSON payload for Gemini's inline `batchGenerateContent` endpoint.
pub fn build_gemini_batch_body(items: &[BatchItem], temperature: f32) -> Value {
    let requests: Vec<Value> = items
        .iter()
        .map(|item| {
            let max_output_tokens = item.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS);
            let mut request = json!({
                "contents": [{
                    "role": "user",
                    "parts": [{"text": item.user_prompt}],
                }],
                "generationConfig": {
                    "temperature": temperature,
                    "maxOutputTokens": max_output_tokens,
                }
            });
            if !item.system_prompt.trim().is_empty() {
                request["systemInstruction"] = json!({
                    "parts": [{"text": item.system_prompt}],
                });
            }
            json!({
                "request": request,
                "metadata": {"key": item.custom_id},
            })
        })
        .collect();
    json!({
        "batch": {
            "display_name": "game-translation-lab-batch",
            "input_config": {
                "requests": {
                    "requests": requests,
                }
            }
        }
    })
}

/// Parses a completed Gemini batch job response (inline responses).
pub fn parse_gemini_batch_response(value: &Value, custom_ids: &[String]) -> Vec<BatchItemResult> {
    let list = value["response"]["inlinedResponses"]["inlinedResponses"]
        .as_array()
        .or_else(|| value["response"]["inlinedResponses"].as_array())
        .or_else(|| value["inlinedResponses"]["inlinedResponses"].as_array())
        .or_else(|| value["inlinedResponses"].as_array());

    let Some(items) = list else {
        return Vec::new();
    };

    items
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let custom_id = item["metadata"]["key"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| custom_ids.get(idx).cloned())
                .unwrap_or_else(|| idx.to_string());

            if let Some(err) = item.get("error").filter(|e| !e.is_null()) {
                let msg = err["message"]
                    .as_str()
                    .or_else(|| err.as_str())
                    .unwrap_or("gemini batch item failed")
                    .to_owned();
                return BatchItemResult { custom_id, text: None, error: Some(msg) };
            }

            let resp = &item["response"];
            let candidate = &resp["candidates"][0];
            if candidate["finishReason"].as_str() == Some("SAFETY") {
                return BatchItemResult {
                    custom_id,
                    text: None,
                    error: Some(crate::CONTENT_FILTERED.to_owned()),
                };
            }
            let text = candidate["content"]["parts"]
                .as_array()
                .map(|parts| {
                    parts
                        .iter()
                        .filter_map(|p| {
                            if p["thought"].as_bool() == Some(true) {
                                None
                            } else {
                                p["text"].as_str()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("")
                })
                .unwrap_or_default();
            if text.trim().is_empty() {
                BatchItemResult {
                    custom_id,
                    text: None,
                    error: Some(crate::EMPTY_REPLY.to_owned()),
                }
            } else {
                BatchItemResult { custom_id, text: Some(text), error: None }
            }
        })
        .collect()
}

/// Submits a batch translation job to Gemini or an OpenAI-compatible Batch API provider.
pub fn submit_batch(
    client: &Client,
    model: &str,
    items: &[BatchItem],
    temperature: f32,
) -> Result<BatchJobHandle, String> {
    if items.is_empty() {
        return Err("batch has no items".into());
    }
    let key = client
        .keys
        .next()
        .map(|(_, k)| k)
        .ok_or("an API key is required for batch jobs")?;

    match client.kind {
        ProviderKind::Gemini => submit_gemini_batch(client, &key, model, items, temperature),
        ProviderKind::OpenAiCompat | ProviderKind::Nvidia => {
            submit_openai_batch(client, &key, model, items, temperature)
        }
        other => Err(format!("batch API is not supported for provider kind '{other:?}'")),
    }
}

/// Polls the status of a previously submitted batch job.
pub fn poll_batch(client: &Client, handle: &BatchJobHandle) -> Result<BatchJobHandle, String> {
    let key = client
        .keys
        .next()
        .map(|(_, k)| k)
        .ok_or("an API key is required to poll batch jobs")?;

    match handle.provider_kind {
        ProviderKind::Gemini => poll_gemini_batch(client, &key, handle),
        ProviderKind::OpenAiCompat | ProviderKind::Nvidia => poll_openai_batch(client, &key, handle),
        other => Err(format!("batch API is not supported for provider kind '{other:?}'")),
    }
}

/// Fetches parsed results for a completed batch job.
pub fn fetch_batch_results(
    client: &Client,
    handle: &BatchJobHandle,
    custom_ids: &[String],
) -> Result<Vec<BatchItemResult>, String> {
    let key = client
        .keys
        .next()
        .map(|(_, k)| k)
        .ok_or("an API key is required to fetch batch results")?;

    match handle.provider_kind {
        ProviderKind::Gemini => fetch_gemini_results(client, &key, handle, custom_ids),
        ProviderKind::OpenAiCompat | ProviderKind::Nvidia => fetch_openai_results(client, &key, handle),
        other => Err(format!("batch API is not supported for provider kind '{other:?}'")),
    }
}

/// Cancels a running batch job.
pub fn cancel_batch(client: &Client, handle: &BatchJobHandle) -> Result<BatchJobHandle, String> {
    let key = client
        .keys
        .next()
        .map(|(_, k)| k)
        .ok_or("an API key is required to cancel batch jobs")?;

    match handle.provider_kind {
        ProviderKind::Gemini => cancel_gemini_batch(client, &key, handle),
        ProviderKind::OpenAiCompat | ProviderKind::Nvidia => cancel_openai_batch(client, &key, handle),
        other => Err(format!("batch API is not supported for provider kind '{other:?}'")),
    }
}

fn submit_gemini_batch(
    client: &Client,
    key: &str,
    model: &str,
    items: &[BatchItem],
    temperature: f32,
) -> Result<BatchJobHandle, String> {
    let model_id = model.strip_prefix("models/").unwrap_or(model);
    let url = format!("{}/models/{model_id}:batchGenerateContent", gemini_v1beta_root(&client.base_url));
    let body = build_gemini_batch_body(items, temperature);
    let value = runtime().block_on(async {
        let resp = http_client(&client.base_url)
            .post(&url)
            .header("x-goog-api-key", key)
            .timeout(BATCH_HTTP_TIMEOUT)
            .json(&body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        parse_response(status, &text)
    })?;
    let batch_id = value["name"]
        .as_str()
        .ok_or("Gemini batch response did not contain a batch name")?
        .to_owned();
    let state = value["metadata"]["state"]
        .as_str()
        .or_else(|| value["state"].as_str())
        .unwrap_or("JOB_STATE_PENDING")
        .to_owned();
    Ok(BatchJobHandle {
        provider_kind: ProviderKind::Gemini,
        batch_id,
        model: model_id.to_owned(),
        state,
        completed: 0,
        total: items.len(),
        output_file_id: None,
        error: None,
    })
}

fn poll_gemini_batch(client: &Client, key: &str, handle: &BatchJobHandle) -> Result<BatchJobHandle, String> {
    let batch_name = handle.batch_id.trim_start_matches('/');
    let url = format!("{}/{batch_name}", gemini_v1beta_root(&client.base_url));
    let value = runtime().block_on(async {
        let resp = http_client(&client.base_url)
            .get(&url)
            .header("x-goog-api-key", key)
            .timeout(BATCH_HTTP_TIMEOUT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        parse_response(status, &text)
    })?;
    Ok(update_gemini_handle(handle, &value))
}

fn fetch_gemini_results(
    client: &Client,
    key: &str,
    handle: &BatchJobHandle,
    custom_ids: &[String],
) -> Result<Vec<BatchItemResult>, String> {
    let batch_name = handle.batch_id.trim_start_matches('/');
    let url = format!("{}/{batch_name}", gemini_v1beta_root(&client.base_url));
    let value = runtime().block_on(async {
        let resp = http_client(&client.base_url)
            .get(&url)
            .header("x-goog-api-key", key)
            .timeout(BATCH_HTTP_TIMEOUT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        parse_response(status, &text)
    })?;
    Ok(parse_gemini_batch_response(&value, custom_ids))
}

fn cancel_gemini_batch(client: &Client, key: &str, handle: &BatchJobHandle) -> Result<BatchJobHandle, String> {
    let batch_name = handle.batch_id.trim_start_matches('/');
    let url = format!("{}/{batch_name}:cancel", gemini_v1beta_root(&client.base_url));
    runtime().block_on(async {
        let resp = http_client(&client.base_url)
            .post(&url)
            .header("x-goog-api-key", key)
            .timeout(BATCH_HTTP_TIMEOUT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(parse_response(status, &text).unwrap_err());
        }
        Ok::<(), String>(())
    })?;
    let mut updated = handle.clone();
    updated.state = "JOB_STATE_CANCELLED".into();
    Ok(updated)
}

fn update_gemini_handle(handle: &BatchJobHandle, value: &Value) -> BatchJobHandle {
    let done = value["done"].as_bool().unwrap_or(false);
    let state = value["metadata"]["state"]
        .as_str()
        .or_else(|| value["state"].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if done {
                if value.get("error").is_some_and(|e| !e.is_null()) {
                    "JOB_STATE_FAILED".into()
                } else {
                    "JOB_STATE_SUCCEEDED".into()
                }
            } else {
                handle.state.clone()
            }
        });
    let completed = value["metadata"]["batchStats"]["successfulRequestCount"]
        .as_str()
        .and_then(|s| s.parse::<usize>().ok())
        .or_else(|| value["metadata"]["batchStats"]["successfulRequestCount"].as_u64().map(|n| n as usize))
        .unwrap_or(if done && !state.contains("FAIL") && !state.contains("CANCEL") { handle.total } else { handle.completed });
    let total = value["metadata"]["batchStats"]["requestCount"]
        .as_str()
        .and_then(|s| s.parse::<usize>().ok())
        .or_else(|| value["metadata"]["batchStats"]["requestCount"].as_u64().map(|n| n as usize))
        .unwrap_or(handle.total);
    let error = value["error"]["message"].as_str().map(str::to_owned);
    BatchJobHandle {
        provider_kind: handle.provider_kind,
        batch_id: handle.batch_id.clone(),
        model: handle.model.clone(),
        state,
        completed,
        total,
        output_file_id: None,
        error,
    }
}

/// Builds a minimal RFC 7578 `multipart/form-data` body for OpenAI `/v1/files`
/// batch JSONL uploads without requiring the `multipart`/`mime_guess` feature.
fn build_multipart_batch_file(jsonl: &str) -> (String, Vec<u8>) {
    let boundary = "----gtl-batch-boundary-7f9a3c2e1b";
    let mut body = Vec::with_capacity(jsonl.len() + 256);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\n\
             Content-Disposition: form-data; name=\"purpose\"\r\n\r\n\
             batch\r\n\
             --{boundary}\r\n\
             Content-Disposition: form-data; name=\"file\"; filename=\"translation_batch.jsonl\"\r\n\
             Content-Type: application/jsonl\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(jsonl.as_bytes());
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

fn submit_openai_batch(
    client: &Client,
    key: &str,
    model: &str,
    items: &[BatchItem],
    temperature: f32,
) -> Result<BatchJobHandle, String> {
    let base = client.base_url.trim_end_matches('/');
    let jsonl = build_openai_jsonl(model, items, temperature)?;
    let files_url = format!("{base}/files");
    let batches_url = format!("{base}/batches");
    let (content_type, multipart_body) = build_multipart_batch_file(&jsonl);

    let value = runtime().block_on(async {
        let file_resp = http_client(base)
            .post(&files_url)
            .bearer_auth(key)
            .header("Content-Type", content_type)
            .timeout(BATCH_HTTP_TIMEOUT)
            .body(multipart_body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let file_status = file_resp.status();
        let file_text = file_resp.text().await.map_err(|e| e.to_string())?;
        let file_json = parse_response(file_status, &file_text)?;
        let input_file_id = file_json["id"]
            .as_str()
            .ok_or("batch file upload response has no id")?;

        let batch_body = json!({
            "input_file_id": input_file_id,
            "endpoint": "/v1/chat/completions",
            "completion_window": "24h",
        });
        let batch_resp = http_client(base)
            .post(&batches_url)
            .bearer_auth(key)
            .timeout(BATCH_HTTP_TIMEOUT)
            .json(&batch_body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let batch_status = batch_resp.status();
        let batch_text = batch_resp.text().await.map_err(|e| e.to_string())?;
        parse_response(batch_status, &batch_text)
    })?;

    Ok(openai_handle_from_json(client.kind, model, items.len(), &value))
}

fn poll_openai_batch(client: &Client, key: &str, handle: &BatchJobHandle) -> Result<BatchJobHandle, String> {
    let base = client.base_url.trim_end_matches('/');
    let url = format!("{base}/batches/{}", handle.batch_id);
    let value = runtime().block_on(async {
        let resp = http_client(base)
            .get(&url)
            .bearer_auth(key)
            .timeout(BATCH_HTTP_TIMEOUT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        parse_response(status, &text)
    })?;
    Ok(openai_handle_from_json(handle.provider_kind, &handle.model, handle.total, &value))
}

fn fetch_openai_results(
    client: &Client,
    key: &str,
    handle: &BatchJobHandle,
) -> Result<Vec<BatchItemResult>, String> {
    let output_file_id = handle
        .output_file_id
        .as_deref()
        .ok_or("batch job has no output_file_id yet")?;
    let base = client.base_url.trim_end_matches('/');
    let url = format!("{base}/files/{output_file_id}/content");
    let text = runtime().block_on(async {
        let resp = http_client(base)
            .get(&url)
            .bearer_auth(key)
            .timeout(BATCH_HTTP_TIMEOUT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let body = resp.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(parse_response(status, &body).unwrap_err());
        }
        Ok::<String, String>(body)
    })?;
    Ok(parse_openai_jsonl(&text))
}

fn cancel_openai_batch(client: &Client, key: &str, handle: &BatchJobHandle) -> Result<BatchJobHandle, String> {
    let base = client.base_url.trim_end_matches('/');
    let url = format!("{base}/batches/{}/cancel", handle.batch_id);
    let value = runtime().block_on(async {
        let resp = http_client(base)
            .post(&url)
            .bearer_auth(key)
            .timeout(BATCH_HTTP_TIMEOUT)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        parse_response(status, &text)
    })?;
    Ok(openai_handle_from_json(handle.provider_kind, &handle.model, handle.total, &value))
}

fn openai_handle_from_json(kind: ProviderKind, model: &str, fallback_total: usize, value: &Value) -> BatchJobHandle {
    let batch_id = value["id"].as_str().unwrap_or_default().to_owned();
    let state = value["status"].as_str().unwrap_or("validating").to_owned();
    let completed = value["request_counts"]["completed"].as_u64().unwrap_or(0) as usize;
    let total = value["request_counts"]["total"].as_u64().map(|n| n as usize).unwrap_or(fallback_total);
    let output_file_id = value["output_file_id"].as_str().map(str::to_owned);
    let error = value["errors"]["data"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|e| e["message"].as_str())
        .map(str::to_owned)
        .or_else(|| value["error"]["message"].as_str().map(str::to_owned));
    BatchJobHandle {
        provider_kind: kind,
        batch_id,
        model: model.to_owned(),
        state,
        completed,
        total,
        output_file_id,
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_jsonl_builder_and_parser_roundtrip() {
        let items = vec![
            BatchItem {
                custom_id: "chunk_1".into(),
                system_prompt: "Translate.".into(),
                user_prompt: "1|Hello".into(),
                max_tokens: Some(4096),
            },
            BatchItem {
                custom_id: "chunk_2".into(),
                system_prompt: "Translate.".into(),
                user_prompt: "1|Bye".into(),
                max_tokens: None,
            },
        ];
        let jsonl = build_openai_jsonl("models/gpt-4o-mini", &items, 0.2).unwrap();
        let lines: Vec<&str> = jsonl.lines().collect();
        assert_eq!(lines.len(), 2);
        let first: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["custom_id"], "chunk_1");
        assert_eq!(first["body"]["model"], "gpt-4o-mini");
        assert_eq!(first["body"]["max_tokens"], 4096);
        let second: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(second["body"]["max_tokens"], DEFAULT_MAX_TOKENS);

        let output = [
            json!({
                "custom_id": "chunk_1",
                "response": {
                    "status_code": 200,
                    "body": {"choices": [{"message": {"content": "1|أهلاً"}, "finish_reason": "stop"}]}
                }
            }).to_string(),
            json!({
                "custom_id": "chunk_2",
                "response": {
                    "status_code": 429,
                    "body": {"error": {"message": "quota exceeded"}}
                }
            }).to_string(),
        ].join("\n");
        let parsed = parse_openai_jsonl(&output);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].custom_id, "chunk_1");
        assert_eq!(parsed[0].text.as_deref(), Some("1|أهلاً"));
        assert!(parsed[0].error.is_none());
        assert_eq!(parsed[1].custom_id, "chunk_2");
        assert!(parsed[1].text.is_none());
        assert!(parsed[1].error.as_deref().unwrap().contains("quota exceeded"));
    }

    #[test]
    fn gemini_batch_builder_and_parser_roundtrip() {
        assert_eq!(
            gemini_v1beta_root("https://generativelanguage.googleapis.com/v1beta/openai"),
            "https://generativelanguage.googleapis.com/v1beta"
        );
        let items = vec![
            BatchItem {
                custom_id: "b1".into(),
                system_prompt: "Sys".into(),
                user_prompt: "1|Hi".into(),
                max_tokens: Some(2048),
            },
            BatchItem {
                custom_id: "b2".into(),
                system_prompt: "".into(),
                user_prompt: "1|No".into(),
                max_tokens: None,
            },
        ];
        let body = build_gemini_batch_body(&items, 0.1);
        let reqs = body["batch"]["input_config"]["requests"]["requests"].as_array().unwrap();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0]["metadata"]["key"], "b1");
        assert!(reqs[0]["request"].get("systemInstruction").is_some());
        assert!(reqs[1]["request"].get("systemInstruction").is_none());

        let resp = json!({
            "done": true,
            "response": {
                "inlinedResponses": {
                    "inlinedResponses": [
                        {
                            "metadata": {"key": "b1"},
                            "response": {
                                "candidates": [{
                                    "finishReason": "STOP",
                                    "content": {"parts": [
                                        {"thought": true, "text": "internal"},
                                        {"text": "1|أهلاً"}
                                    ]}
                                }]
                            }
                        },
                        {
                            "metadata": {"key": "b2"},
                            "response": {
                                "candidates": [{"finishReason": "SAFETY"}]
                            }
                        }
                    ]
                }
            }
        });
        let results = parse_gemini_batch_response(&resp, &["b1".into(), "b2".into()]);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].text.as_deref(), Some("1|أهلاً"));
        assert_eq!(results[1].error.as_deref(), Some(crate::CONTENT_FILTERED));
    }

    #[test]
    fn batch_handle_states() {
        let mut h = BatchJobHandle {
            provider_kind: ProviderKind::Gemini,
            batch_id: "batches/123".into(),
            model: "gemini-2.5-flash".into(),
            state: "JOB_STATE_RUNNING".into(),
            completed: 0,
            total: 10,
            output_file_id: None,
            error: None,
        };
        assert!(!h.is_done());
        h.state = "JOB_STATE_SUCCEEDED".into();
        assert!(h.is_done() && h.is_succeeded() && !h.is_failed());
        h.state = "failed".into();
        assert!(h.is_done() && h.is_failed() && !h.is_succeeded());
    }
}
