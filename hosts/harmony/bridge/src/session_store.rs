//! Phone-private JSON storage; no filesystem or JSON dependency is added to core.
use agent_core::{Message, Session, SessionStore};
use serde_json::{json, Value};
use std::{path::{Path, PathBuf}, io::Write};

pub struct FileSessionStore { directory: PathBuf }
impl FileSessionStore {
    pub fn new(directory: impl Into<PathBuf>) -> Self { Self { directory:directory.into() } }
    fn path(&self, key: &str) -> Result<PathBuf, String> {
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err("Invalid session storage key".into());
        }
        Ok(self.directory.join(format!("{key}.json")))
    }
}
fn encode(message: &Message) -> Value {
    match message {
        Message::System(text) => json!({"role":"system","text":text}),
        Message::User(text) => json!({"role":"user","text":text}),
        Message::Assistant(text) => json!({"role":"assistant","text":text}),
        Message::ToolCall { id,name,arguments } => json!({"role":"call","id":id,"name":name,"arguments":arguments}),
        Message::ToolResult { id,name,result } => match result {
            Ok(text) => json!({"role":"result","id":id,"name":name,"ok":true,"text":text}),
            Err(text) => json!({"role":"result","id":id,"name":name,"ok":false,"text":text}),
        },
    }
}
fn decode(value: &Value) -> Result<Message, String> {
    let field = |key: &str| value[key].as_str().map(str::to_owned).ok_or_else(|| format!("Invalid stored {key}"));
    Ok(match field("role")?.as_str() {
        "system" => Message::System(field("text")?),
        "user" => Message::User(field("text")?),
        "assistant" => Message::Assistant(field("text")?),
        "call" => Message::ToolCall { id:field("id")?, name:field("name")?, arguments:field("arguments")? },
        "result" => Message::ToolResult { id:field("id")?, name:field("name")?,
            result:if value["ok"].as_bool().ok_or("Invalid stored result status")? { Ok(field("text")?) } else { Err(field("text")?) } },
        _ => return Err("Unknown stored message role".into()),
    })
}
#[cfg(not(windows))]
pub(crate) fn replace(source: &Path, target: &Path) -> std::io::Result<()> { std::fs::rename(source, target) }
#[cfg(windows)]
pub(crate) fn replace(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name="kernel32")]
    extern "system" { fn MoveFileExW(from: *const u16, to: *const u16, flags:u32) -> i32; }
    let from: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    if unsafe { MoveFileExW(from.as_ptr(),to.as_ptr(), 1 | 8) } == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}
