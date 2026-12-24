//! OpenAI 兼容 Chat Completions 的最小文本子集。
//! 只转换 JSON，不发送请求。每轮支持一个文本工具调用，支持文本流式解析，支持单个流式工具调用，不支持图片。

use agent_core::{Message, ModelReply, ModelResponse, Tool};
use serde_json::{json, Value};

/// 将内部消息转换为非流式请求体。
pub fn build_request(model: &str, messages: &[Message]) -> Result<String, String> {
    build_request_with_tools(model, messages, &[])
}

/// 工具参数固定为 {"input": "文本"}，在协议边界与核心的文本参数互转。
pub fn build_request_with_tools(model: &str, messages: &[Message], tools: &[Tool]) -> Result<String, String> {
    let mut request = prompt_fields(messages, tools)?;
    request["model"] = json!(model);
    request["stream"] = json!(false);
    if !tools.is_empty() {
        request["parallel_tool_calls"] = json!(false);
    }
    Ok(request.to_string())
}

/// 用实际消息和工具的序列化长度粗估，服务端聊天模板可能不同。
pub fn estimate_prompt(messages: &[Message], tools: &[Tool]) -> Result<u64, String> {
    let fields = prompt_fields(messages, tools)?;
    Ok(agent_core::context::estimate_tokens(&fields.to_string()) as u64)
}

fn prompt_fields(messages: &[Message], tools: &[Tool]) -> Result<Value, String> {
    let mut chat_messages = Vec::new();
    let mut pending: Option<(&str, &str)> = None;

    for message in messages {
        let value = match message {
            Message::System(text) if pending.is_none() => json!({"role": "system", "content": text}),
            Message::User(text) if pending.is_none() => json!({"role": "user", "content": text}),
            Message::Assistant(text) if pending.is_none() => json!({"role": "assistant", "content": text}),
            Message::ToolCall { id, name, arguments } if pending.is_none() && !id.is_empty() => {
                pending = Some((id, name));
                json!({"role": "assistant", "content": null, "tool_calls": [{
                    "id": id, "type": "function", "function": {
                        "name": name, "arguments": json!({"input": arguments}).to_string()
                    }
                }]})
            }
            Message::ToolResult { id, name, result } if pending == Some((id.as_str(), name.as_str())) => {
                pending = None;
                let content = match result {
                    Ok(text) => json!({"ok": true, "output": text}),
                    Err(error) => json!({"ok": false, "error": error}),
                };
                json!({"role": "tool", "tool_call_id": id, "content": content.to_string()})
            }
            _ => return Err("Invalid tool call/result history".to_owned()),
        };
        chat_messages.push(value);
    }
    if pending.is_some() {
        return Err("Tool call is missing its result".to_owned());
    }

    let mut request = json!({
        "messages": chat_messages,
    });
    if !tools.is_empty() {
        request["tools"] = tools.iter().map(|tool| json!({
            "type": "function", "function": {
                "name": tool.name, "description": tool.description,
                "parameters": {"type": "object", "properties": {"input": {"type": "string"}},
                    "required": ["input"], "additionalProperties": false}
            }
        })).collect();
    }
    Ok(request)
}

/// 只接受正常结束的完整文本回答，其他结果明确报错。
pub fn parse_response(body: &str) -> Result<ModelResponse, String> {
    let mut response = parse_reply(body)?;
    let value: Value = serde_json::from_str(body).map_err(|_| "Invalid response JSON")?;
    response.usage = match value.get("usage").filter(|v| !v.is_null()) {
        None => None,
        Some(usage) => Some(agent_core::TokenUsage {
            input_tokens: usage["prompt_tokens"].as_u64().ok_or("Invalid prompt_tokens")?,
            output_tokens: usage["completion_tokens"].as_u64().ok_or("Invalid completion_tokens")?,
        }),
    };
    Ok(response)
}

