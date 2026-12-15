use crate::{Message, Tool};

/// 模型每轮只有两种选择。
pub enum ModelReply {
    CallTool { id: String, name: String, arguments: String },
    FinalAnswer(String),
}

/// 真实模型适配或测试模型都实现这个接口。
pub trait Model {
    fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelReply, String>;
}

