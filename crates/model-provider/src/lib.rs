use serde_json::json;

const SERVICE: &str = "game-translation-lab";

#[derive(Clone, Debug)]
pub struct OpenAiProvider {
    pub base_url: String,
    pub api_key: Option<String>,
}

impl OpenAiProvider {
    pub fn local_lm_studio() -> Self {
        Self {
            base_url: "http://127.0.0.1:1234/v1".into(),
            api_key: None,
        }
    }

    fn client(&self) -> Result<reqwest::blocking::Client, String> {
        reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(180))
            .build()
            .map_err(|e| e.to_string())
    }

    pub fn list_models(&self) -> Result<Vec<String>, String> {
        let mut request = self
            .client()?
            .get(format!("{}/models", self.base_url.trim_end_matches('/')));
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        let value: serde_json::Value = request
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?
            .json()
            .map_err(|e| e.to_string())?;
        Ok(value["data"]
            .as_array()
            .ok_or("models response has no data array")?
            .iter()
            .filter_map(|m| m["id"].as_str().map(str::to_owned))
            .collect())
    }

    /// One answer to `user` under fixed `system` rules. Without `think` the
    /// model is asked to answer directly, which is several times faster.
    pub fn ask(&self, model: &str, system: &str, user: &str, temperature: f32, think: bool) -> Result<String, String> {
        let mut body = json!({"model":model,"max_tokens":8192,"temperature":temperature,"messages":[
            {"role":"system","content":system},{"role":"user","content":user}
        ]});
        if !think {
            body["reasoning_effort"] = "none".into();
            match self.complete(body.clone()) {
                // Some services reject the switch; ask them without it.
                Err(error) if error.contains("400") => {
                    body.as_object_mut().ok_or("invalid request")?.remove("reasoning_effort");
                }
                answer => return answer,
            }
        }
        self.complete(body)
    }

    fn complete(&self, body: serde_json::Value) -> Result<String, String> {
        let mut request = self.client()?.post(format!("{}/chat/completions", self.base_url.trim_end_matches('/')))
            .json(&body);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        let value: serde_json::Value = request
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?
            .json()
            .map_err(|e| e.to_string())?;
        extract_message_text(&value)
    }
}

fn extract_message_text(value: &serde_json::Value) -> Result<String, String> {
    let message = &value["choices"][0]["message"];
    message["content"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            "provider returned no message content; reasoning content is not a translation result"
                .into()
        })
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
}
