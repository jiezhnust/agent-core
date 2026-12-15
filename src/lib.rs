//! 最小 Agent：模型决定下一步，宿主执行工具，核心记录消息并继续。
//! 不包含网络、设备或业务实现。

#[cfg(feature = "openai")]
pub mod providers;

/// 提交给模型的完整对话。工具调用与结果也属于对话。
#[derive(Debug, PartialEq)]
pub enum Message {
    /// 由宿主提供的职责与规则，通常放在会话开头。
    System(String),
    User(String),
    ToolCall { id: String, name: String, arguments: String },
    ToolResult { id: String, name: String, result: Result<String, String> },
    Assistant(String),
}

/// 模型每轮只有两种选择。
pub enum ModelReply {
    CallTool { id: String, name: String, arguments: String },
    FinalAnswer(String),
}

/// 工具说明与实现都由宿主提供。
/// 当前只支持文本参数；模型适配器负责协议包装，以后再扩展自定义参数 Schema。
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub execute: fn(&str) -> Result<String, String>,
}

/// 真实模型适配或测试模型都实现这个接口。
pub trait Model {
    fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelReply, String>;
}

/// 继续宿主持有的对话；调用前由宿主追加用户消息。
/// max_turns 限制本次模型调用次数；成功或失败时，已有消息都留在原列表中。
pub fn run(
    messages: &mut Vec<Message>,
    model: &mut impl Model,
    tools: &[Tool],
    max_turns: usize,
) -> Result<(), String> {
    for _ in 0..max_turns {
        match model.reply(messages, tools)? {
            ModelReply::FinalAnswer(answer) => {
                messages.push(Message::Assistant(answer));
                return Ok(());
            }
            ModelReply::CallTool { id, name, arguments } => {
                messages.push(Message::ToolCall {
                    id: id.clone(),
                    name: name.clone(),
                    arguments: arguments.clone(),
                });

                let result = match tools.iter().find(|tool| tool.name == name) {
                    Some(tool) => (tool.execute)(&arguments),
                    None => Err(format!("Unknown tool: {name}")),
                };

                // 工具失败也交回模型；核心不擅自重复执行动作。
                messages.push(Message::ToolResult { id, name, result });
            }
        }
    }

    Err("Model turn limit reached".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestModel {
        tool_name: &'static str,
        expected_result: Result<String, String>,
    }

    impl Model for TestModel {
        fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelReply, String> {
            assert_eq!(tools.len(), 1);
            if messages.len() == 1 {
                assert_eq!(messages[0], Message::User("Inspect current page".to_owned()));
                return Ok(ModelReply::CallTool {
                    id: "call_1".to_owned(),
                    name: self.tool_name.to_owned(),
                    arguments: "current".to_owned(),
                });
            }
            assert_eq!(messages.len(), 3);
            assert_eq!(messages[1], Message::ToolCall {
                id: "call_1".to_owned(),
                name: self.tool_name.to_owned(), arguments: "current".to_owned(),
            });
            assert_eq!(messages[2], Message::ToolResult {
                id: "call_1".to_owned(),
                name: self.tool_name.to_owned(), result: self.expected_result.clone(),
            });
            Ok(ModelReply::FinalAnswer("Done".to_owned()))
        }
    }

    fn read_page(arguments: &str) -> Result<String, String> {
        assert_eq!(arguments, "current");
        Ok("Home".to_owned())
    }

    fn tool() -> Tool {
        Tool { name: "read_page", description: "Read current page", execute: read_page }
    }

    #[test]
    fn tool_result_returns_to_model_before_final_answer() {
        let mut model = TestModel { tool_name: "read_page", expected_result: Ok("Home".to_owned()) };
        let mut messages = vec![Message::User("Inspect current page".into())];
        run(&mut messages, &mut model, &[tool()], 2).unwrap();
        assert_eq!(messages.last(), Some(&Message::Assistant("Done".to_owned())));
    }

    #[test]
    fn unknown_tool_is_reported_to_model() {
        let mut model = TestModel {
            tool_name: "missing", expected_result: Err("Unknown tool: missing".to_owned()),
        };
        let mut messages = vec![Message::User("Inspect current page".into())];
        assert!(run(&mut messages, &mut model, &[tool()], 2).is_ok());
    }

    #[test]
    fn failed_tool_is_reported_to_model() {
        let mut model = TestModel { tool_name: "read_page", expected_result: Err("Disconnected".to_owned()) };
        let failed_tool = Tool { execute: |_| Err("Disconnected".to_owned()), ..tool() };
        let mut messages = vec![Message::User("Inspect current page".into())];
        assert!(run(&mut messages, &mut model, &[failed_tool], 2).is_ok());
    }

    #[test]
    fn turn_limit_stops_the_loop() {
        let mut model = TestModel { tool_name: "read_page", expected_result: Ok("Home".to_owned()) };
        let mut messages = vec![Message::User("Inspect current page".into())];
        assert_eq!(run(&mut messages, &mut model, &[tool()], 1).unwrap_err(), "Model turn limit reached");
        assert_eq!(messages.len(), 3); // 已执行的工具记录不因达到上限丢失。
    }

    #[test]
    fn next_run_receives_previous_user_tool_and_assistant_history() {
        struct FollowUpModel;
        impl Model for FollowUpModel {
            fn reply(&mut self, messages: &[Message], _: &[Tool]) -> Result<ModelReply, String> {
                assert_eq!(messages.len(), 5);
                assert_eq!(messages[0], Message::User("Inspect current page".into()));
                assert_eq!(messages[1], Message::ToolCall {
                    id: "call_1".into(), name: "read_page".into(), arguments: "current".into(),
                });
                assert_eq!(messages[2], Message::ToolResult {
                    id: "call_1".into(), name: "read_page".into(), result: Ok("Home".into()),
                });
                assert_eq!(messages[3], Message::Assistant("Done".into()));
                assert_eq!(messages[4], Message::User("What page did you read?".into()));
                Ok(ModelReply::FinalAnswer("Home".into()))
            }
        }
        let mut messages = vec![Message::User("Inspect current page".into())];
        let mut model = TestModel { tool_name: "read_page", expected_result: Ok("Home".into()) };
        run(&mut messages, &mut model, &[tool()], 2).unwrap();
        messages.push(Message::User("What page did you read?".into()));
        run(&mut messages, &mut FollowUpModel, &[], 1).unwrap();
        assert_eq!(messages.len(), 6);
        assert_eq!(messages.last(), Some(&Message::Assistant("Home".into())));
    }
}
