use crate::{context::ContextUsage, Message};

/// 宿主持有的单个会话。修改历史、模型或工具后须重置 usage 基准。
#[derive(Default)]
pub struct Session {
    pub messages: Vec<Message>,
    pub usage: ContextUsage,
    pub compaction: Option<crate::context::Compaction>,
}

impl Session {
    pub fn new(messages: Vec<Message>) -> Self {
        Self { messages, usage: ContextUsage::default(), compaction: None }
    }
}


/// A recorded call without a result may already have executed before a crash.
pub(crate) fn check_resolved(messages: &[Message]) -> Result<(), String> {
    let mut pending = std::collections::HashSet::new();
    for message in messages {
        match message {
            Message::ToolCall {id,..} => { pending.insert(id); }
            Message::ToolResult {id,..} => { pending.remove(id); }
            _ => {}
        }
    }
    if !pending.is_empty() {
        return Err("Unresolved tool calls: outcome unknown; reconcile device state before continuing; automatic replay is disabled".into());
    }
    Ok(())
}

/// 会话持久化契约，由宿主实现文件、数据库等存储。
/// key 由调用方提供，独立于进程内 SessionId。
/// 核心不规定序列化格式；SessionManager 在运行边界、工具意图/结果和压缩更新处调用 save。
pub trait SessionStore {
    /// 保存完整消息历史。失败时返回错误，不修改内存中的会话。
    fn save(&mut self, key: &str, session: &Session) -> Result<(), String>;

    /// 不存在返回 None；读取或解析失败返回 Err。
    /// 恢复时 usage 应使用默认值，重新估算，避免复用过期的用量基准。
    fn load(&mut self, key: &str) -> Result<Option<Session>, String>;
}

/// 仅在所属管理器生命周期内唯一；不是跨进程的持久化标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SessionId(u64);

struct ManagedSession {
    key: String,
    session: Session,
}

/// 可选注入存储的会话管理器；在运行边界及工具/压缩检查点保存，可通过 restore_session 加载。
#[derive(Default)]
pub struct SessionManager {
    next_id: u64,
    sessions: std::collections::BTreeMap<SessionId, ManagedSession>,
    store: Option<Box<dyn SessionStore + Send>>,
}

impl SessionManager {
    /// 注入宿主的存储；不提供时保持原有纯内存行为。
    pub fn with_store(store: impl SessionStore + Send + 'static) -> Self {
        Self { store: Some(Box::new(store)), ..Self::default() }
    }

    pub fn create_session(&mut self, system_prompt: &str, input_limit: Option<u64>) -> Result<SessionId, String> {
        let next = self.next_id.checked_add(1).ok_or("Session ID exhausted")?;
        self.create_session_with_key(&format!("session-{next}"), system_prompt, input_limit)
    }

    /// 宿主可用 agent ID 等稳定 key；同一管理器不允许重复 key。
    /// 此步骤只创建内存会话，恢复已有记录请先调用 restore_session。
    pub fn create_session_with_key(&mut self, key: &str, system_prompt: &str, input_limit: Option<u64>) -> Result<SessionId, String> {
        if key.trim().is_empty() { return Err("Session key is empty".into()); }
        if self.sessions.values().any(|entry| entry.key == key) {
            return Err("Session key already exists".into());
        }
        let next = self.next_id.checked_add(1).ok_or("Session ID exhausted")?;
        let id = SessionId(next);
        let mut session = Session::default();
        if !system_prompt.is_empty() {
            session.messages.push(Message::System(system_prompt.into()));
        }
        session.usage.set_input_budget(input_limit);
        self.sessions.insert(id, ManagedSession { key: key.into(), session });
        self.next_id = next;
        Ok(id)
    }

    /// 恢复宿主存储中的会话；缺失返回 None，读取失败保留现有会话。
    pub fn restore_session(&mut self, key: &str, input_limit: Option<u64>) -> Result<Option<SessionId>, String> {
        if key.trim().is_empty() { return Err("Session key is empty".into()); }
        if self.sessions.values().any(|entry| entry.key == key) { return Err("Session key already exists".into()); }
        let next = self.next_id.checked_add(1).ok_or("Session ID exhausted")?;
        let Some(store) = self.store.as_mut() else { return Ok(None); };
        let Some(mut session) = store.load(key)? else { return Ok(None); };
        session.usage = ContextUsage::default();
        session.usage.set_input_budget(input_limit);
        let id = SessionId(next);
        self.sessions.insert(id, ManagedSession { key:key.into(), session });
        self.next_id = next;
        Ok(Some(id))
    }

