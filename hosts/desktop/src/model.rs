//! 桌面模型接入：HTTP 传输与共享协议转换。
use agent_core::{Message, Model, ModelResponse, Tool};
use agent_openai_adapter as openai;
use reqwest::blocking::Client;
use std::time::Duration;

pub struct HttpModel {
    client: Client,
    url: String,
    api_key: String,
    model: String,
    output_tokens: u64,
}

impl Model for HttpModel {
    fn estimate_prompt(&self, messages: &[Message], tools: &[Tool]) -> Result<Option<u64>, String> {
        openai::estimate_prompt(messages, tools).map(Some)
    }

    fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelResponse, String> {
        let body = openai::build_request_with_tools(&self.model, messages, tools)?;
        let mut body: serde_json::Value = serde_json::from_str(&body).map_err(|_| "Invalid request JSON")?;
        body["max_tokens"] = self.output_tokens.into();
        let body = body.to_string();
        let response = self.client.post(&self.url)
            .bearer_auth(&self.api_key)
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .map_err(|_| "Model HTTP request failed or timed out".to_owned())?;
        if !response.status().is_success() {
            // 不输出响应体或请求头，避免服务端回显凭据。
            return Err(format!("Model HTTP status: {}", response.status()));
        }
        let body = response.text().map_err(|_| "Failed to read model response".to_owned())?;
        openai::parse_response(&body)
    }
}

impl HttpModel {
    pub fn new(url: String, api_key: String, model: String) -> Result<Self, String> {
        Ok(Self {
            client: Client::builder()
                .timeout(Duration::from_secs(120))
                .redirect(reqwest::redirect::Policy::none())
                .build().map_err(|_| "Failed to create HTTP client".to_owned())?,
            url, api_key, model, output_tokens: 4096,
        })
    }

    pub fn limits(&self) -> Result<agent_core::ModelLimits, String> {
        let base = self.url.strip_suffix("/chat/completions")
            .ok_or("MODEL_API_URL must end with /chat/completions for metadata discovery")?;
        let response = self.client.get(format!("{base}/models"))
            .bearer_auth(&self.api_key).send().map_err(|_| "Model metadata request failed")?;
        if !response.status().is_success() {
            return Err(format!("Model metadata HTTP status: {}", response.status()));
        }
        let body = response.text().map_err(|_| "Failed to read model metadata")?;
        openai::parse_model_limits(&body, &self.model)
    }

    pub fn set_output_tokens(&mut self, tokens: u64) { self.output_tokens = tokens; }
}