fn parse_reply(body: &str) -> Result<ModelResponse, String> {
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
    let message = &choice["message"];
    if message["role"] != "assistant" {
        return Err("Expected an assistant message".to_owned());
    }
    if !message["refusal"].is_null() {
        return Err("Model refused the request".to_owned());
    }

    if !message["function_call"].is_null() {
        return Err("Legacy function_call is not supported".to_owned());
    }
    if choice["finish_reason"] == "tool_calls" {
        let calls = message["tool_calls"].as_array().ok_or("Missing tool calls")?;
        if calls.len() != 1 {
            return Err("Expected exactly one tool call".to_owned());
        }
        let call = &calls[0];
        if call["type"] != "function" {
            return Err("Expected a function tool call".to_owned());
        }
        let id = call["id"].as_str().filter(|v| !v.is_empty()).ok_or("Missing tool call ID")?;
        let name = call["function"]["name"].as_str().filter(|v| !v.is_empty()).ok_or("Missing tool name")?;
        let arguments: Value = serde_json::from_str(call["function"]["arguments"].as_str()
            .ok_or("Missing tool arguments")?).map_err(|_| "Invalid tool arguments JSON")?;
        let object = arguments.as_object().ok_or("Expected tool arguments object")?;
        if object.len() != 1 {
            return Err("Expected only the input argument".to_owned());
        }
        let input = arguments["input"].as_str().ok_or("Expected string input")?;
        return Ok(ModelReply::CallTool { id: id.to_owned(), name: name.to_owned(), arguments: input.to_owned() }.into());
    }
    if choice["finish_reason"] != "stop" || !message["tool_calls"].is_null() {
        return Err("Response did not finish with a final answer".to_owned());
    }

    let text = message["content"]
        .as_str()
        .ok_or("Missing text content")?;
    Ok(ModelReply::FinalAnswer(text.to_owned()).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_is_optional_and_validated() {
        let mut body = json!({"choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "ok"}}]});
        assert_eq!(parse_response(&body.to_string()).unwrap().usage, None);
        body["usage"] = json!({"prompt_tokens": 750, "completion_tokens": 120});
        assert_eq!(parse_response(&body.to_string()).unwrap().usage, Some(agent_core::TokenUsage { input_tokens: 750, output_tokens: 120 }));
        body["usage"]["prompt_tokens"] = json!(-1);
        assert!(parse_response(&body.to_string()).is_err());
    }

    fn tool_response(calls: Value) -> String {
        json!({"choices": [{"finish_reason": "tool_calls", "message": {
            "role": "assistant", "content": null, "tool_calls": calls
        }}]}).to_string()
    }

    fn call() -> Value {
        json!({"id": "call_read_1", "type": "function", "function": {
            "name": "read_page", "arguments": "{\"input\":\"current\"}"
        }})
    }

    #[test]
    fn second_run_request_preserves_first_run_tool_history() {
        struct RecordingModel {
            requests: Vec<Value>,
        }

        impl agent_core::Model for RecordingModel {
            fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelResponse, String> {
                let body = build_request_with_tools("demo", messages, tools)?;
                self.requests.push(serde_json::from_str(&body).unwrap());
                if self.requests.len() == 1 {
                    return parse_response(&tool_response(json!([call()])));
                }
                parse_response(r#"{"choices":[{"finish_reason":"stop","message":{
                    "role":"assistant","content":"The page is Home"
                }}]}"#)
            }
        }

        let mut model = RecordingModel { requests: Vec::new() };
        let tools = [Tool {
            name: "read_page", description: "Read page",
            execute: |input| {
                assert_eq!(input, "current");
                Ok("Home".into())
            },
        }];
        let messages = vec![
            Message::System("Answer using tool results.".into()),
            Message::User("Read page".into()),
        ];
        let mut session = agent_core::Session::new(messages);
        agent_core::run(&mut session, &mut model, &tools, 2, &agent_core::context::ContextBudget { max_chars: 10000 }).unwrap();
        session.messages.push(Message::User("What page did you read?".into()));
        agent_core::run(&mut session, &mut model, &tools, 1, &agent_core::context::ContextBudget { max_chars: 10000 }).unwrap();

        assert_eq!(model.requests.len(), 3);
        let follow_up = &model.requests[2];
        assert_eq!(follow_up["messages"], json!([
            {"role": "system", "content": "Answer using tool results."},
            {"role": "user", "content": "Read page"},
            {"role": "assistant", "content": null, "tool_calls": [call()]},
            {"role": "tool", "tool_call_id": "call_read_1",
             "content": json!({"ok": true, "output": "Home"}).to_string()},
            {"role": "assistant", "content": "The page is Home"},
            {"role": "user", "content": "What page did you read?"}
        ]));
        assert_eq!(follow_up["tools"], model.requests[0]["tools"]);
        assert_eq!(session.messages.last(), Some(&Message::Assistant("The page is Home".into())));
    }

    #[test]
    fn tool_protocol_round_trip_preserves_id_arguments_and_result() {
        let reply = parse_response(&tool_response(json!([call()]))).unwrap();
        let ModelReply::CallTool { id, name, arguments } = reply.reply else { panic!("Expected tool call") };
        assert_eq!(arguments, "current");
        let tools = [Tool { name: "read_page", description: "Read page", execute: |_| Ok("Home".into()) }];
        for result in [Ok("Home".to_owned()), Err("Disconnected".to_owned())] {
            let messages = [Message::User("Read page".into()),
                Message::ToolCall { id: id.clone(), name: name.clone(), arguments: arguments.clone() },
                Message::ToolResult { id: id.clone(), name: name.clone(), result: result.clone() }];
            let request: Value = serde_json::from_str(&build_request_with_tools("demo", &messages, &tools).unwrap()).unwrap();
            assert_eq!(request["tools"][0]["function"]["parameters"]["required"], json!(["input"]));
            assert_eq!(request["messages"][1]["tool_calls"][0], call());
            assert_eq!(request["messages"][2]["tool_call_id"], "call_read_1");
            let content: Value = serde_json::from_str(request["messages"][2]["content"].as_str().unwrap()).unwrap();
            assert_eq!(content["ok"], result.is_ok());
        }
    }

    #[test]
    fn ambiguous_and_invalid_tool_calls_are_rejected() {
        let mut missing_id = call(); missing_id.as_object_mut().unwrap().remove("id");
        let mut bad_json = call(); bad_json["function"]["arguments"] = json!("not json");
        let mut wrong_type = call(); wrong_type["function"]["arguments"] = json!("{\"input\":42}");
        for calls in [json!([call(), call()]), json!([missing_id]), json!([bad_json]), json!([wrong_type])] {
            assert!(parse_response(&tool_response(calls)).is_err());
        }
        let messages = [Message::ToolCall { id: "one".into(), name: "read_page".into(), arguments: "current".into() },
            Message::ToolResult { id: "two".into(), name: "read_page".into(), result: Ok("Home".into()) }];
        assert!(build_request("demo", &messages).is_err());
    }

    #[test]
    fn request_preserves_roles_order_and_special_characters() {
        let messages = [
            Message::System("根据工具结果回答，不要猜测。".to_owned()),
            Message::User("你好，\"模型\"\n".to_owned()),
            Message::Assistant("你好".to_owned()),
            Message::User("继续".to_owned()),
        ];
        let body = build_request("example-model", &messages).unwrap();
        let request: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(request, json!({
            "model": "example-model", "stream": false,
            "messages": [
                {"role": "system", "content": "根据工具结果回答，不要猜测。"},
                {"role": "user", "content": "你好，\"模型\"\n"},
                {"role": "assistant", "content": "你好"},
                {"role": "user", "content": "继续"},
            ],
        }));
    }

    #[test]
    fn complete_text_becomes_final_answer() {
        let body = r#"{"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"你好"}}]}"#;
        match parse_response(body).unwrap().reply {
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
            id: "call_1".to_owned(),
            name: "read_page".to_owned(), arguments: String::new(),
        }];
        assert!(build_request("example-model", &messages).is_err());
    }
}

