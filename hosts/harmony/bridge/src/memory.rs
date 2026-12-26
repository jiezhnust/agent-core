//! Host-owned memory persistence and tool; core knows neither files nor JSON.
use agent_core::{Memory, MemoryChange, MemoryManager, MemoryStore, Tool, ToolHandler};
use serde_json::{json, Value};
use std::{io::Write, path::PathBuf};

pub struct FileMemoryStore { directory: PathBuf }
impl FileMemoryStore {
    pub fn new(directory: PathBuf) -> Self { Self { directory } }
    fn path(&self, scope: &str) -> Result<PathBuf, String> {
        crate::agents::definition(scope)?;
        Ok(self.directory.join(format!("{scope}.json")))
    }
    fn document(&self, scope: &str) -> Result<Value, String> {
        let body = match std::fs::read_to_string(self.path(scope)?) {
            Ok(body) => body,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({"version":2,"memories":[],"history":[]})),
            Err(e) => return Err(e.to_string()),
        };
        let value: Value = serde_json::from_str(&body).map_err(|_| "Invalid memory JSON")?;
        if value["version"] != 2 { return Err("Unsupported memory version".into()); }
        let records = value["memories"].as_array().ok_or("Missing memories")?;
        if records.len() > 64 { return Err("Memory limit exceeded".into()); }
        let mut ids = std::collections::HashSet::new();
        for m in records {
            let memory = Memory { id:m["id"].as_str().ok_or("Invalid memory ID")?.into(),
                content:m["content"].as_str().ok_or("Invalid memory content")?.into() };
            validate(&memory)?;
            if m["created_at_ms"].as_u64().is_none() || m["updated_at_ms"].as_u64().is_none() {
                return Err("Invalid memory timestamps".into());
            }
            if !ids.insert(memory.id) { return Err("Duplicate memory ID".into()); }
        }
        let history = value["history"].as_array().ok_or("Missing memory history")?;
        for m in history {
            if !m["memory_id"].is_string() || !(m["before"].is_null() || m["before"].is_string())
                || !(m["after"].is_null() || m["after"].is_string())
                || m["recorded_at_ms"].as_u64().is_none() {
                return Err("Invalid memory history".into());
            }
        }
        Ok(value)
    }
    fn write(&self, scope: &str, body: &Value) -> Result<(), String> {
        let path = self.path(scope)?;
        std::fs::create_dir_all(&self.directory).map_err(|e| e.to_string())?;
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
fn now_ms() -> Result<u64, String> {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "System clock unavailable".to_string())?.as_millis().try_into().map_err(|_| "Timestamp overflow".into())
}
fn record_change(body: &mut Value, id: &str, before: Value, after: Value, time: u64) {
    body["history"].as_array_mut().unwrap().push(json!({"memory_id":id,"before":before,"after":after,"recorded_at_ms":time}));
}
impl MemoryStore for FileMemoryStore {
    fn save(&mut self, scope: &str, memory: &Memory) -> Result<(), String> {
        validate(memory)?;
        let mut body = self.document(scope)?;
        let time = now_ms()?;
        let records = body["memories"].as_array_mut().unwrap();
        let before;
        if let Some(record) = records.iter_mut().find(|m| m["id"] == memory.id) {
            if record["content"] == memory.content { return Ok(()); }
            before = record["content"].clone();
            record["content"] = json!(memory.content);
            record["updated_at_ms"] = json!(time);
        } else {
            if records.len() >= 64 { return Err("Memory limit reached (64)".into()); }
            before = Value::Null;
            records.push(json!({"id":memory.id,"content":memory.content,"created_at_ms":time,"updated_at_ms":time}));
        }
        record_change(&mut body, &memory.id, before, json!(memory.content), time);
        self.write(scope, &body)
    }
    fn list(&mut self, scope: &str) -> Result<Vec<Memory>, String> {
        let body = self.document(scope)?;
        Ok(body["memories"].as_array().unwrap().iter().map(|m| Memory {
            id:m["id"].as_str().unwrap().into(),content:m["content"].as_str().unwrap().into() }).collect())
    }
    fn history(&mut self, scope: &str, id: &str) -> Result<Vec<MemoryChange>, String> {
        let body = self.document(scope)?;
        Ok(body["history"].as_array().unwrap().iter().filter(|m| m["memory_id"] == id).map(|m| MemoryChange {
            memory_id:id.into(),before:m["before"].as_str().map(str::to_owned),after:m["after"].as_str().map(str::to_owned),
            recorded_at_ms:m["recorded_at_ms"].as_u64().unwrap() }).collect())
    }
    fn delete(&mut self, scope: &str, id: &str) -> Result<bool, String> {
        let mut body = self.document(scope)?;
        let records = body["memories"].as_array_mut().unwrap();
        let Some(index) = records.iter().position(|m| m["id"] == id) else { return Ok(false); };
        let old = records.remove(index);
        record_change(&mut body, id, old["content"].clone(), Value::Null, now_ms()?);
        self.write(scope, &body)?;
        Ok(true)
    }
}
struct HistoryTool { scope: String, memory: MemoryManager<FileMemoryStore> }
impl ToolHandler for HistoryTool {
    fn execute(&mut self, input: &str) -> Result<String, String> {
        let value: Value = serde_json::from_str(input).map_err(|_| "Expected JSON object")?;
        let object = value.as_object().ok_or("Expected JSON object")?;
        if object.len() != 1 { return Err("memory_history accepts only id".into()); }
        let id = value["id"].as_str().ok_or("Missing memory id")?;
        let history = self.memory.history(&self.scope, id)?;
        if history.is_empty() { return Err("No history for this ID in this agent".into()); }
        Ok(json!({"id":id,"timestamp_format":"Unix milliseconds UTC","changes":history.iter().map(|m|
            json!({"before":m.before,"after":m.after,"recorded_at_ms":m.recorded_at_ms})).collect::<Vec<_>>()}).to_string())
    }
}
pub fn memory_history(directory: PathBuf, scope: &str) -> Tool {
    Tool { name:"memory_history",
        description:r#"Query previous values when the user asks about a past name, preference, or memory change. input is a JSON string: {"id":"user_name"}. Copy a real ID from pinned memory or tool results. Returns changes in save order, only for this agent. recorded time is not the time a fact became true. Never invent missing history."#,
        execute:Box::new(HistoryTool { scope:scope.into(),memory:MemoryManager::new(FileMemoryStore::new(directory)) }) }
}

