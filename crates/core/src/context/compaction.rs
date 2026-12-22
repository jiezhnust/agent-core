use crate::Message;

/// 上下文压缩扩展点；具体实现可使用规则或调用模型。
///
/// 返回供后续推理使用的完整消息列表，原消息保持不变。
/// 实现负责保留系统规则、必要的新消息和完整的工具调用/结果配对。
/// 失败时返回错误，不替换现有上下文。
///
/// 应用压缩结果后，调用方必须 reset ContextUsage 并重新检查预算；
/// 压缩成功不保证结果一定符合预算。当前 runner 尚不自动调用此接口。
pub trait ContextCompressor {
    fn compress(&mut self, messages: &[Message]) -> Result<Vec<Message>, String>;
}
