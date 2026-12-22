use crate::{Message, TokenUsage, Tool};
use super::estimate_tokens;

/// 单个会话的用量基准。仅支持追加历史；修改历史、模型或工具时必须 reset。
#[derive(Default)]
pub struct ContextUsage {
    anchor: Option<(TokenUsage, usize)>,
    input_budget: Option<u64>,
}

impl ContextUsage {
    /// None 关闭 token 预算；Some(0) 表示没有输入空间。
    pub fn set_input_budget(&mut self, budget: Option<u64>) {
        self.input_budget = budget;
    }

    /// 返回允许发送的预测值，超限时不修改历史、基准或预算。
    pub fn check(&self, messages: &[Message], tools: &[Tool]) -> Result<u64, String> {
        self.check_prediction(self.estimate(messages, tools))
    }

    pub(crate) fn check_request(&self, model: &impl crate::Model, messages: &[Message], tools: &[Tool]) -> Result<u64, String> {
        if !matches!(self.anchor, Some((_, count)) if count <= messages.len()) {
            if let Some(predicted) = model.estimate_prompt(messages, tools)? {
                return self.check_prediction(predicted);
            }
        }
        self.check(messages, tools)
    }

    fn check_prediction(&self, predicted: u64) -> Result<u64, String> {
        if let Some(limit) = self.input_budget {
            if predicted > limit {
                return Err(format!("Estimated input token budget exceeded: {predicted} > {limit}"));
            }
        }
        Ok(predicted)
    }

    pub fn reset(&mut self) { self.anchor = None; }

    /// 在助手回复追加后、工具执行前调用；缺失用量时清除旧基准。
    pub fn record(&mut self, usage: Option<TokenUsage>, message_count: usize) {
        self.anchor = usage.map(|usage| (usage, message_count));
    }

    /// 仅是粗估，不含完整协议包装；无基准时包含工具名称与描述。
    pub fn estimate(&self, messages: &[Message], tools: &[Tool]) -> u64 {
        let (base, start) = match self.anchor {
            Some((usage, count)) if count <= messages.len() =>
                (usage.input_tokens.saturating_add(usage.output_tokens), count),
            _ => (tools.iter().fold(0u64, |sum, tool| sum
                .saturating_add(estimate_tokens(tool.name) as u64)
                .saturating_add(estimate_tokens(tool.description) as u64)), 0),
        };
        messages[start..].iter().fold(base, |sum, message| {
            let fields: &[&str] = match message {
                Message::System(t) | Message::User(t) | Message::Assistant(t) => &[t],
                Message::ToolCall { id, name, arguments } => &[id, name, arguments],
                Message::ToolResult { id, name, result } => {
                    let (Ok(text) | Err(text)) = result;
                    &[id, name, text]
                }
            };
            fields.iter().fold(sum, |sum, text| sum.saturating_add(estimate_tokens(text) as u64))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn baseline_covers_assistant_but_not_new_results_and_reset_removes_it() {
        let mut history = vec![Message::User("abcd".into()), Message::Assistant("abcdefgh".into())];
        let mut context = ContextUsage::default();
        assert_eq!(context.estimate(&history, &[]), 3);
        context.record(Some(TokenUsage { input_tokens: 218, output_tokens: 40 }), history.len());
        assert_eq!(context.estimate(&history, &[]), 258);
        history.push(Message::User("abcdefgh".into()));
        assert_eq!(context.estimate(&history, &[]), 260);
        context.record(Some(TokenUsage { input_tokens: 256, output_tokens: 23 }), history.len());
        assert_eq!(context.estimate(&history, &[]), 279);
        context.record(None, history.len());
        assert_eq!(context.estimate(&history, &[]), 5);
        context.reset();
        history.clear();
        assert_eq!(context.estimate(&history, &[]), 0);
    }
}