enum Operation { Create, Update }
struct MemoryTool { scope: String, memory: MemoryManager<FileMemoryStore>, operation: Operation }
impl ToolHandler for MemoryTool {
    fn execute(&mut self, input: &str) -> Result<String, String> {
        let value: Value = serde_json::from_str(input).map_err(|_| "Expected JSON object in input string")?;
        let object = value.as_object().ok_or("Expected JSON object")?;
        let content = value["content"].as_str().ok_or("Missing memory content")?;
        let records = self.memory.list(&self.scope)?;
        let id = match self.operation {
            Operation::Create => {
                if object.len() != 1 { return Err("create_memory accepts only content; IDs are generated by the host".into()); }
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_| "System clock unavailable")?.as_nanos();
                loop {
                    let candidate = format!("mem_{timestamp:x}_{:x}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
                    if !records.iter().any(|m| m.id == candidate) { break candidate; }
                }
            }
            Operation::Update => {
                if object.len() != 2 || !object.contains_key("id") { return Err("update_memory requires only id and content".into()); }
                let id = value["id"].as_str().ok_or("Missing memory id")?;
                if !records.iter().any(|m| m.id == id) {
                    return Err("Memory ID not found in this agent; update did not create a record".into());
                }
                id.into()
            }
        };
        let memory = Memory { id, content: content.into() };
        let id = match self.operation {
            Operation::Create => self.memory.create(&self.scope, &memory)?,
            Operation::Update => {
                self.memory.save(&self.scope, &memory)?;
                memory.id
            }
        };
        Ok(json!({"saved":true,"id":id}).to_string())
    }
}
pub fn create_memory(directory: PathBuf, scope: &str) -> Tool {
    Tool {
        name: "create_memory",
        description: "用户要求保存全新的长期事实或偏好时使用。先检查固定记忆参考：同一事实已有记录时应使用 update_memory，不要重复创建。input 是 JSON 字符串，例如 {\"content\":\"用户喜欢简短建议\"}。不要传 id、scope 或路径；宿主生成并返回 ID。不要把临时情绪当永久特征，仅工具成功后声称已保存。新记忆下次用户消息时载入。",
        execute: Box::new(MemoryTool { scope: scope.into(), memory: MemoryManager::new(FileMemoryStore::new(directory)), operation: Operation::Create }),
    }
}
pub fn update_memory(directory: PathBuf, scope: &str) -> Tool {
    Tool {
        name: "update_memory",
        description: "用户纠正已有事实或偏好时使用。必须复制固定记忆参考或本轮工具结果中的真实 ID。input 是 JSON 字符串，例如 {\"id\":\"user_name\",\"content\":\"用户名叫新名字\"}。不要猜 ID，不要传 scope 或路径；不存在的 ID 会失败且不会创建记录。保持 ID，只更新内容；最新用户明确纠正优先，工具成功后才能声称已更新。",
        execute: Box::new(MemoryTool { scope: scope.into(), memory: MemoryManager::new(FileMemoryStore::new(directory)), operation: Operation::Update }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tool_persists_updates_and_isolates_memories() {
        let dir = std::env::temp_dir().join(format!("phone-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut create = create_memory(dir.clone(), "yangming");
        let result: Value = serde_json::from_str(&create.execute.execute(r#"{"content":"brief advice"}"#).unwrap()).unwrap();
        let id = result["id"].as_str().unwrap().to_owned();
        let mut tool = update_memory(dir.clone(), "yangming");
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

        tool.execute.execute(&json!({"id":id,"content":"detailed advice"}).to_string()).unwrap();
        assert_eq!(store.list("yangming").unwrap().len(), 1);
        assert_eq!(store.list("yangming").unwrap()[0].content, "detailed advice");
        assert!(tool.execute.execute("invalid").is_err());
        assert!(tool.execute.execute(r#"{"id":"unknown","content":"bad"}"#).is_err());
        assert_eq!(store.list("yangming").unwrap().len(), 1);
        assert!(create.execute.execute(r#"{"id":"invented","content":"bad"}"#).is_err());
        let mut other = update_memory(dir.clone(), "assistant");
        assert!(other.execute.execute(&json!({"id":id,"content":"bad"}).to_string()).is_err());
        assert!(store.list("assistant").unwrap().is_empty());
        // Existing IDs from version-1 files remain valid update targets.
        store.save("yangming", &Memory { id:"user_name".into(), content:"old name".into() }).unwrap();
        tool.execute.execute(r#"{"id":"user_name","content":"new name"}"#).unwrap();
        assert_eq!(store.list("yangming").unwrap().iter().find(|m| m.id == "user_name").unwrap().content, "new name");
        assert!(tool.execute.execute(r#"{"id":"../bad","content":"bad"}"#).is_err());
        assert!(store.list("../bad").is_err());
        std::fs::write(dir.join("yangming.json"), "broken").unwrap();
        assert!(tool.execute.execute(r#"{"id":"style","content":"replacement"}"#).is_err());
        assert_eq!(std::fs::read_to_string(dir.join("yangming.json")).unwrap(), "broken");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    #[test]
    fn history_survives_restart_update_and_delete_and_is_scoped() {
        let dir = std::env::temp_dir().join(format!("memory-history-{}",std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = FileMemoryStore::new(dir.clone());
        let mut memory = Memory { id:"user_name".into(), content:"My name is Zhang".into() };
        store.save("yangming", &memory).unwrap();
        let first = store.document("yangming").unwrap();
        let created = first["memories"][0]["created_at_ms"].as_u64().unwrap();
        assert!(created > 0);
        memory.content = "My name is Li".into();
        store.save("yangming", &memory).unwrap();
        store.save("yangming", &memory).unwrap(); // no-op is not a change
        let mut restarted = FileMemoryStore::new(dir.clone());
        let doc = restarted.document("yangming").unwrap();
        assert_eq!(doc["memories"][0]["created_at_ms"], created);
        assert!(doc["memories"][0]["updated_at_ms"].as_u64().unwrap() >= created);
        let events = restarted.history("yangming", "user_name").unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].before, None);
        assert_eq!(events[1].before.as_deref(), Some("My name is Zhang"));
        assert_eq!(events[1].after.as_deref(), Some("My name is Li"));
        let mut tool = memory_history(dir.clone(), "yangming");
        let output = tool.execute.execute(r#"{"id":"user_name"}"#).unwrap();
        let value:Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["changes"][1]["before"], "My name is Zhang");
        assert!(memory_history(dir.clone(),"assistant").execute.execute(r#"{"id":"user_name"}"#).is_err());
        assert!(tool.execute.execute(r#"{"id":"user_name","scope":"assistant"}"#).is_err());
        assert!(tool.execute.execute(r#"{"id":"missing"}"#).is_err());
        assert!(restarted.delete("yangming","user_name").unwrap());
        let events = restarted.history("yangming","user_name").unwrap();
        assert_eq!(events.len(),3);
        assert_eq!(events[2].before.as_deref(),Some("My name is Li"));
        assert_eq!(events[2].after,None);
        assert!(restarted.list("yangming").unwrap().is_empty());
        // Malformed history must not be silently discarded during a write.
        let path = dir.join("yangming.json");
        let mut doc:Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        doc["history"] = json!("broken");
        std::fs::write(&path,doc.to_string()).unwrap();
        assert!(restarted.save("yangming",&memory).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(),doc.to_string());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
