//! 最小 Agent：模型决定下一步，宿主执行工具，核心记录消息并继续。
//! 不包含网络、设备或业务实现。

#[cfg(feature = "openai")]
pub mod providers;

/// 提交给模型的完整对话。工具调用与结果也属于对话。
#[derive(Debug, PartialEq)]
pub enum Message {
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

/// 执行一个任务。max_turns 限制模型调用次数，防止无限循环。
/// 返回最终对话，宿主可以据此展示回答与工具轨迹。
pub fn run(
    task: &str,
    model: &mut impl Model,
    tools: &[Tool],
    max_turns: usize,
) -> Result<Vec<Message>, String> {
    let mut messages = vec![Message::User(task.to_owned())];

    for _ in 0..max_turns {
        match model.reply(&messages, tools)? {
            ModelReply::FinalAnswer(answer) => {
                messages.push(Message::Assistant(answer));
                return Ok(messages);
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
        let messages = run("Inspect current page", &mut model, &[tool()], 2).unwrap();
        assert_eq!(messages.last(), Some(&Message::Assistant("Done".to_owned())));
    }

    #[test]
    fn unknown_tool_is_reported_to_model() {
        let mut model = TestModel {
            tool_name: "missing", expected_result: Err("Unknown tool: missing".to_owned()),
        };
        assert!(run("Inspect current page", &mut model, &[tool()], 2).is_ok());
    }

    #[test]
    fn failed_tool_is_reported_to_model() {
        let mut model = TestModel { tool_name: "read_page", expected_result: Err("Disconnected".to_owned()) };
        let failed_tool = Tool { execute: |_| Err("Disconnected".to_owned()), ..tool() };
        assert!(run("Inspect current page", &mut model, &[failed_tool], 2).is_ok());
    }

    #[test]
    fn turn_limit_stops_the_loop() {
        let mut model = TestModel { tool_name: "read_page", expected_result: Ok("Home".to_owned()) };
        assert_eq!(run("Inspect current page", &mut model, &[tool()], 1).unwrap_err(), "Model turn limit reached");
    }
}
