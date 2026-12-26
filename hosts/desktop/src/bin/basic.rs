//! 无设备、无 API Key 的演示：用预设响应展示真实 Agent 消息流。
//! 这里没有调用 LLM，也没有控制真实手机。
use agent_core::context::ContextBudget;
use agent_core::{run, Session, Message, Model, ModelReply, ModelResponse, Tool};

struct DemoModel;

impl Model for DemoModel {
    fn reply(&mut self, messages: &[Message], _tools: &[Tool]) -> Result<ModelResponse, String> {
        match messages.last() {
            Some(Message::User(task)) => {
                println!("User: {task}");
                println!("Model: call read_page");
                Ok(ModelReply::ToolCalls(vec![agent_core::ToolCall {
                    id: "demo_call_1".to_owned(),
                    name: "read_page".to_owned(),
                    arguments: String::new(),
                }]).into())
            }
            Some(Message::ToolResult { result, .. }) => {
                println!("Tool result: {result:?}");
                Ok(ModelReply::FinalAnswer(format!("Observed page: {result:?}")).into())
            }
            _ => Err("Unexpected conversation".to_owned()),
        }
    }
}

fn main() -> Result<(), String> {
    let mut tools = [Tool {
        name: "read_page",
        description: "Read the current page",
        execute: Box::new(|_: &str| Ok("Demo page: Home".to_owned())),
    }];

    let mut session = Session::new(vec![Message::User("What is on the current page?".into())]);
    let budget = ContextBudget { max_chars: 10000 };
    run(&mut session, &mut DemoModel, &mut tools, 4, &budget)?;
    if let Some(Message::Assistant(answer)) = session.messages.last() {
        println!("Final answer: {answer}");
    }
    Ok(())
}
