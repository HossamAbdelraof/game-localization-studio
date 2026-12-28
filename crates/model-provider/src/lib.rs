use serde_json::json;

const SERVICE: &str = "game-translation-lab";
/// The error of `ask` when the model answered with nothing usable. The server
/// itself works, so this must not count as a server failure.
pub const EMPTY_REPLY: &str =
    "provider returned no message content; reasoning content is not a translation result";

#[derive(Clone, Debug)]
pub struct OpenAiProvider {
    pub base_url: String,
    pub api_key: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug)]
pub struct ChatReply {
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub raw_message: serde_json::Value,
}

impl OpenAiProvider {
    pub fn local_lm_studio() -> Self {
        Self {
            base_url: "http://127.0.0.1:1234/v1".into(),
            api_key: None,
        }
    }

    fn is_local(&self) -> bool {
        let lower = self.base_url.trim().to_ascii_lowercase();
        lower.starts_with("http://127.0.0.1")
            || lower.starts_with("http://localhost")
            || lower.starts_with("http://[::1]")
            || lower.starts_with("https://127.0.0.1")
            || lower.starts_with("https://localhost")
    }

    fn client(&self) -> Result<reqwest::blocking::Client, String> {
        let mut builder = reqwest::blocking::Client::builder()
            // A model on modest hardware needs minutes for one batch, and queues parallel ones.
            .timeout(std::time::Duration::from_secs(600));
        if self.is_local() {
            builder = builder.no_proxy();
        }
        builder.build().map_err(|e| e.to_string())
    }

    fn read_json_response(response: reqwest::blocking::Response) -> Result<serde_json::Value, String> {
        let status = response.status();
        let text = response.text().map_err(|e| e.to_string())?;
        if !status.is_success() {
            let detail = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| {
                    v["error"]["message"]
                        .as_str()
                        .or_else(|| v["message"].as_str())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| text.chars().take(300).collect());
            return Err(format!("HTTP {} {}: {}", status.as_u16(), status.canonical_reason().unwrap_or(""), detail.trim()));
        }
        serde_json::from_str(&text).map_err(|e| format!("invalid JSON response: {e}"))
    }

    fn clean_api_key(&self) -> Option<&str> {
        let raw = self.api_key.as_deref()?.trim().trim_matches(['"', '\'']);
        let stripped = raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer ")).unwrap_or(raw).trim();
        (!stripped.is_empty()).then_some(stripped)
    }

    /// Models that can be asked now. For LM Studio only loaded ones are listed,
    /// so choosing from this list never makes it load another.
    pub fn list_models(&self) -> Result<Vec<String>, String> {
        if let Some(loaded) = self.lm_studio_loaded()? {
            return Ok(loaded);
        }
        let mut request = self
            .client()?
            .get(format!("{}/models", self.base_url.trim_end_matches('/')));
        if let Some(key) = self.clean_api_key() {
            request = request.bearer_auth(key);
        }
        let response = request.send().map_err(|e| e.to_string())?;
        let value = Self::read_json_response(response)?;
        Ok(value["data"]
            .as_array()
            .ok_or("models response has no data array")?
            .iter()
            .filter_map(|m| m["id"].as_str().map(|id| id.strip_prefix("models/").unwrap_or(id).to_owned()))
            .collect())
    }

    /// LM Studio loads whatever it is asked for, so call this before a run.
    pub fn ensure_loaded(&self, model: &str) -> Result<(), String> {
        match self.lm_studio_loaded() {
            Ok(Some(loaded)) if !loaded.iter().any(|id| id == model) => Err(format!(
                "this model is not loaded in LM Studio; press Find models and choose {}",
                loaded.join(" or ")
            )),
            Err(error) if error.starts_with("no model is loaded") => Err(error),
            // An unreachable server is reported by the run itself.
            _ => Ok(()),
        }
    }

    /// The context the model was loaded with, when the server tells (LM Studio does).
    pub fn context_length(&self, model: &str) -> Option<usize> {
        // Asked before every request, so the answer is kept for a minute.
        type Seen = std::collections::HashMap<(String, String), (std::time::Instant, Option<usize>)>;
        static SEEN: std::sync::LazyLock<std::sync::Mutex<Seen>> = std::sync::LazyLock::new(Default::default);
        let key = (self.base_url.clone(), model.to_owned());
        if let Some((at, length)) = SEEN.lock().ok().and_then(|seen| seen.get(&key).copied())
            && at.elapsed().as_secs() < 60
        {
            return length;
        }
        let length = self.ask_context_length(model);
        if let Ok(mut seen) = SEEN.lock() {
            seen.insert(key, (std::time::Instant::now(), length));
        }
        length
    }