    fn save(store: &mut Option<Box<dyn SessionStore + Send>>, entry: &ManagedSession) -> Result<(), String> {
        if let Some(store) = store {
            store.save(&entry.key, &entry.session).map_err(|error| format!("Session save failed: {error}"))?;
        }
        Ok(())
    }

    fn run_saved(&mut self, id: SessionId, input: &str,
        run: impl FnOnce(&mut Session, &mut dyn FnMut(&Session) -> Result<(), String>) -> Result<(), String>) -> Result<(), String> {
        let entry = self.sessions.get_mut(&id).ok_or("Session not found")?;
        check_resolved(&entry.session.messages)?;
        entry.session.messages.push(Message::User(input.into()));
        Self::save(&mut self.store, entry)?;
        let key = entry.key.clone();
        let store = &mut self.store;
        let mut checkpoint = |session: &Session| {
            if let Some(store) = store {
                store.save(&key, session).map_err(|error| format!("Session save failed: {error}"))?;
            }
            Ok(())
        };
        let result = run(&mut entry.session, &mut checkpoint);
        // Save retained history even after model errors, cancellation or turn limits.
        match Self::save(&mut self.store, entry) {
            Ok(()) => result,
            Err(error) => Err(match result {
                Ok(()) => error,
                Err(run_error) => format!("{error}; run also failed: {run_error}"),
            }),
        }
    }

    pub fn run_stream(
        &mut self, id: SessionId, input: &str, model: &mut impl crate::Model,
        tools: &mut [crate::Tool], max_turns: usize, budget: &crate::context::ContextBudget,
        mut on_text: impl FnMut(&str),
    ) -> Result<(), String> {
        self.run_saved(id, input, |session, checkpoint| crate::runner::run_managed(session, model, tools, max_turns, budget, &crate::CancellationToken::default(), None, Some(&mut on_text), checkpoint))
    }

    pub fn get_session(&self, id: SessionId) -> Option<&Session> {
        self.sessions.get(&id).map(|entry| &entry.session)
    }

    pub fn run_stream_cancellable(
        &mut self, id: SessionId, input: &str, model: &mut impl crate::Model,
        tools: &mut [crate::Tool], max_turns: usize, budget: &crate::context::ContextBudget,
        cancel: &crate::CancellationToken, mut on_text: impl FnMut(&str),
    ) -> Result<(), String> {
        cancel.check()?;
        self.run_saved(id, input, |session, checkpoint| crate::runner::run_managed(session, model, tools, max_turns, budget, cancel, None, Some(&mut on_text), checkpoint))
    }

    /// Load memory in the host; save only original session messages at checkpoints.
    pub fn run_stream_cancellable_with_memories(
        &mut self, id: SessionId, input: &str, model: &mut impl crate::Model,
        tools: &mut [crate::Tool], max_turns: usize, budget: &crate::context::ContextBudget,
        cancel: &crate::CancellationToken, memories: &[crate::Memory], mut on_text: impl FnMut(&str),
    ) -> Result<(), String> {
        cancel.check()?;
        self.run_saved(id, input, |session, checkpoint| crate::runner::run_managed(
            session, model, tools, max_turns, budget, cancel, Some(memories), Some(&mut on_text), checkpoint))
    }

    /// 追加本次输入并复用底层循环。失败时也保留已产生的消息与用量。
    /// 同一会话须使用相同模型与工具；当前不自动检测配置变更。
    pub fn run(
        &mut self,
        id: SessionId,
        input: &str,
        model: &mut impl crate::Model,
        tools: &mut [crate::Tool],
        max_turns: usize,
        budget: &crate::context::ContextBudget,
    ) -> Result<(), String> {
        self.run_saved(id, input, |session, checkpoint| crate::runner::run_managed(session, model, tools, max_turns, budget, &crate::CancellationToken::default(), None, None, checkpoint))
    }
}

