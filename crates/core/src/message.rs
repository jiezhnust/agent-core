/// 提交给模型的完整对话。工具调用与结果也属于对话。
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// 由宿主提供的职责与规则，通常放在会话开头。
    System(String),
    User(String),
    ToolCall { id: String, name: String, arguments: String },
    ToolResult { id: String, name: String, result: Result<String, String> },
    Assistant(String),
}
