use crate::Message;

/// 按 Unicode 字符统计消息字符串字段；不是 token 数或内存字节数。
/// 包括正文、调用 ID、工具名、参数与结果，不含协议包装和工具定义。
pub struct ContextBudget {
    pub max_chars: usize,
}

impl ContextBudget {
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
