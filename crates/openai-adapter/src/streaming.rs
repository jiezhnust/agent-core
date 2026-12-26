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
    calls: std::collections::BTreeMap<u64, ToolCall>,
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
            for fragment in calls {
                let index = fragment["index"].as_u64().ok_or("Invalid tool call index")?;
                let call = self.calls.entry(index).or_default();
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
        }
        if delta.get("refusal").is_some_and(|v| !v.is_null()) { return Err("Model refusal".into()); }
        if let Some(content) = delta.get("content").filter(|v| !v.is_null()) {
            let text = content.as_str().ok_or("Invalid text delta")?;
            self.text.push_str(text);
            on_text(text);
        }
        if let Some(reason) = choice.get("finish_reason").filter(|v| !v.is_null()) {
            let expected = if !self.calls.is_empty() { "tool_calls" } else { "stop" };
            if reason != expected { return Err("Incomplete or unsupported stream finish reason".into()); }
            self.finish_reason = Some(expected.into());
            self.stopped = true;
        }
        Ok(false)
    }
    pub fn finish(self) -> Result<ModelResponse, String> {
        if !self.done { return Err("Model stream interrupted before completion".into()); }
        let mut message = json!({"role":"assistant","content":self.text});
        if !self.calls.is_empty() {
            let mut calls = Vec::with_capacity(self.calls.len());
            for (expected, (index, call)) in self.calls.into_iter().enumerate() {
                if index != expected as u64 { return Err("Missing streamed tool call index".into()); }
                if !call.function_type { return Err("Missing function tool type".into()); }
                calls.push(json!({"id":call.id,"type":"function","function":{"name":call.name,"arguments":call.arguments}}));
            }
            message["tool_calls"] = json!(calls);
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
        assert_eq!(complete(stream).unwrap().reply, agent_core::ModelReply::ToolCalls(vec![agent_core::ToolCall { id:"call_1".into(),name:"read_page".into(),arguments:"current".into() }]));
    }
    #[test]
    fn rejects_invalid_indices_and_incomplete_arguments() {
        let mut stream = ResponseStream::default();
        assert!(delta(&mut stream, json!({"index":-1})).is_err());
        let mut stream = ResponseStream::default();
        delta(&mut stream, json!({"index":0,"id":"1","type":"function","function":{"name":"read","arguments":"{"}})).unwrap();
        assert!(complete(stream).is_err());
        let mut stream = ResponseStream::default();
        delta(&mut stream, json!({"index":0,"type":"function","function":{"name":"read","arguments":"{\"input\":\"current\"}"}})).unwrap();
        assert!(complete(stream).is_err());
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    use agent_core::{Message, Model, ModelReply, Tool};

    fn push_calls(stream: &mut ResponseStream, calls: Value) {
        stream.push(&json!({"choices":[{"index":0,"delta":{"tool_calls":calls},"finish_reason":null}]}).to_string(),
            &mut |_| panic!("Tool fragments must not be emitted as text")).unwrap();
    }
    fn end(stream: &mut ResponseStream) {
        stream.push(r#"{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#, &mut |_| {}).unwrap();
        stream.push("[DONE]", &mut |_| {}).unwrap();
    }
    fn interleaved() -> ResponseStream {
        let mut stream = ResponseStream::default();
        // Two calls in one delta, deliberately arriving out of index order.
        push_calls(&mut stream, json!([
            {"index":1,"id":"b","type":"function","function":{"name":"re","arguments":"{\"input\":"}},
            {"index":0,"id":"a","type":"function","function":{"name":"re","arguments":"{\"input\":"}}
        ]));
        push_calls(&mut stream, json!([{"index":1,"function":{"name":"ad","arguments":"\"second\"}"}}]));
        push_calls(&mut stream, json!([{"index":0,"function":{"name":"ad","arguments":"\"first\"}"}}]));
        stream
    }
    #[test]
    fn interleaved_calls_run_through_core_and_results_return_together() {
        struct StreamModel(usize);
        impl Model for StreamModel {
            fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelResponse, String> {
                self.0 += 1;
                if self.0 == 1 {
                    let mut stream = interleaved();
                    stream.push(r#"{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#, &mut |_| {})?;
                    stream.push(r#"{"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":30}}"#, &mut |_| {})?;
                    stream.push("[DONE]", &mut |_| {})?;
                    let response = stream.finish()?;
                    assert_eq!(response.usage, Some(agent_core::TokenUsage { input_tokens:100, output_tokens:30 }));
                    return Ok(response);
                }
                let request: Value = serde_json::from_str(&crate::build_request_with_tools("demo", messages, tools)?).unwrap();
                assert_eq!(request["parallel_tool_calls"], true);
                let calls = &request["messages"][1]["tool_calls"];
                assert_eq!(calls.as_array().unwrap().len(), 2);
                assert_eq!(calls[0]["id"], "a");
                assert_eq!(calls[1]["id"], "b");
                for (index, id, text) in [(2,"a","first"),(3,"b","second")] {
                    assert_eq!(request["messages"][index]["tool_call_id"], id);
                    let result: Value = serde_json::from_str(request["messages"][index]["content"].as_str().unwrap()).unwrap();
                    assert_eq!(result, json!({"ok":true,"output":text}));
                }
                Ok(ModelReply::FinalAnswer("done".into()).into())
            }
        }
        let mut tools = [Tool { name:"read", description:"Read", execute: Box::new(|input: &str| Ok(input.into()))}];
        let mut session = agent_core::Session::new(vec![Message::User("Read both".into())]);
        let mut model = StreamModel(0);
        agent_core::run(&mut session, &mut model, &mut tools, 2, &agent_core::context::ContextBudget { max_chars:10000 }).unwrap();
        assert_eq!(model.0, 2);
        assert_eq!(session.messages.last(), Some(&Message::Assistant("done".into())));
    }
    #[test]
    fn truncated_batch_never_produces_a_reply() {
        assert!(interleaved().finish().is_err());
        let mut stream = interleaved();
        stream.push(r#"{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#, &mut |_| {}).unwrap();
        assert!(stream.finish().is_err(), "Missing DONE must reject the batch");
    }
    #[test]
    fn incomplete_or_invalid_member_rejects_entire_batch() {
        for invalid in [
            json!({"index":1,"id":"a","type":"function","function":{"name":"read","arguments":"{\"input\":\"x\"}"}}),
            json!({"index":1,"id":"b","type":"function","function":{"name":"read","arguments":"{"}}),
            json!({"index":1,"id":"b","function":{"name":"read","arguments":"{\"input\":\"x\"}"}}),
            json!({"index":2,"id":"b","type":"function","function":{"name":"read","arguments":"{\"input\":\"x\"}"}}),
        ] {
            let mut stream = ResponseStream::default();
            push_calls(&mut stream, json!([
                {"index":0,"id":"a","type":"function","function":{"name":"read","arguments":"{\"input\":\"x\"}"}},
                invalid
            ]));
            end(&mut stream);
            assert!(stream.finish().is_err());
        }
        for index in [Value::Null, json!(-1), json!(0.5), json!("0")] {
            let mut stream = ResponseStream::default();
            assert!(stream.push(&json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":index}]}}]}).to_string(), &mut |_| {}).is_err());
        }
    }
}
