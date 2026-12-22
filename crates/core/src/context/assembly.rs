use crate::{Message, Tool};

/// 协议无关的本轮输入，借用原记录，不复制或修改历史。
pub struct ModelInput<'a> {
    pub messages: &'a [Message],
    pub tools: &'a [Tool],
}

/// 最小组装策略：保留全部消息及工具，顺序不变。
pub fn assemble<'a>(messages: &'a [Message], tools: &'a [Tool]) -> ModelInput<'a> {
    ModelInput { messages, tools }
}