impl SessionStore for FileSessionStore {
    fn save(&mut self, key: &str, session: &Session) -> Result<(), String> {
        let path = self.path(key)?;
        std::fs::create_dir_all(&self.directory).map_err(|e| e.to_string())?;
        let temporary = path.with_extension("json.tmp");
        let compaction = session.compaction.as_ref().map(|c| json!({"summary":c.summary,"covered":c.covered}));
        let body = json!({"version":1,"messages":session.messages.iter().map(encode).collect::<Vec<_>>(),"compaction":compaction});
        let mut file = std::fs::File::create(&temporary).map_err(|e| e.to_string())?;
        file.write_all(body.to_string().as_bytes()).and_then(|_| file.sync_all()).map_err(|e| e.to_string())?;
        drop(file);
        replace(&temporary, &path).map_err(|e| e.to_string())
    }
    fn load(&mut self, key: &str) -> Result<Option<Session>, String> {
        let body = match std::fs::read_to_string(self.path(key)?) {
            Ok(body) => body,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let value: Value = serde_json::from_str(&body).map_err(|_| "Invalid session JSON")?;
        if value["version"] != 1 { return Err("Unsupported session version".into()); }
        let messages = value["messages"].as_array().ok_or("Missing session messages")?
            .iter().map(decode).collect::<Result<Vec<_>,_>>()?;
        let mut session = Session::new(messages);
        if let Some(value) = value.get("compaction").filter(|v| !v.is_null()) {
            let covered = value["covered"].as_u64().ok_or("Invalid compaction cutoff")?;
            let compact = agent_core::context::Compaction {
                summary:value["summary"].as_str().ok_or("Invalid summary")?.into(),
                covered:usize::try_from(covered).map_err(|_| "Invalid compaction cutoff")?,
            };
            agent_core::context::validate_compaction(&session.messages, &compact)?;
            session.compaction = Some(compact);
        }
        Ok(Some(session))
    }
}

pub fn history(config_path: &str, agent: &str) -> Result<String, String> {
    crate::agents::definition(agent)?;
    let directory = Path::new(config_path).parent().ok_or("Invalid config path")?.join("sessions");
    let session = FileSessionStore::new(directory).load(agent)?;
    let messages: Vec<Value> = session.iter().flat_map(|s| &s.messages).filter_map(|m| match m {
        Message::User(text) => Some(json!({"user":true,"text":text})),
        Message::Assistant(text) => Some(json!({"user":false,"text":text})),
        _ => None,
    }).collect();
    Ok(json!({"ok":true,"messages":messages}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let directory = std::env::temp_dir().join(format!("agent-store-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            std::fs::create_dir_all(&directory).unwrap();
            Self(directory)
        }
    }
    impl Drop for Directory { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    #[test]
    fn round_trip_preserves_all_messages_and_replaces_previous_file() {
        let directory = Directory::new();
        let mut store = FileSessionStore::new(&directory.0);
        assert!(store.load("yangming").unwrap().is_none());
        let mut session = Session::new(vec![Message::System("规则".into()), Message::User("你好\n\"引用\"".into()),
            Message::ToolCall { id:"a".into(),name:"read".into(),arguments:"x".into() },
            Message::ToolResult { id:"a".into(),name:"read".into(),result:Ok("result".into()) },
            Message::ToolCall { id:"b".into(),name:"read".into(),arguments:"y".into() },
            Message::ToolResult { id:"b".into(),name:"read".into(),result:Err("failed".into()) },
            Message::Assistant("回答".into())]);
        store.save("yangming", &session).unwrap();
        assert_eq!(store.load("yangming").unwrap().unwrap().messages, session.messages);
        session.messages.push(Message::User("next".into()));
        session.compaction = Some(agent_core::context::Compaction { summary:"Earlier conversation".into(), covered:session.messages.len()-1 });
        store.save("yangming", &session).unwrap();
        assert_eq!(store.load("yangming").unwrap().unwrap().compaction, session.compaction);
        assert_eq!(store.load("yangming").unwrap().unwrap().messages, session.messages);
        assert!(!directory.0.join("yangming.json.tmp").exists());
    }
    #[test]
    fn restores_manager_and_history_without_cross_agent_leakage() {
        let directory = Directory::new();
        let path = directory.0.join("model.local.json");
        let store_path = directory.0.join("sessions");
        let mut store = FileSessionStore::new(&store_path);
        store.save("yangming", &Session::new(vec![Message::System("mentor".into()),Message::User("YM7319".into()),Message::Assistant("记住了".into())])).unwrap();
        let mut manager = agent_core::SessionManager::with_store(FileSessionStore::new(&store_path));
        let id = manager.restore_session("yangming", Some(1000)).unwrap().unwrap();
        assert_eq!(manager.get_session(id).unwrap().messages.len(),3);
        assert!(manager.restore_session("assistant", None).unwrap().is_none());
        let restored: Value = serde_json::from_str(&history(path.to_str().unwrap(), "yangming").unwrap()).unwrap();
        assert_eq!(restored["messages"].as_array().unwrap().len(), 2);
        assert_eq!(restored["messages"][0]["text"], "YM7319");
        let empty: Value = serde_json::from_str(&history(path.to_str().unwrap(), "assistant").unwrap()).unwrap();
        assert_eq!(empty["messages"],json!([]));
    }
    #[test]
    fn corrupt_records_and_unsafe_keys_fail_without_overwriting_files() {
        let directory = Directory::new();
        let mut store = FileSessionStore::new(&directory.0);
        for body in ["{", r#"{"version":2,"messages":[]}"#, r#"{"version":1,"messages":[{"role":"user"}]}"#] {
            std::fs::write(directory.0.join("yangming.json"),body).unwrap();
            assert!(store.load("yangming").is_err());
            assert_eq!(std::fs::read_to_string(directory.0.join("yangming.json")).unwrap(), body);
        }
        for key in ["../escape", "", "C:/escape", "a/b"] {
            assert!(store.load(key).is_err());
            assert!(store.save(key,&Session::default()).is_err());
        }
    }
}