    fn ask_context_length(&self, model: &str) -> Option<usize> {
        let base = self.base_url.trim().trim_end_matches('/');
        let root = base.strip_suffix("/v1").filter(|_| self.is_local())?;
        let value = Self::read_json_response(self.client().ok()?.get(format!("{root}/api/v0/models")).send().ok()?).ok()?;
        let found = value["data"].as_array()?.iter().find(|m| m["id"] == model)?;
        found["loaded_context_length"].as_u64().map(|n| n as usize)
    }

    /// A model with little room cannot afford to think: the thinking fills the reply.
    pub fn small_context(&self, model: &str) -> bool {
        self.context_length(model).is_some_and(|n| n < 32_000)
    }

    /// `None` when the server is not LM Studio.
    fn lm_studio_loaded(&self) -> Result<Option<Vec<String>>, String> {
        let base = self.base_url.trim().trim_end_matches('/');
        let Some(root) = base.strip_suffix("/v1").filter(|_| self.is_local()) else { return Ok(None) };
        let mut request = self.client()?.get(format!("{root}/api/v0/models"));
        if let Some(key) = self.clean_api_key() {
            request = request.bearer_auth(key);
        }
        let response = request.send().map_err(|e| e.to_string())?;
        let Ok(value) = Self::read_json_response(response) else { return Ok(None) };
        let Some(models) = value["data"].as_array().filter(|m| m.iter().any(|m| m["state"].is_string())) else {
            return Ok(None);
        };
        let loaded: Vec<String> = models
            .iter()
            .filter(|m| m["state"] == "loaded" && m["type"] != "embeddings")
            .filter_map(|m| m["id"].as_str().map(str::to_owned))
            .collect();
        if loaded.is_empty() {
            return Err("no model is loaded in LM Studio; load one there first".into());
        }
        Ok(Some(loaded))
    }

    /// One answer to `user` under fixed `system` rules. Without `think` the
    /// model is asked to answer directly, which is several times faster.
    pub fn ask(&self, model: &str, system: &str, user: &str, temperature: f32, think: bool) -> Result<String, String> {
        let model = model.strip_prefix("models/").unwrap_or(model);
        let mut body = json!({"model":model,"max_tokens":8192,"temperature":temperature,"messages":[
            {"role":"system","content":system},{"role":"user","content":user}
        ]});
        if !think {
            body["reasoning_effort"] = "none".into();
            match self.complete(body.clone()) {
                // Some services reject the switch with 400 or 422; ask them without it.
                Err(error) if error.contains("400") || error.contains("422") => {
                    body.as_object_mut().ok_or("invalid request")?.remove("reasoning_effort");
                }
                answer => return answer,
            }
        }
        self.complete(body)
    }

    /// Multi-turn chat completion supporting OpenAI-compatible function calling (`tools`).
    pub fn chat(
        &self,
        model: &str,
        messages: &[serde_json::Value],
        tools: Option<&[serde_json::Value]>,
        temperature: f32,
    ) -> Result<ChatReply, String> {
        let model = model.strip_prefix("models/").unwrap_or(model);
        let mut body = json!({
            "model": model,
            "max_tokens": 8192,
            "temperature": temperature,
            "messages": messages,
        });
        if let Some(tools) = tools.filter(|t| !t.is_empty()) {
            body["tools"] = serde_json::Value::Array(tools.to_vec());
            body["tool_choice"] = "auto".into();
        }
        let quick = self.small_context(model);
        if quick {
            body["reasoning_effort"] = "none".into();
        }
        let value = match self.post_chat(body.clone()) {
            Err(error) if quick && (error.contains("400") || error.contains("422")) => {
                body.as_object_mut().ok_or("invalid request")?.remove("reasoning_effort");
                self.post_chat(body)?
            }
            other => other?,
        };
        let message = &value["choices"][0]["message"];
        if message.is_null() {
            return Err("provider returned no choices[0].message".into());
        }
        let content = message["content"].as_str().unwrap_or_default().to_owned();
        let reasoning = message["reasoning_content"]
            .as_str()
            .or_else(|| message["reasoning"].as_str())
            .unwrap_or_default()
            .to_owned();
        let tool_calls: Vec<ToolCall> = message["tool_calls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tc| {
                let id = tc["id"].as_str().unwrap_or("call_0").to_owned();
                let name = tc["function"]["name"].as_str()?.to_owned();
                let arguments = match &tc["function"]["arguments"] {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                Some(ToolCall { id, name, arguments })
            })
            .collect();
        Ok(ChatReply {
            content,
            reasoning,
            tool_calls,
            raw_message: message.clone(),
        })
    }

