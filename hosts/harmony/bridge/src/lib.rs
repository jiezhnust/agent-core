//! First native integration check: execute the real core with a local test model.
use agent_core::{context::ContextBudget, Message, Model, ModelReply, ModelResponse, SessionManager, Tool};
use std::ffi::{c_char, c_void, CString};
mod cloud;
mod service;
mod agents;
mod session_store;
mod tools;
mod memory;

/// The caller owns this one-shot handle until its worker and callbacks finish.
#[no_mangle]
pub extern "C" fn agent_cancel_new() -> *mut agent_core::CancellationToken {
    Box::into_raw(Box::new(agent_core::CancellationToken::default()))
}

/// # Safety
/// Handle must be null or live; it may be signalled from another thread.
#[no_mangle]
pub unsafe extern "C" fn agent_cancel(handle: *const agent_core::CancellationToken) {
    if let Some(cancel) = handle.as_ref() { cancel.cancel(); }
}

/// # Safety
/// Free a live handle once, after all uses (including worker reads) finish.
#[no_mangle]
pub unsafe extern "C" fn agent_cancel_free(handle: *mut agent_core::CancellationToken) {
    if !handle.is_null() { drop(Box::from_raw(handle)); }
}

/// # Safety
/// Both inputs must be valid NUL-terminated UTF-8 strings for this call.
/// Returns owned JSON; release with agent_string_free.
#[no_mangle]
pub unsafe extern "C" fn agent_chat(path: *const c_char, input: *const c_char) -> *mut c_char {
    agent_chat_stream(path, input, None, std::ptr::null_mut())
}

/// # Safety
/// Inputs must be valid NUL-terminated UTF-8. The optional callback and context
/// must remain valid until this call returns. Each borrowed UTF-8 chunk is valid
/// only during the callback; its byte length is explicit (text may contain NUL).
/// The callback runs synchronously on the calling worker, and must not throw.
/// Returns owned JSON; release with agent_string_free.
#[no_mangle]
pub unsafe extern "C" fn agent_chat_stream(
    path: *const c_char, input: *const c_char,
    on_text: Option<extern "C" fn(*const u8, usize, *mut c_void)>, context: *mut c_void,
) -> *mut c_char {
    agent_chat_stream_cancellable(path, input, on_text, context, std::ptr::null())
}

/// # Safety
/// Same requirements as agent_chat_stream; cancel is null or a live handle
/// returned by agent_cancel_new, kept alive until this call returns.
#[no_mangle]
pub unsafe extern "C" fn agent_chat_stream_cancellable(
    path: *const c_char, input: *const c_char,
    on_text: Option<extern "C" fn(*const u8, usize, *mut c_void)>, context: *mut c_void,
    cancel: *const agent_core::CancellationToken,
) -> *mut c_char {
    agent_chat_agent_stream_cancellable(path, input, b"assistant\0".as_ptr().cast(), on_text, context, cancel)
}

/// # Safety
/// Same requirements as agent_chat_stream_cancellable; agent is a UTF-8 C string.
#[no_mangle]
pub unsafe extern "C" fn agent_chat_agent_stream_cancellable(
    path: *const c_char, input: *const c_char, agent: *const c_char,
    on_text: Option<extern "C" fn(*const u8, usize, *mut c_void)>, context: *mut c_void,
    cancel: *const agent_core::CancellationToken,
) -> *mut c_char {
    let result = std::panic::catch_unwind(|| {
        if path.is_null() || input.is_null() || agent.is_null() { return "{\"ok\":false,\"error\":\"Null input\"}".into(); }
        let path = std::ffi::CStr::from_ptr(path).to_str();
        let input = std::ffi::CStr::from_ptr(input).to_str();
        let agent = std::ffi::CStr::from_ptr(agent).to_str();
        match (path, input, agent) {
            (Ok(path), Ok(input), Ok(agent)) => cloud::send(path, agent, input,
                &cancel.as_ref().cloned().unwrap_or_default(), &mut |text| {
                if let Some(callback) = on_text { callback(text.as_ptr(), text.len(), context); }
            }),
            _ => "{\"ok\":false,\"error\":\"Invalid UTF-8\"}".into(),
        }
    }).unwrap_or_else(|_| "{\"ok\":false,\"error\":\"Rust bridge panicked\"}".into());
    CString::new(result).expect("JSON escapes NUL").into_raw()
}

#[no_mangle]
pub extern "C" fn agent_list() -> *mut c_char {
    CString::new(agents::list().unwrap_or_else(|_| "[]".into())).expect("JSON escapes NUL").into_raw()
}

/// # Safety
/// Both inputs must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn agent_history(path: *const c_char, agent: *const c_char) -> *mut c_char {
    let result = (|| {
        if path.is_null() || agent.is_null() { return Err("Null input".to_owned()); }
        let path = std::ffi::CStr::from_ptr(path).to_str().map_err(|_| "Invalid path")?;
        let agent = std::ffi::CStr::from_ptr(agent).to_str().map_err(|_| "Invalid agent")?;
        if let Some(result) = service::request(path, agent, None, &agent_core::CancellationToken::default()) { return result; }
        session_store::history(path, agent)
    })();
    CString::new(result.unwrap_or_else(|error| serde_json::json!({"ok":false,"error":error}).to_string())).expect("JSON escapes NUL").into_raw()
}

