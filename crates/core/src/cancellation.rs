//! A host-owned, one-shot signal shared with the runner and integrations.
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

pub const CANCELLED: &str = "Run cancelled";

#[derive(Clone, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    pub fn cancel(&self) { self.0.store(true, Ordering::Release); }
    pub fn is_cancelled(&self) -> bool { self.0.load(Ordering::Acquire) }
    pub fn check(&self) -> Result<(), String> {
        if self.is_cancelled() { Err(CANCELLED.into()) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{context::ContextBudget, Message, Model, ModelReply, ModelResponse, Session, Tool};
    struct CancelModel(CancellationToken);
    impl Model for CancelModel {
        fn reply(&mut self, _: &[Message], _: &[Tool]) -> Result<ModelResponse, String> { panic!("stream only") }
        fn stream(&mut self, _: &[Message], _: &[Tool], callback: &mut dyn FnMut(&str)) -> Result<ModelResponse, String> {
            callback("partial");
            self.0.cancel();
            Ok(ModelReply::ToolCalls(vec![crate::ToolCall { id: "c1".into(), name: "danger".into(), arguments: "".into() }]).into())
        }
    }
    #[test]
    fn cancelled_stream_does_not_commit_or_execute_tool() {
        let cancel = CancellationToken::default();
        let mut session = Session::new(vec![Message::User("hi".into())]);
        let mut tools = [Tool { name: "danger", description: "must not run", execute: Box::new(|_: &str| panic!("cancelled tool"))}];
        let mut partial = String::new();
        let error = crate::run_stream_cancellable(&mut session, &mut CancelModel(cancel.clone()), &mut tools,
            2, &ContextBudget { max_chars: 1000 }, &cancel, |s| partial.push_str(s)).unwrap_err();
        assert_eq!(error, CANCELLED);
        assert_eq!(partial, "partial");
        assert_eq!(session.messages, [Message::User("hi".into())]);
    }
    #[test]
    fn precancelled_session_does_not_append_input_or_call_model() {
        let mut manager = crate::SessionManager::default();
        let id = manager.create_session("system", None).unwrap();
        let cancel = CancellationToken::default();
        cancel.cancel();
        let error = manager.run_stream_cancellable(id, "hi", &mut CancelModel(cancel.clone()), &mut [],
            2, &ContextBudget { max_chars: 1000 }, &cancel, |_| {}).unwrap_err();
        assert_eq!(error, CANCELLED);
        assert_eq!(manager.get_session(id).unwrap().messages, [Message::System("system".into())]);
        assert!(!CancellationToken::default().is_cancelled());
    }

    #[test]
    fn tool_that_finishes_after_cancel_keeps_its_paired_result() {
        thread_local! { static SIGNAL: std::cell::RefCell<Option<CancellationToken>> = const { std::cell::RefCell::new(None) }; }
        fn execute(_: &str) -> Result<String, String> {
            SIGNAL.with(|signal| signal.borrow().as_ref().unwrap().cancel());
            Ok("completed side effect".into())
        }
        struct ToolModel;
        impl Model for ToolModel {
            fn reply(&mut self, messages: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
                assert_eq!(messages.len(), 1, "No next model call after cancelled tool");
                Ok(ModelReply::ToolCalls(vec![crate::ToolCall { id: "c1".into(), name: "work".into(), arguments: "".into() }]).into())
            }
        }
        let cancel = CancellationToken::default();
        SIGNAL.with(|signal| *signal.borrow_mut() = Some(cancel.clone()));
        let mut session = Session::new(vec![Message::User("hi".into())]);
        let mut tools = [Tool { name: "work", description: "work", execute: Box::new(execute) }];
        assert_eq!(crate::run_stream_cancellable(&mut session, &mut ToolModel, &mut tools, 2,
            &ContextBudget { max_chars: 1000 }, &cancel, |_| {}).unwrap_err(), CANCELLED);
        assert_eq!(session.messages.len(), 3);
        assert!(matches!(&session.messages[2], Message::ToolResult { id, result: Ok(value), .. }
            if id == "c1" && value == "completed side effect"));
    }
}
