//! HarmonyOS transport implementation; protocol conversion stays shared.
use agent_core::{context::{ContextBudget, ModelBudget}, Message, Model, ModelLimits, ModelResponse, SessionId, SessionManager, Tool};
use agent_openai_adapter as openai;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::{sync::{Mutex, OnceLock}, time::Duration};

struct CloudModel {
    client: Client,
    url: String,
    key: String,
    name: String,
    output_tokens: u64,
}

impl CloudModel {
    fn from_file(path: &str) -> Result<Self, String> {
        let body = std::fs::read_to_string(path).map_err(|_| "Model config missing from app private files")?;
        let config: Value = serde_json::from_str(&body).map_err(|_| "Invalid model config")?;
        let field = |name: &str| config[name].as_str().filter(|v| !v.is_empty())
            .map(str::to_owned).ok_or_else(|| format!("Missing model config field: {name}"));
        let url = field("url")?;
        if !url.starts_with("https://") || !url.ends_with("/chat/completions") {
            return Err("Model URL must use HTTPS and end with /chat/completions".into());
        }
        Ok(Self {
            client: Client::builder().timeout(Duration::from_secs(120))
                .redirect(reqwest::redirect::Policy::none()).build()
                .map_err(|_| "Cannot create model HTTP client")?,
            url, key: field("apiKey")?, name: field("model")?, output_tokens: 4096,
        })
    }
}

impl Model for CloudModel {
    fn limits(&self) -> Result<ModelLimits, String> {
        let base = self.url.strip_suffix("/chat/completions").ok_or("Invalid model URL")?;
        let response = self.client.get(format!("{base}/models")).bearer_auth(&self.key)
            .send().map_err(|_| "Model metadata network request failed")?;
        if !response.status().is_success() { return Err(format!("Model metadata HTTP {}", response.status())); }
        let body = response.text().map_err(|_| "Cannot read model metadata")?;
        openai::parse_model_limits(&body, &self.name)
    }

    fn estimate_prompt(&self, messages: &[Message], tools: &[Tool]) -> Result<Option<u64>, String> {
        openai::estimate_prompt(messages, tools).map(Some)
    }

    fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelResponse, String> {
        let body = openai::build_request_with_tools(&self.name, messages, tools)?;
        let mut body: Value = serde_json::from_str(&body).map_err(|_| "Invalid request JSON")?;
        body["max_tokens"] = self.output_tokens.into();
        let response = self.client.post(&self.url).bearer_auth(&self.key)
            .header("Content-Type", "application/json").body(body.to_string())
            .send().map_err(|_| "Model network request failed or timed out")?;
        if !response.status().is_success() { return Err(format!("Model HTTP {}", response.status())); }
        let body = response.text().map_err(|_| "Cannot read model response")?;
        openai::parse_response(&body)
    }
}

struct Chat {
    model: CloudModel,
    sessions: SessionManager,
    id: SessionId,
}

impl Chat {
    fn new(path: &str) -> Result<Self, String> {
        let mut model = CloudModel::from_file(path)?;
        let budget = ModelBudget::new(&model, 4096, 10)?;
        model.output_tokens = budget.output_tokens;
        let mut sessions = SessionManager::default();
        let id = sessions.create_session("你是一个简洁的中文助手。", Some(budget.input_limit))?;
        Ok(Self { model, sessions, id })
    }

    fn send(&mut self, input: &str) -> Result<String, String> {
        self.sessions.run(self.id, input, &mut self.model, &[], 4, &ContextBudget { max_chars: usize::MAX })?;
        match self.sessions.get_session(self.id).and_then(|s| s.messages.last()) {
            Some(Message::Assistant(text)) => Ok(text.clone()),
            _ => Err("No assistant reply".into()),
        }
    }
}

pub fn send(path: &str, input: &str) -> String {
    static CHAT: OnceLock<Mutex<Option<Chat>>> = OnceLock::new();
    let result = (|| {
        if input.trim().is_empty() { return Err("Message is empty".to_owned()); }
        let mut guard = CHAT.get_or_init(|| Mutex::new(None)).lock().map_err(|_| "Session lock failed")?;
        if guard.is_none() { *guard = Some(Chat::new(path)?); }
        guard.as_mut().ok_or("Session not initialized")?.send(input)
    })();
    match result {
        Ok(answer) => json!({"ok":true,"answer":answer}).to_string(),
        Err(error) => json!({"ok":false,"error":error}).to_string(),
    }
}
