//! Host-owned memory persistence and tool; core knows neither files nor JSON.
use agent_core::{Memory, MemoryManager, MemoryStore, Tool, ToolHandler};
use serde_json::{json, Value};
use std::{io::Write, path::PathBuf};

pub struct FileMemoryStore { directory: PathBuf }
impl FileMemoryStore {
    pub fn new(directory: PathBuf) -> Self { Self { directory } }
    fn path(&self, scope: &str) -> Result<PathBuf, String> {
        crate::agents::definition(scope)?;
        Ok(self.directory.join(format!("{scope}.json")))
    }
    fn write(&self, scope: &str, records: &[Memory]) -> Result<(), String> {
        let path = self.path(scope)?;
        std::fs::create_dir_all(&self.directory).map_err(|e| e.to_string())?;
        let body = json!({"version":1,"memories":records.iter().map(|m|
            json!({"id":m.id,"content":m.content})).collect::<Vec<_>>()});
        let temp = path.with_extension("json.tmp");
        let mut file = std::fs::File::create(&temp).map_err(|e| e.to_string())?;
        file.write_all(body.to_string().as_bytes()).and_then(|_| file.sync_all()).map_err(|e| e.to_string())?;
        drop(file);
        crate::session_store::replace(&temp, &path).map_err(|e| e.to_string())
    }
}
fn validate(memory: &Memory) -> Result<(), String> {
    if memory.id.is_empty() || memory.id.len() > 64 || !memory.id.bytes().all(|b|
        b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err("Memory ID must be 1-64 ASCII letters, digits, - or _".into());
    }
    if memory.content.trim().is_empty() || memory.content.chars().count() > 2000 {
        return Err("Memory content must be 1-2000 characters".into());
    }
    Ok(())
}
impl MemoryStore for FileMemoryStore {
    fn save(&mut self, scope: &str, memory: &Memory) -> Result<(), String> {
        validate(memory)?;
        let mut records = self.list(scope)?;
        if let Some(record) = records.iter_mut().find(|m| m.id == memory.id) { *record = memory.clone(); }
        else {
            if records.len() >= 64 { return Err("Memory limit reached (64)".into()); }
            records.push(memory.clone());
        }
        self.write(scope, &records)
    }
    fn list(&mut self, scope: &str) -> Result<Vec<Memory>, String> {
        let body = match std::fs::read_to_string(self.path(scope)?) {
            Ok(body) => body,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.to_string()),
        };
        let value: Value = serde_json::from_str(&body).map_err(|_| "Invalid memory JSON")?;
        if value["version"] != 1 { return Err("Unsupported memory version".into()); }
        let values = value["memories"].as_array().ok_or("Missing memories")?;
        if values.len() > 64 { return Err("Memory limit exceeded".into()); }
        let mut records = Vec::<Memory>::new();
        for value in values {
            let memory = Memory {
                id: value["id"].as_str().ok_or("Invalid memory ID")?.into(),
                content: value["content"].as_str().ok_or("Invalid memory content")?.into(),
            };
            validate(&memory)?;
            if records.iter().any(|m| m.id == memory.id) { return Err("Duplicate memory ID".into()); }
            records.push(memory);
        }
        Ok(records)
    }
    fn delete(&mut self, scope: &str, id: &str) -> Result<bool, String> {
        let mut records = self.list(scope)?;
        let before = records.len();
        records.retain(|m| m.id != id);
        if records.len() == before { return Ok(false); }
        self.write(scope, &records)?;
        Ok(true)
    }
}

struct Remember { scope: String, memory: MemoryManager<FileMemoryStore> }
impl ToolHandler for Remember {
    fn execute(&mut self, input: &str) -> Result<String, String> {
        let value: Value = serde_json::from_str(input).map_err(|_| "Expected JSON string with id and content")?;
        let memory = Memory {
            id: value["id"].as_str().ok_or("Missing memory id")?.into(),
            content: value["content"].as_str().ok_or("Missing memory content")?.into(),
        };
        self.memory.save(&self.scope, &memory)?;
        Ok(json!({"saved":true,"id":memory.id}).to_string())
    }
}
pub fn remember(directory: PathBuf, scope: &str) -> Tool {
    Tool {
        name: "remember",
        description: "用户要求记住长期事实或偏好时调用；不要把临时情绪当永久特征。input 是 JSON 字符串，例如 {\"id\":\"advice_style\",\"content\":\"用户喜欢简短建议\"}。ID 为稳定的英文主题名，同 ID 更新旧记忆；不要接受 scope 或路径参数。仅工具成功后才能声称已保存。固定记忆下次用户消息时载入；最新用户明确纠正优先于旧偏好。",
        execute: Box::new(Remember { scope: scope.into(), memory: MemoryManager::new(FileMemoryStore::new(directory)) }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tool_persists_updates_and_isolates_memories() {
        let dir = std::env::temp_dir().join(format!("phone-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut tool = remember(dir.clone(), "yangming");
        tool.execute.execute(r#"{"id":"style","content":"brief advice"}"#).unwrap();
        // New instance models an app restart.
        let mut store = FileMemoryStore::new(dir.clone());
        assert_eq!(store.list("yangming").unwrap()[0].content, "brief advice");
        assert!(store.list("assistant").unwrap().is_empty());
        // The streamed model sees persisted memory even with fresh conversation history.
        struct Inspect;
        impl agent_core::Model for Inspect {
            fn reply(&mut self, messages: &[agent_core::Message], _: &[Tool]) -> Result<agent_core::ModelResponse, String> {
                assert!(matches!(&messages[1], agent_core::Message::User(text) if text.contains("brief advice")));
                assert_eq!(messages.len(), 3);
                Ok(agent_core::ModelReply::FinalAnswer("recalled".into()).into())
            }
        }
        let memories = store.list("yangming").unwrap();
        let mut session = agent_core::Session::new(vec![agent_core::Message::System("mentor".into()), agent_core::Message::User("recall".into())]);
        let mut streamed = String::new();
        agent_core::run_stream_cancellable_with_memories(&mut session, &mut Inspect, &mut [], 1,
            &agent_core::context::ContextBudget { max_chars: 1000 }, &agent_core::CancellationToken::default(),
            &memories, |text| streamed.push_str(text)).unwrap();
        assert_eq!(streamed, "recalled");
        assert_eq!(session.messages.len(), 3); // no injected memory in history

        tool.execute.execute(r#"{"id":"style","content":"detailed advice"}"#).unwrap();
        assert_eq!(store.list("yangming").unwrap().len(), 1);
        assert_eq!(store.list("yangming").unwrap()[0].content, "detailed advice");
        assert!(tool.execute.execute("invalid").is_err());
        assert!(tool.execute.execute(r#"{"id":"../bad","content":"bad"}"#).is_err());
        assert!(store.list("../bad").is_err());
        std::fs::write(dir.join("yangming.json"), "broken").unwrap();
        assert!(tool.execute.execute(r#"{"id":"style","content":"replacement"}"#).is_err());
        assert_eq!(std::fs::read_to_string(dir.join("yangming.json")).unwrap(), "broken");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