/// /models 的容量扩展不是所有 OpenAI 兼容服务都支持；缺失时明确报错。
pub fn parse_model_limits(body: &str, model: &str) -> Result<agent_core::ModelLimits, String> {
    let value: Value = serde_json::from_str(body).map_err(|_| "Invalid models JSON")?;
    let entries = value["data"].as_array().ok_or("Missing models data")?;
    let mut matching = entries.iter().filter(|entry| entry["id"].as_str() == Some(model));
    let entry = matching.next().ok_or("Model not found in metadata")?;
    if matching.next().is_some() { return Err("Duplicate model metadata".into()); }
    let positive = |key: &str| entry[key].as_u64().filter(|v| *v > 0)
        .ok_or_else(|| format!("Missing or invalid model metadata: {key}"));
    Ok(agent_core::ModelLimits {
        context_window: positive("context_window")?,
        max_output_tokens: positive("max_output_tokens")?,
    })
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    #[test]
    fn exact_model_and_explicit_capabilities_are_required() {
        let body = r#"{"data":[{"id":"demo","context_window":1000,"max_output_tokens":200}]}"#;
        assert_eq!(parse_model_limits(body, "demo").unwrap().context_window, 1000);
        assert!(parse_model_limits(body, "other").is_err());
        assert!(parse_model_limits(r#"{"data":[{"id":"demo"}]}"#, "demo").is_err());
    }
}

pub mod streaming;