/// Read-only memory view. Inputs must be valid UTF-8 C strings.
#[no_mangle]
pub unsafe extern "C" fn agent_memories(path: *const c_char, agent: *const c_char) -> *mut c_char {
    let result = (|| {
        if path.is_null() || agent.is_null() { return Err("Null input".to_owned()); }
        let path = std::ffi::CStr::from_ptr(path).to_str().map_err(|_| "Invalid path")?;
        let agent = std::ffi::CStr::from_ptr(agent).to_str().map_err(|_| "Invalid agent")?;
        let directory = std::path::Path::new(path).parent().ok_or("Invalid config path")?.join("memories");
        let mut manager = agent_core::MemoryManager::new(memory::FileMemoryStore::new(directory));
        let records = manager.list(agent)?;
        Ok(serde_json::json!({"ok":true,"memories":records.iter().map(|m|
            serde_json::json!({"id":m.id,"content":m.content})).collect::<Vec<_>>()}).to_string())
    })();
    CString::new(result.unwrap_or_else(|error| serde_json::json!({"ok":false,"error":error}).to_string()))
        .expect("JSON escapes NUL").into_raw()
}

/// Read-only memory change history. All inputs must be valid UTF-8 C strings.
#[no_mangle]
pub unsafe extern "C" fn agent_memory_history(path: *const c_char, agent: *const c_char, id: *const c_char) -> *mut c_char {
    let result = (|| {
        if path.is_null() || agent.is_null() || id.is_null() { return Err("Null input".to_owned()); }
        let path = std::ffi::CStr::from_ptr(path).to_str().map_err(|_| "Invalid path")?;
        let agent = std::ffi::CStr::from_ptr(agent).to_str().map_err(|_| "Invalid agent")?;
        let id = std::ffi::CStr::from_ptr(id).to_str().map_err(|_| "Invalid memory ID")?;
        let directory = std::path::Path::new(path).parent().ok_or("Invalid config path")?.join("memories");
        let mut manager = agent_core::MemoryManager::new(memory::FileMemoryStore::new(directory));
        let changes = manager.history(agent, id)?;
        Ok(serde_json::json!({"ok":true,"changes":changes.iter().map(|m|
            serde_json::json!({"before":m.before,"after":m.after,"recorded_at_ms":m.recorded_at_ms})).collect::<Vec<_>>()}).to_string())
    })();
    CString::new(result.unwrap_or_else(|error| serde_json::json!({"ok":false,"error":error}).to_string()))
        .expect("JSON escapes NUL").into_raw()
}

struct TestModel;
impl Model for TestModel {
    fn reply(&mut self, messages: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
        let users = messages.iter().filter(|message| matches!(message, Message::User(_))).count();
        Ok(ModelReply::FinalAnswer(format!("Rust core OK: {users} user messages")).into())
    }
}

fn check_core() -> Result<String, String> {
    let mut sessions = SessionManager::default();
    let id = sessions.create_session("Native bridge test", None)?;
    let budget = ContextBudget { max_chars: 4096 };
    for input in ["first", "second"] {
        sessions.run(id, input, &mut TestModel, &mut [], 1, &budget)?;
    }
    match sessions.get_session(id).and_then(|session| session.messages.last()) {
        Some(Message::Assistant(text)) => Ok(text.clone()),
        _ => Err("No assistant reply".into()),
    }
}

/// Owned UTF-8 string; release it with agent_string_free.
#[no_mangle]
pub extern "C" fn agent_check_core() -> *mut c_char {
    let result = std::panic::catch_unwind(check_core)
        .unwrap_or_else(|_| Err("Rust bridge panicked".into()))
        .unwrap_or_else(|error| format!("ERROR: {error}"));
    CString::new(result).expect("Bridge status contains no NUL").into_raw()
}

/// # Safety
/// `text` must be null or a live pointer returned by agent_check_core, freed once.
#[no_mangle]
pub unsafe extern "C" fn agent_string_free(text: *mut c_char) {
    if !text.is_null() { drop(CString::from_raw(text)); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_entry_runs_two_turns_in_one_core_session() {
        let result = agent_check_core();
        unsafe {
            assert_eq!(std::ffi::CStr::from_ptr(result).to_str().unwrap(), "Rust core OK: 2 user messages");
            agent_string_free(result);
        }
    }

    #[test]
    fn cloud_entry_reports_configuration_errors_without_panicking() {
        let path = CString::new("nonexistent-model-config.json").unwrap();
        let input = CString::new("hello").unwrap();
        unsafe {
            let result = agent_chat(path.as_ptr(), input.as_ptr());
            let value: serde_json::Value = serde_json::from_str(std::ffi::CStr::from_ptr(result).to_str().unwrap()).unwrap();
            assert_eq!(value["ok"], false);
            assert_eq!(value["error"], "Missing or invalid agent configuration");
            agent_string_free(result);
        }
    }
}