#[cfg(test)]
mod manager_tests {
    use super::*;
    struct Echo;
    impl crate::Model for Echo {
        fn reply(&mut self, messages: &[Message], _: &[crate::Tool]) -> Result<crate::ModelResponse, String> {
            Ok(crate::ModelResponse {
                reply: crate::ModelReply::FinalAnswer(format!("messages={}", messages.len())),
                usage: Some(crate::TokenUsage { input_tokens: 10, output_tokens: 2 }),
            })
        }
    }
    #[test]
    fn sessions_are_isolated_and_followup_reuses_history_and_usage() {
        let mut manager = SessionManager::default();
        let a = manager.create_session("system", None).unwrap();
        let b = manager.create_session("", None).unwrap();
        assert_ne!(a, b);
        let budget = crate::context::ContextBudget { max_chars: 1000 };
        manager.run(a, "first", &mut Echo, &mut [], 1, &budget).unwrap();
        manager.run(a, "second", &mut Echo, &mut [], 1, &budget).unwrap();
        let session = manager.get_session(a).unwrap();
        assert_eq!(session.messages.last(), Some(&Message::Assistant("messages=4".into())));
        assert_eq!(session.usage.estimate(&session.messages, &mut []), 12);
        assert!(manager.get_session(b).unwrap().messages.is_empty());
        assert!(manager.run(SessionId(999), "missing", &mut Echo, &mut [], 1, &budget).is_err());
        assert!(manager.run(b, "kept", &mut Echo, &mut [], 0, &budget).is_err());
        assert_eq!(manager.get_session(b).unwrap().messages, vec![Message::User("kept".into())]);
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;
    use crate::{CancellationToken, Model, ModelReply, ModelResponse, Tool, CANCELLED};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct State { snapshots: Vec<(String, Vec<String>)>, fail_on: Option<usize> }
    struct MemoryStore(Arc<Mutex<State>>);
    impl SessionStore for MemoryStore {
        fn save(&mut self, key: &str, session: &Session) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            state.snapshots.push((key.into(), session.messages.iter().map(|m| format!("{m:?}")).collect()));
            if state.fail_on == Some(state.snapshots.len()) { return Err("disk unavailable".into()); }
            Ok(())
        }
        fn load(&mut self, _: &str) -> Result<Option<Session>, String> { panic!("Loading is not wired yet") }
    }
    struct Reply { calls: usize, fail: bool, cancel: Option<CancellationToken> }
    impl Model for Reply {
        fn reply(&mut self, _: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
            self.calls += 1;
            if let Some(cancel) = &self.cancel { cancel.cancel(); }
            if self.fail { return Err("network failed".into()); }
            Ok(ModelReply::FinalAnswer("answer".into()).into())
        }
    }
    fn model() -> Reply { Reply { calls:0, fail:false, cancel:None } }
    fn setup(fail_on: Option<usize>) -> (SessionManager, SessionId, Arc<Mutex<State>>) {
        let state = Arc::new(Mutex::new(State { fail_on, ..State::default() }));
        let mut manager = SessionManager::with_store(MemoryStore(state.clone()));
        let id = manager.create_session_with_key("yangming", "system", None).unwrap();
        (manager, id, state)
    }
    fn budget() -> crate::context::ContextBudget { crate::context::ContextBudget { max_chars:1000 } }

