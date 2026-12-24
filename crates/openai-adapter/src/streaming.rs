//! 仅解释 SSE data 中的模型 JSON；SSE 分帧由宿主复用通用库。
use serde_json::{json, Value};
use agent_core::ModelResponse;

#[derive(Default)]
pub struct TextStream {
    text: String,
    usage: Option<Value>,
    stopped: bool,
    done: bool,
}
impl TextStream {
    pub fn push(&mut self, data: &str, on_text: &mut dyn FnMut(&str)) -> Result<bool, String> {
        if self.done { return Err("Event after stream completion".into()); }
        if data == "[DONE]" {
            if !self.stopped { return Err("Stream ended without stop reason".into()); }
            self.done = true;
            return Ok(true);
        }
        let value: Value = serde_json::from_str(data).map_err(|_| "Invalid streaming JSON")?;
        if value.get("error").is_some() { return Err("Model streaming error".into()); }
        if let Some(usage) = value.get("usage").filter(|v| !v.is_null()) { self.usage = Some(usage.clone()); }
        let choices = value["choices"].as_array().ok_or("Missing streaming choices")?;
        if choices.is_empty() { return Ok(false); }
        if choices.len() != 1 || choices[0]["index"] != 0 { return Err("Unsupported streaming choices".into()); }
        if self.stopped { return Err("Choice after stop reason".into()); }
        let choice = &choices[0];
        let delta = choice["delta"].as_object().ok_or("Missing streaming delta")?;
        if delta.contains_key("tool_calls") || delta.contains_key("function_call") {
            return Err("Streaming tool calls are not supported yet".into());
        }
        if delta.get("refusal").is_some_and(|v| !v.is_null()) { return Err("Model refusal".into()); }
        if let Some(content) = delta.get("content").filter(|v| !v.is_null()) {
            let text = content.as_str().ok_or("Invalid text delta")?;
            self.text.push_str(text);
            on_text(text);
        }
        if let Some(reason) = choice.get("finish_reason").filter(|v| !v.is_null()) {
            if reason != "stop" { return Err("Incomplete or unsupported stream finish reason".into()); }
            self.stopped = true;
        }
        Ok(false)
    }
    pub fn finish(self) -> Result<ModelResponse, String> {
        if !self.done { return Err("Model stream interrupted before completion".into()); }
        super::parse_response(&json!({"choices":[{"message":{"role":"assistant","content":self.text},"finish_reason":"stop"}],"usage":self.usage}).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_usage_and_completion_are_assembled() {
        let mut stream = TextStream::default();
        let mut text = String::new();
        for content in ["你", "好"] {
            stream.push(&json!({"choices":[{"index":0,"delta":{"content":content},"finish_reason":null}]}).to_string(), &mut |s| text.push_str(s)).unwrap();
        }
        stream.push(r#"{"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#, &mut |_| {}).unwrap();
        stream.push(r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":2}}"#, &mut |_| {}).unwrap();
        assert!(stream.push("[DONE]", &mut |_| {}).unwrap());
        let response = stream.finish().unwrap();
        assert_eq!(text, "你好");
        assert_eq!(response.reply, agent_core::ModelReply::FinalAnswer(text));
        assert_eq!(response.usage.unwrap().input_tokens, 10);
    }
    #[test]
    fn premature_or_invalid_completion_is_rejected() {
        assert!(TextStream::default().finish().is_err());
        assert!(TextStream::default().push("[DONE]", &mut |_| {}).is_err());
        assert!(TextStream::default().push(r#"{"choices":[{"index":0,"delta":{},"finish_reason":"length"}]}"#, &mut |_| {}).is_err());
    }
}
