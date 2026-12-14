//! OpenAI 兼容 Chat Completions 的最小文本子集。
//! 只转换 JSON，不发送请求。尚不支持工具调用、流式响应或图片。

use crate::{Message, ModelReply};
use serde_json::{json, Value};

/// 将内部消息转换为非流式请求体。
pub fn build_request(model: &str, messages: &[Message]) -> Result<String, String> {
    let mut chat_messages = Vec::new();

    for message in messages {
        let (role, content) = match message {
            Message::User(text) => ("user", text),
            Message::Assistant(text) => ("assistant", text),
            _ => return Err("Tool messages are not supported yet".to_owned()),
        };
        chat_messages.push(json!({ "role": role, "content": content }));
    }

    Ok(json!({
        "model": model,
        "messages": chat_messages,
        "stream": false,
    })
    .to_string())
}

/// 只接受正常结束的完整文本回答，其他结果明确报错。
pub fn parse_response(body: &str) -> Result<ModelReply, String> {
    let response: Value = serde_json::from_str(body).map_err(|error| error.to_string())?;

    if response.get("error").is_some() {
        return Err("Model API returned an error".to_owned());
    }

    let choices = response["choices"]
        .as_array()
        .ok_or("Missing response choices")?;
    if choices.len() != 1 {
        return Err("Expected exactly one response choice".to_owned());
    }

    let choice = &choices[0];
    if choice["finish_reason"] != "stop" {
        return Err("Response did not finish with stop".to_owned());
    }

    let message = &choice["message"];
    if message["role"] != "assistant" {
        return Err("Expected an assistant message".to_owned());
    }
    if message.get("tool_calls").is_some() || message.get("function_call").is_some() {
        return Err("Tool calls are not supported yet".to_owned());
    }
    if !message["refusal"].is_null() {
        return Err("Model refused the request".to_owned());
    }

    let text = message["content"]
        .as_str()
        .ok_or("Missing text content")?;
    Ok(ModelReply::FinalAnswer(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_preserves_roles_order_and_special_characters() {
        let messages = [
            Message::User("你好，\"模型\"\n".to_owned()),
            Message::Assistant("你好".to_owned()),
            Message::User("继续".to_owned()),
        ];
        let body = build_request("example-model", &messages).unwrap();
        let request: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(request, json!({
            "model": "example-model", "stream": false,
            "messages": [
                {"role": "user", "content": "你好，\"模型\"\n"},
                {"role": "assistant", "content": "你好"},
                {"role": "user", "content": "继续"},
            ],
        }));
    }

    #[test]
    fn complete_text_becomes_final_answer() {
        let body = r#"{"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"你好"}}]}"#;
        match parse_response(body).unwrap() {
            ModelReply::FinalAnswer(text) => assert_eq!(text, "你好"),
            _ => panic!("Expected a final answer"),
        }
    }

    #[test]
    fn unsupported_or_incomplete_responses_are_not_final_answers() {
        for body in [
            "{",
            r#"{"error":{"message":"rate limited"}}"#,
            r#"{"choices":[]}"#,
            r#"{"choices":[{"finish_reason":"length","message":{"role":"assistant","content":"partial"}}]}"#,
            r#"{"choices":[{"finish_reason":"tool_calls","message":{"role":"assistant","tool_calls":[]}}]}"#,
            r#"{"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":null}}]}"#,
            r#"{"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"","refusal":"no"}}]}"#,
        ] {
            assert!(parse_response(body).is_err(), "Accepted: {body}");
        }
    }

    #[test]
    fn tool_history_is_not_silently_dropped() {
        let messages = [Message::ToolCall {
            name: "read_page".to_owned(), arguments: String::new(),
        }];
        assert!(build_request("example-model", &messages).is_err());
    }
}