    #[test]
    fn saves_input_before_model_and_completed_history_after_run() {
        let (mut manager, id, state) = setup(None);
        struct Inspect(Arc<Mutex<State>>);
        impl Model for Inspect {
            fn reply(&mut self, messages: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
                let state = self.0.lock().unwrap();
                assert_eq!(state.snapshots.len(), 1);
                assert_eq!(state.snapshots[0].1.len(), messages.len());
                Ok(ModelReply::FinalAnswer("answer".into()).into())
            }
        }
        manager.run(id, "hello", &mut Inspect(state.clone()), &mut [], 1, &budget()).unwrap();
        let state = state.lock().unwrap();
        assert_eq!(state.snapshots.len(), 2);
        assert_eq!(state.snapshots[0].0, "yangming");
        assert_eq!(state.snapshots[0].1, ["System(\"system\")", "User(\"hello\")"]);
        assert_eq!(state.snapshots[1].1.last().unwrap(), "Assistant(\"answer\")");
    }
    #[test]
    fn first_save_failure_prevents_model_but_keeps_input() {
        let (mut manager, id, state) = setup(Some(1));
        let mut model = model();
        assert_eq!(manager.run(id, "hello", &mut model, &mut [], 1, &budget()).unwrap_err(), "Session save failed: disk unavailable");
        assert_eq!(model.calls, 0);
        assert_eq!(state.lock().unwrap().snapshots.len(), 1);
        assert_eq!(manager.get_session(id).unwrap().messages.last(), Some(&Message::User("hello".into())));
    }
    #[test]
    fn last_save_failure_reports_error_without_discarding_answer() {
        let (mut manager, id, _) = setup(Some(2));
        assert!(manager.run(id, "hello", &mut model(), &mut [], 1, &budget()).unwrap_err().contains("Session save failed"));
        assert_eq!(manager.get_session(id).unwrap().messages.last(), Some(&Message::Assistant("answer".into())));
    }
    #[test]
    fn saves_on_model_failure_and_reports_both_errors_if_save_also_fails() {
        for fail_on in [None, Some(2)] {
            let (mut manager, id, state) = setup(fail_on);
            let mut model = model(); model.fail = true;
            let error = manager.run(id, "hello", &mut model, &mut [], 1, &budget()).unwrap_err();
            assert!(error.contains("network failed"));
            assert_eq!(error.contains("Session save failed"), fail_on.is_some());
            assert_eq!(state.lock().unwrap().snapshots.len(), 2);
        }
    }
    #[test]
    fn streaming_and_cancellation_use_same_checkpoints() {
        let (mut manager, id, state) = setup(None);
        let mut text = String::new();
        manager.run_stream(id, "hello", &mut model(), &mut [], 1, &budget(), |s| text.push_str(s)).unwrap();
        assert_eq!(text, "answer");
        let cancel = CancellationToken::default();
        let mut model = model(); model.cancel = Some(cancel.clone());
        assert_eq!(manager.run_stream_cancellable(id, "cancel", &mut model, &mut [], 1, &budget(), &cancel, |_| {}).unwrap_err(), CANCELLED);
        assert_eq!(state.lock().unwrap().snapshots.len(), 4);
        assert_eq!(manager.get_session(id).unwrap().messages.last(), Some(&Message::User("cancel".into())));
        assert_eq!(manager.run_stream_cancellable(id, "skip", &mut model, &mut [], 1, &budget(), &cancel, |_| {}).unwrap_err(), CANCELLED);
        assert_eq!(state.lock().unwrap().snapshots.len(), 4, "Precancelled runs do not append or save");
    }
    #[test]
    fn turn_limit_saves_tool_results_and_stable_keys_are_unique() {
        struct Call;
        impl Model for Call {
            fn reply(&mut self, _: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
                Ok(ModelReply::ToolCalls(vec![crate::ToolCall { id:"c1".into(), name:"read".into(), arguments:"".into() }]).into())
            }
        }
        let (mut manager, id, state) = setup(None);
        assert!(manager.create_session_with_key("yangming", "other", None).is_err());
        assert!(manager.create_session_with_key(" ", "other", None).is_err());
        let mut tools = [Tool { name:"read", description:"read", execute: Box::new(|_: &str| Ok("result".into()))}];
        assert_eq!(manager.run(id, "hello", &mut Call, &mut tools, 1, &budget()).unwrap_err(), "Model turn limit reached");
        let state = state.lock().unwrap();
        assert_eq!(state.snapshots.len(), 4);
        assert_eq!(state.snapshots[1].1.len(), 3);
        assert!(state.snapshots[1].1.last().unwrap().contains("ToolCall"));
        assert!(state.snapshots[2].1.last().unwrap().contains("ToolResult"));
    }
}

#[cfg(test)]
mod restore_tests {
    use super::*;
    struct Store { fail: bool }
    impl SessionStore for Store {
        fn save(&mut self, _: &str, _: &Session) -> Result<(),String> { Ok(()) }
        fn load(&mut self, key: &str) -> Result<Option<Session>,String> {
            if self.fail { return Err("read failed".into()); }
            if key == "missing" { return Ok(None); }
            let mut session = Session::new(vec![Message::User("abcd".into())]);
            session.usage.record(Some(crate::TokenUsage { input_tokens:9999,output_tokens:9999 }),1);
            Ok(Some(session))
        }
    }
    #[test]
    fn restore_resets_usage_applies_budget_and_preserves_existing_sessions() {
        let mut manager = SessionManager::with_store(Store { fail:false });
        assert!(manager.restore_session("missing", None).unwrap().is_none());
        let id = manager.restore_session("saved", Some(0)).unwrap().unwrap();
        let session = manager.get_session(id).unwrap();
        assert_eq!(session.usage.estimate(&session.messages,&mut []),1);
        assert!(session.usage.check(&session.messages,&mut []).is_err());
        assert!(manager.restore_session("saved", None).is_err());
        assert!(manager.restore_session(" ", None).is_err());
        assert_eq!(manager.get_session(id).unwrap().messages, [Message::User("abcd".into())]);
    }
    #[test]
    fn load_failure_does_not_replace_existing_session() {
        let mut manager = SessionManager::with_store(Store { fail:true });
        let id = manager.create_session("existing",None).unwrap();
        assert_eq!(manager.restore_session("saved",None).unwrap_err(),"read failed");
        assert_eq!(manager.get_session(id).unwrap().messages, [Message::System("existing".into())]);
    }
}
