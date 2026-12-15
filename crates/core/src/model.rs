use crate::{Message, Tool};

/// 模型每轮只有两种选择。
#[derive(Debug, PartialEq)]
pub enum ModelReply {
    CallTool { id: String, name: String, arguments: String },
    FinalAnswer(String),
}

/// 真实模型适配或测试模型都实现这个接口。
pub trait Model {
    fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelResponse, String>;
}


/// 服务端报告的单次请求用量，不是会话累计值。
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, PartialEq)]
pub struct ModelResponse {
    pub reply: ModelReply,
    pub usage: Option<TokenUsage>,
}

impl From<ModelReply> for ModelResponse {
    fn from(reply: ModelReply) -> Self {
        Self { reply, usage: None }
    }
}
