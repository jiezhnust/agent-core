use crate::{Message, Tool};

/// 一次工具调用；ID 将调用与结果关联。
#[derive(Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, PartialEq)]
pub enum ModelReply {
    ToolCalls(Vec<ToolCall>),
    FinalAnswer(String),
}

/// 真实模型适配或测试模型都实现这个接口。
#[derive(Debug, PartialEq, Eq)]
pub enum ModelErrorKind { ContextLimit, Other }

pub trait Model {
    /// Protocol integrations classify errors; core never guesses from provider text.
    fn error_kind(&self, _error: &str) -> ModelErrorKind { ModelErrorKind::Other }
    /// Integrations must override this to interrupt active I/O. The fallback
    /// only checks cancellation before and after the existing blocking call.
    fn stream_cancellable(&mut self, messages: &[Message], tools: &[Tool], cancel: &crate::CancellationToken,
        on_text: &mut dyn FnMut(&str)) -> Result<ModelResponse, String> {
        cancel.check()?;
        let response = self.stream(messages, tools, &mut |text| {
            if !cancel.is_cancelled() { on_text(text); }
        })?;
        cancel.check()?;
        Ok(response)
    }

    fn limits_cancellable(&self, cancel: &crate::CancellationToken) -> Result<ModelLimits, String> {
        cancel.check()?;
        let limits = self.limits()?;
        cancel.check()?;
        Ok(limits)
    }

    /// 同步流式入口；默认退化为一次完整文本回调。
    fn stream(&mut self, messages: &[Message], tools: &[Tool], on_text: &mut dyn FnMut(&str)) -> Result<ModelResponse, String> {
        let response = self.reply(messages, tools)?;
        if let ModelReply::FinalAnswer(text) = &response.reply { on_text(text); }
        Ok(response)
    }

    /// 模型容量；未提供时明确失败。预算初始化时查询一次。
    fn limits(&self) -> Result<ModelLimits, String> {
        Err("Model capacity unavailable".into())
    }

    /// 可选的协议级全量估算；仅在缺少服务端用量基准时调用。
    fn estimate_prompt(&self, _messages: &[Message], _tools: &[Tool]) -> Result<Option<u64>, String> {
        Ok(None)
    }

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

/// 模型服务声明的容量，不是本次请求的实际用量。
#[derive(Debug, PartialEq)]
pub struct ModelLimits {
    pub context_window: u64,
    pub max_output_tokens: u64,
}

impl ModelLimits {
    /// 宿主选择输出预留与安全余量；不直接将窗口当作输入预算。
    pub fn input_budget(&self, reserved_output: u64, margin: u64) -> Result<u64, String> {
        if reserved_output == 0 || reserved_output > self.max_output_tokens {
            return Err("Invalid reserved output tokens".into());
        }
        self.context_window.checked_sub(reserved_output)
            .and_then(|remaining| remaining.checked_sub(margin))
            .filter(|remaining| *remaining > 0)
            .ok_or_else(|| "No room for input tokens".into())
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;
    #[test]
    fn budget_reserves_output_and_margin() {
        let limits = ModelLimits { context_window: 1000, max_output_tokens: 200 };
        assert_eq!(limits.input_budget(100, 50).unwrap(), 850);
        assert!(limits.input_budget(201, 0).is_err());
        assert!(limits.input_budget(100, 900).is_err());
    }
}
