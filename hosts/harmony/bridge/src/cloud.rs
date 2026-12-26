//! HarmonyOS configuration and session ownership; HTTP/SSE transport is shared.
use agent_core::{context::{ContextBudget, ModelBudget}, CancellationToken, Message, SessionId, SessionManager};
use agent_model_http::HttpModel;
use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};

fn model_from_file(path: &str) -> Result<HttpModel, String> {
    let body = std::fs::read_to_string(path).map_err(|_| "Model config missing from app private files")?;
    let config: Value = serde_json::from_str(&body).map_err(|_| "Invalid model config")?;
    let field = |name: &str| config[name].as_str().filter(|v| !v.is_empty())
        .map(str::to_owned).ok_or_else(|| format!("Missing model config field: {name}"));
    let url = field("url")?;
    if !url.starts_with("https://") || !url.ends_with("/chat/completions") {
        return Err("Model URL must use HTTPS and end with /chat/completions".into());
    }
    HttpModel::new(url, field("apiKey")?, field("model")?)
}

struct Chat {
    model: HttpModel,
    sessions: SessionManager,
    id: SessionId,
    memory_directory: std::path::PathBuf,
    agent: String,
}

impl Chat {
    fn new(path: &str, agent: &str, cancel: &CancellationToken) -> Result<Self, String> {
        let mut model = model_from_file(path)?;
        let budget = ModelBudget::new_cancellable(&model, 4096, 10, cancel)?;
        model.set_output_tokens(budget.output_tokens);
        let directory = std::path::Path::new(path).parent().ok_or("Invalid config path")?.join("sessions");
        let mut sessions = SessionManager::with_store(crate::session_store::FileSessionStore::new(directory));
        let definition = crate::agents::definition(agent)?;
        let id = match sessions.restore_session(agent, Some(budget.input_limit))? {
            Some(id) => id,
            None => sessions.create_session_with_key(agent, definition["instructions"].as_str().ok_or("Missing instructions")?, Some(budget.input_limit))?,
        };
        Ok(Self { model, sessions, id,
            memory_directory: std::path::Path::new(path).parent().ok_or("Invalid config path")?.join("memories"), agent: agent.into() })
    }

    fn send(&mut self, input: &str, cancel: &CancellationToken, on_text: &mut dyn FnMut(&str)) -> Result<String, String> {
        let mut memory = agent_core::MemoryManager::new(crate::memory::FileMemoryStore::new(self.memory_directory.clone()));
        let memories = memory.list(&self.agent)?;
        let mut tools = [crate::tools::get_current_time(), crate::memory::create_memory(self.memory_directory.clone(), &self.agent),
            crate::memory::update_memory(self.memory_directory.clone(), &self.agent),
            crate::memory::memory_history(self.memory_directory.clone(), &self.agent)];
        self.sessions.run_stream_cancellable_with_memories(self.id, input, &mut self.model, &mut tools, 4,
            &ContextBudget { max_chars: usize::MAX }, cancel, &memories, on_text)?;
        match self.sessions.get_session(self.id).and_then(|s| s.messages.last()) {
            Some(Message::Assistant(text)) => Ok(text.clone()),
            _ => Err("No assistant reply".into()),
        }
    }
}

pub fn send(path: &str, agent: &str, input: &str, cancel: &CancellationToken, on_text: &mut dyn FnMut(&str)) -> String {
    if let Some(result) = crate::service::request(path, agent, Some(input), cancel) {
        return match result {
            Ok(body) => {
                if let Ok(value) = serde_json::from_str::<Value>(&body) {
                    if let Some(answer) = value["answer"].as_str() { on_text(answer); }
                }
                body
            }
            Err(error) => json!({"ok":false,"cancelled":error == agent_core::CANCELLED,"error":error}).to_string(),
        };
    }
    static CHAT: OnceLock<Mutex<std::collections::BTreeMap<String, Chat>>> = OnceLock::new();
    let result = (|| {
        cancel.check()?;
        if input.trim().is_empty() { return Err("Message is empty".to_owned()); }
        let mut guard = CHAT.get_or_init(|| Mutex::new(std::collections::BTreeMap::new())).lock().map_err(|_| "Session lock failed")?;
        crate::agents::definition(agent)?;
        if !guard.contains_key(agent) { guard.insert(agent.to_owned(), Chat::new(path, agent, cancel)?); }
        let chat = guard.get_mut(agent).ok_or("Session not initialized")?;
        let result = chat.send(input, cancel, on_text);
        #[cfg(debug_assertions)]
        if let Some(session) = chat.sessions.get_session(chat.id) {
            let start = session.messages.iter().rposition(|m| matches!(m, Message::User(_))).unwrap_or(0);
            let events: Vec<Value> = session.messages[start..].iter().filter_map(|message| match message {
                Message::ToolCall { id, name, .. } => Some(json!({"event":"call", "id":id, "name":name})),
                Message::ToolResult { id, result, .. } => Some(json!({"event":"result", "id":id, "ok":result.is_ok()})),
                Message::Assistant(_) => Some(json!({"event":"answer"})),
                _ => None,
            }).collect();
            if let Some(directory) = std::path::Path::new(path).parent() {
                let _ = std::fs::write(directory.join("last-run-diagnostics.json"), json!({"ok":result.is_ok(),"events":events}).to_string());
            }
        }
        result
    })();
    match result {
        Ok(answer) => json!({"ok":true,"answer":answer}).to_string(),
        Err(error) => json!({"ok":false,"cancelled": error == agent_core::CANCELLED,"error":error}).to_string(),
    }
}
