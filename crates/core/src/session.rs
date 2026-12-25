use crate::{context::ContextUsage, Message};

/// 宿主持有的单个会话。修改历史、模型或工具后须重置 usage 基准。
#[derive(Default)]
pub struct Session {
    pub messages: Vec<Message>,
    pub usage: ContextUsage,
}

impl Session {
    pub fn new(messages: Vec<Message>) -> Self {
        Self { messages, usage: ContextUsage::default() }
    }
}

/// 会话持久化契约，由宿主实现文件、数据库等存储。
/// key 由调用方提供；当前尚未引入会话 ID 的生成机制。
/// 核心不规定序列化格式，也不会自动调用存储。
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

/// 最小内存会话管理器；不自动持久化或并发调度。
#[derive(Default)]
pub struct SessionManager {
    next_id: u64,
    sessions: std::collections::BTreeMap<SessionId, Session>,
}

impl SessionManager {
    pub fn create_session(&mut self, system_prompt: &str, input_limit: Option<u64>) -> Result<SessionId, String> {
        self.next_id = self.next_id.checked_add(1).ok_or("Session ID exhausted")?;
        let id = SessionId(self.next_id);
        let mut session = Session::default();
        if !system_prompt.is_empty() {
            session.messages.push(Message::System(system_prompt.into()));
        }
        session.usage.set_input_budget(input_limit);
        self.sessions.insert(id, session);
        Ok(id)
    }

    pub fn run_stream(
        &mut self, id: SessionId, input: &str, model: &mut impl crate::Model,
        tools: &[crate::Tool], max_turns: usize, budget: &crate::context::ContextBudget,
        on_text: impl FnMut(&str),
    ) -> Result<(), String> {
        let session = self.sessions.get_mut(&id).ok_or("Session not found")?;
        session.messages.push(Message::User(input.into()));
        crate::run_stream(session, model, tools, max_turns, budget, on_text)
    }

    pub fn get_session(&self, id: SessionId) -> Option<&Session> {
        self.sessions.get(&id)
    }

    pub fn run_stream_cancellable(
        &mut self, id: SessionId, input: &str, model: &mut impl crate::Model,
        tools: &[crate::Tool], max_turns: usize, budget: &crate::context::ContextBudget,
        cancel: &crate::CancellationToken, on_text: impl FnMut(&str),
    ) -> Result<(), String> {
        cancel.check()?;
        let session = self.sessions.get_mut(&id).ok_or("Session not found")?;
        session.messages.push(Message::User(input.into()));
        crate::run_stream_cancellable(session, model, tools, max_turns, budget, cancel, on_text)
    }

    /// 追加本次输入并复用底层循环。失败时也保留已产生的消息与用量。
    /// 同一会话须使用相同模型与工具；当前不自动检测配置变更。
    pub fn run(
        &mut self,
        id: SessionId,
        input: &str,
        model: &mut impl crate::Model,
        tools: &[crate::Tool],
        max_turns: usize,
        budget: &crate::context::ContextBudget,
    ) -> Result<(), String> {
        let session = self.sessions.get_mut(&id).ok_or("Session not found")?;
        session.messages.push(Message::User(input.into()));
        crate::run(session, model, tools, max_turns, budget)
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
        manager.run(a, "first", &mut Echo, &[], 1, &budget).unwrap();
        manager.run(a, "second", &mut Echo, &[], 1, &budget).unwrap();
        let session = manager.get_session(a).unwrap();
        assert_eq!(session.messages.last(), Some(&Message::Assistant("messages=4".into())));
        assert_eq!(session.usage.estimate(&session.messages, &[]), 12);
        assert!(manager.get_session(b).unwrap().messages.is_empty());
        assert!(manager.run(SessionId(999), "missing", &mut Echo, &[], 1, &budget).is_err());
        assert!(manager.run(b, "kept", &mut Echo, &[], 0, &budget).is_err());
        assert_eq!(manager.get_session(b).unwrap().messages, vec![Message::User("kept".into())]);
    }
}
