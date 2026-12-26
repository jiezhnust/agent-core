/// Store-independent execution boundary. Implementations belong to the host.
pub trait ToolHandler: Send {
    /// Err is a recoverable tool failure: the runner records it and lets the
    /// model choose a correction or alternative, bounded by max_turns.
    /// Cancellation is controlled separately by CancellationToken.
    fn execute(&mut self, arguments: &str) -> Result<String, String>;
}

/// Functions and stateful closures can also serve as handlers.
impl<F> ToolHandler for F
where F: FnMut(&str) -> Result<String, String> + Send {
    fn execute(&mut self, arguments: &str) -> Result<String, String> { self(arguments) }
}

/// The model sees metadata; the runner invokes the injected handler.
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub execute: Box<dyn ToolHandler>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{context::ContextBudget, Message, Model, ModelReply, ModelResponse, Session, ToolCall};

    // Host-owned state: no storage type or dependency is exposed to the runner.
    struct Counter { calls: usize }
    impl ToolHandler for Counter {
        fn execute(&mut self, _: &str) -> Result<String, String> {
            self.calls += 1;
            Ok(self.calls.to_string())
        }
    }

    struct RequestTool;
    impl Model for RequestTool {
        fn reply(&mut self, messages: &[Message], _: &[Tool]) -> Result<ModelResponse, String> {
            if matches!(messages.last(), Some(Message::User(_))) {
                Ok(ModelReply::ToolCalls(vec![ToolCall {
                    id: "call".into(), name: "counter".into(), arguments: "".into(),
                }]).into())
            } else { Ok(ModelReply::FinalAnswer("done".into()).into()) }
        }
    }

    #[test]
    fn runner_dispatches_to_the_same_stateful_host_handler() {
        let mut tools = [Tool { name: "counter", description: "Count executions",
            execute: Box::new(Counter { calls: 0 }) }];
        let mut session = Session::default();
        for expected in ["1", "2"] {
            session.messages.push(Message::User("count".into()));
            crate::run(&mut session, &mut RequestTool, &mut tools, 2,
                &ContextBudget { max_chars: 1000 }).unwrap();
            assert!(matches!(&session.messages[session.messages.len() - 2],
                Message::ToolResult { result: Ok(value), .. } if value == expected));
        }
    }
}
