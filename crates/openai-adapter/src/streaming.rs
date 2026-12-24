//! 仅解释 SSE data 中的模型 JSON；SSE 分帧由宿主复用通用库。
use serde_json::{json, Value};
use agent_core::ModelResponse;

#[derive(Default)]
struct ToolCall {
    id: String,
    name: String,
    arguments: String,
    function_type: bool,
}

#[derive(Default)]
pub struct ResponseStream {
    text: String,
    call: Option<ToolCall>,
    finish_reason: Option<String>,
    usage: Option<Value>,
    stopped: bool,
    done: bool,
}
impl ResponseStream {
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
        if delta.contains_key("function_call") { return Err("Legacy function_call is not supported".into()); }
        if let Some(calls) = delta.get("tool_calls").filter(|v| !v.is_null()) {
            let calls = calls.as_array().ok_or("Invalid tool call delta")?;
            if calls.len() != 1 || calls[0]["index"] != 0 {
                return Err("Expected exactly one streamed tool call at index 0".into());
            }
            let fragment = &calls[0];
            let call = self.call.get_or_insert_with(ToolCall::default);
            if let Some(kind) = fragment.get("type") {
                if kind != "function" { return Err("Expected function tool call".into()); }
                call.function_type = true;
            }
            if let Some(id) = fragment.get("id") {
                call.id.push_str(id.as_str().ok_or("Invalid tool call ID fragment")?);
            }
            if let Some(function) = fragment.get("function") {
                let function = function.as_object().ok_or("Invalid function delta")?;
                if let Some(name) = function.get("name") {
                    call.name.push_str(name.as_str().ok_or("Invalid tool name fragment")?);
                }
                if let Some(arguments) = function.get("arguments") {
                    call.arguments.push_str(arguments.as_str().ok_or("Invalid argument fragment")?);
                }
            }
        }
        if delta.get("refusal").is_some_and(|v| !v.is_null()) { return Err("Model refusal".into()); }
        if let Some(content) = delta.get("content").filter(|v| !v.is_null()) {
            let text = content.as_str().ok_or("Invalid text delta")?;
            self.text.push_str(text);
            on_text(text);
        }
        if let Some(reason) = choice.get("finish_reason").filter(|v| !v.is_null()) {
            let expected = if self.call.is_some() { "tool_calls" } else { "stop" };
            if reason != expected { return Err("Incomplete or unsupported stream finish reason".into()); }
            self.finish_reason = Some(expected.into());
            self.stopped = true;
        }
        Ok(false)
    }
    pub fn finish(self) -> Result<ModelResponse, String> {
        if !self.done { return Err("Model stream interrupted before completion".into()); }
        let mut message = json!({"role":"assistant","content":self.text});
        if let Some(call) = self.call {
            if !call.function_type { return Err("Missing function tool type".into()); }
            message["tool_calls"] = json!([{"id":call.id,"type":"function","function":{"name":call.name,"arguments":call.arguments}}]);
        }
        super::parse_response(&json!({"choices":[{"message":message,"finish_reason":self.finish_reason}],"usage":self.usage}).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_usage_and_completion_are_assembled() {
        let mut stream = ResponseStream::default();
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
        assert!(ResponseStream::default().finish().is_err());
        assert!(ResponseStream::default().push("[DONE]", &mut |_| {}).is_err());
        assert!(ResponseStream::default().push(r#"{"choices":[{"index":0,"delta":{},"finish_reason":"length"}]}"#, &mut |_| {}).is_err());
    }
}

#[cfg(test)]
mod tool_tests {
    use super::*;
    fn delta(stream: &mut ResponseStream, call: Value) -> Result<bool, String> {
        stream.push(&json!({"choices":[{"index":0,"delta":{"tool_calls":[call]},"finish_reason":null}]}).to_string(), &mut |_| {})
    }
    fn complete(mut stream: ResponseStream) -> Result<ModelResponse, String> {
        stream.push(r#"{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#, &mut |_| {})?;
        stream.push("[DONE]", &mut |_| {})?;
        stream.finish()
    }
    #[test]
    fn fragments_produce_one_validated_call() {
        let mut stream = ResponseStream::default();
        delta(&mut stream, json!({"index":0,"id":"call_","type":"function","function":{"name":"read_","arguments":"{\"input\":"}})).unwrap();
        delta(&mut stream, json!({"index":0,"id":"1","function":{"name":"page","arguments":"\"current\"}"}})).unwrap();
        assert_eq!(complete(stream).unwrap().reply, agent_core::ModelReply::CallTool { id:"call_1".into(),name:"read_page".into(),arguments:"current".into() });
    }
    #[test]
    fn rejects_parallel_calls_and_incomplete_arguments() {
        let mut stream = ResponseStream::default();
        assert!(delta(&mut stream, json!({"index":1})).is_err());
        let mut stream = ResponseStream::default();
        delta(&mut stream, json!({"index":0,"id":"1","type":"function","function":{"name":"read","arguments":"{"}})).unwrap();
        assert!(complete(stream).is_err());
        let mut stream = ResponseStream::default();
        delta(&mut stream, json!({"index":0,"type":"function","function":{"name":"read","arguments":"{\"input\":\"current\"}"}})).unwrap();
        assert!(complete(stream).is_err());
    }
}