    fn complete(&self, body: serde_json::Value) -> Result<String, String> {
        let value = self.post_chat(body)?;
        extract_message_text(&value)
    }

    fn post_chat(&self, body: serde_json::Value) -> Result<serde_json::Value, String> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let client = self.client()?;
        let (mut attempt, mut timeouts) = (0u32, 0u32);
        loop {
            let mut request = client.post(&url).json(&body);
            if let Some(key) = self.clean_api_key() {
                request = request.bearer_auth(key);
            }
            let backoff = (1u64 << attempt.min(4)).min(16);
            let wait_secs = match request.send() {
                Ok(response) => {
                    let status = response.status().as_u16();
                    if !matches!(status, 429 | 500 | 502 | 503 | 504) || attempt >= 3 {
                        return Self::read_json_response(response);
                    }
                    response
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .map_or(backoff, |s| s.clamp(1, 30))
                }
                Err(e) => {
                    // A timed out request already cost minutes: repeat it only once.
                    timeouts += u32::from(e.is_timeout());
                    if attempt >= 3 || timeouts > 1 {
                        return Err(e.to_string());
                    }
                    backoff
                }
            };
            std::thread::sleep(std::time::Duration::from_secs(wait_secs));
            attempt += 1;
        }
    }
}

fn extract_message_text(value: &serde_json::Value) -> Result<String, String> {
    let choice = &value["choices"][0];
    let mut content = choice["message"]["content"].as_str().unwrap_or_default();
    // Cut off by the token limit: the last line is only partly there.
    if choice["finish_reason"] == "length" {
        content = content.rsplit_once('\n').map_or("", |(whole, _)| whole);
    }
    // Thinking cut off before its end: none of it is an answer.
    if content.trim().is_empty() || (content.contains("<think>") && !content.contains("</think>")) {
        return Err(EMPTY_REPLY.into());
    }
    Ok(content.to_owned())
}

pub fn store_api_key(account: &str, secret: &str) -> Result<(), String> {
    if account.trim().is_empty() || secret.is_empty() {
        return Err("account and token are required".into());
    }
    keyring::Entry::new(SERVICE, account)
        .map_err(|e| e.to_string())?
        .set_password(secret)
        .map_err(|e| e.to_string())
}

pub fn load_api_key(account: &str) -> Result<Option<String>, String> {
    match keyring::Entry::new(SERVICE, account)
        .map_err(|e| e.to_string())?
        .get_password()
    {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub fn delete_api_key(account: &str) -> Result<(), String> {
    match keyring::Entry::new(SERVICE, account)
        .map_err(|e| e.to_string())?
        .delete_credential()
    {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_default_is_lm_studio() {
        let provider = OpenAiProvider::local_lm_studio();
        assert_eq!(provider.base_url, "http://127.0.0.1:1234/v1");
        assert!(provider.api_key.is_none());
    }
    #[test]
    fn rejects_empty_credentials_before_keyring_call() {
        assert!(store_api_key("", "token").is_err());
        assert!(store_api_key("openrouter", "").is_err());
    }

    #[test]
    fn rejects_reasoning_when_content_is_empty() {
        let response =
            json!({"choices":[{"message":{"content":"", "reasoning_content":"Mira, Samir"}}]});
        let error = extract_message_text(&response).unwrap_err();
        assert!(error.contains("reasoning content is not a translation result"));
    }

    #[test]
    fn prefers_regular_content_over_reasoning() {
        let response = json!({"choices":[{"message":{"content":"answer", "reasoning_content":"private thought"}}]});
        assert_eq!(extract_message_text(&response).unwrap(), "answer");
    }

    #[test]
    fn retries_on_429_and_surfaces_api_error_body() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let n = hits_bg.fetch_add(1, Ordering::SeqCst);
                let resp = match n {
                    0 => "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 2\r\n\r\n{}".to_owned(),
                    1 => {
                        let body = r#"{"choices":[{"message":{"content":"أهلاً"}}]}"#;
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                    }
                    _ => {
                        let body = r#"{"error":{"message":"invalid model quota"}}"#;
                        format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                    }
                };
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let provider = OpenAiProvider { base_url: format!("http://{addr}/v1"), api_key: None };
        let ok = provider.ask("m", "sys", "hi", 0.0, true).unwrap();
        assert_eq!(ok, "أهلاً");
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        let err = provider.ask("m", "sys", "hi", 0.0, true).unwrap_err();
        assert!(err.contains("400") && err.contains("invalid model quota"), "got: {err}");
        server.join().unwrap();
    }
}
