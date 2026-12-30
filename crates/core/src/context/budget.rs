use crate::Message;

/// 按 Unicode 字符统计消息字符串字段；不是 token 数或内存字节数。
/// 包括正文、调用 ID、工具名、参数与结果，不含协议包装和工具定义。
pub struct ContextBudget {
    pub max_chars: usize,
}

impl ContextBudget {
    /// Use the session's model-derived token budget without a character cutoff.
    /// The host must configure a token input limit on the session separately.
    pub const fn token_only() -> Self { Self { max_chars: usize::MAX } }

    pub fn check(&self, messages: &[Message]) -> Result<(), String> {
        let count = messages.iter().fold(0usize, |total, message| {
            let fields: &[&str] = match message {
                Message::System(text) | Message::User(text) | Message::Assistant(text) => &[text],
                Message::ToolCall { id, name, arguments } => &[id, name, arguments],
                Message::ToolResult { id, name, result } => {
                    let text = match result { Ok(text) | Err(text) => text };
                    &[id, name, text]
                }
            };
            fields.iter().fold(total, |sum, text| sum.saturating_add(text.chars().count()))
        });
        if count > self.max_chars {
            return Err(format!("Context character budget exceeded: {count} > {}", self.max_chars));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_characters_and_all_message_fields_count_toward_budget() {
        let messages = [
            Message::System("规".into()),
            Message::User("你好🦀".into()),
            Message::ToolCall { id: "1".into(), name: "t".into(), arguments: "参".into() },
            Message::ToolResult { id: "1".into(), name: "t".into(), result: Ok("好".into()) },
            Message::ToolResult { id: "2".into(), name: "t".into(), result: Err("错".into()) },
            Message::Assistant("答".into()),
        ];
        assert!(ContextBudget { max_chars: 14 }.check(&messages).is_ok());
        assert!(ContextBudget { max_chars: 13 }.check(&messages).is_err());
        assert!(ContextBudget { max_chars: 0 }.check(&[]).is_ok());
    }
}

/// 可选输入 token 上限，与用量估算独立。
#[derive(Default)]
pub struct TokenBudget {
    pub input_limit: Option<u64>,
}

impl TokenBudget {
    pub fn check(&self, predicted: u64) -> Result<u64, String> {
        if let Some(limit) = self.input_limit {
            if predicted > limit {
                return Err(format!("Estimated input token budget exceeded: {predicted} > {limit}"));
            }
        }
        Ok(predicted)
    }
}

/// 初始化时查询一次并保存容量与计算结果。切换模型或策略时重新创建。
pub struct ModelBudget {
    pub limits: crate::ModelLimits,
    pub output_tokens: u64,
    pub margin: u64,
    pub input_limit: u64,
}

impl ModelBudget {
    pub fn new(model: &impl crate::Model, requested_output: u64, margin_percent: u8) -> Result<Self, String> {
        Self::new_cancellable(model, requested_output, margin_percent, &crate::CancellationToken::default())
    }

    pub fn new_cancellable(model: &impl crate::Model, requested_output: u64, margin_percent: u8,
        cancel: &crate::CancellationToken) -> Result<Self, String> {
        if margin_percent >= 100 { return Err("Invalid margin percentage".into()); }
        let limits = model.limits_cancellable(cancel)?;
        let output_tokens = requested_output.min(limits.max_output_tokens);
        let margin = (u128::from(limits.context_window) * u128::from(margin_percent) / 100) as u64;
        let input_limit = limits.input_budget(output_tokens, margin)?;
        Ok(Self { limits, output_tokens, margin, input_limit })
    }
}

#[cfg(test)]
mod model_budget_tests {
    use super::*;
    use std::cell::Cell;
    struct CapacityModel(Cell<usize>);
    impl crate::Model for CapacityModel {
        fn limits(&self) -> Result<crate::ModelLimits, String> {
            self.0.set(self.0.get() + 1);
            Ok(crate::ModelLimits { context_window: 1000, max_output_tokens: 200 })
        }
        fn reply(&mut self, _: &[Message], _: &[crate::Tool]) -> Result<crate::ModelResponse, String> {
            panic!("Budget discovery must not generate a reply")
        }
    }
    #[test]
    fn queries_once_and_retains_calculated_budget() {
        let model = CapacityModel(Cell::new(0));
        let budget = ModelBudget::new(&model, 4096, 10).unwrap();
        assert_eq!((budget.output_tokens, budget.margin, budget.input_limit), (200, 100, 700));
        let check = TokenBudget { input_limit: Some(budget.input_limit) };
        assert!(check.check(700).is_ok());
        assert!(check.check(701).is_err());
        assert_eq!(model.0.get(), 1);
        assert!(ModelBudget::new(&model, 0, 10).is_err());
        assert!(ModelBudget::new(&model, 100, 100).is_err());
    }
}
