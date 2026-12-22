//! 桌面宿主：负责配置与 HTTP，复用核心循环和共享协议转换。
use agent_core::context::ContextBudget;
use agent_core::{run_with_context, Message, Model, ModelResponse, Tool};
use agent_openai_adapter as openai;
use reqwest::blocking::Client;
use std::{env, time::Duration};

struct HttpModel {
    client: Client,
    url: String,
    api_key: String,
    model: String,
    output_tokens: u64,
}

impl Model for HttpModel {
    fn estimate_prompt(&self, messages: &[Message], tools: &[Tool]) -> Result<Option<u64>, String> {
        openai::estimate_prompt(messages, tools).map(Some)
    }

    fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelResponse, String> {
        let body = openai::build_request_with_tools(&self.model, messages, tools)?;
        let mut body: serde_json::Value = serde_json::from_str(&body).map_err(|_| "Invalid request JSON")?;
        body["max_tokens"] = self.output_tokens.into();
        let body = body.to_string();
        let response = self.client.post(&self.url)
            .bearer_auth(&self.api_key)
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .map_err(|_| "Model HTTP request failed or timed out".to_owned())?;
        if !response.status().is_success() {
            // 不输出响应体或请求头，避免服务端回显凭据。
            return Err(format!("Model HTTP status: {}", response.status()));
        }
        let body = response.text().map_err(|_| "Failed to read model response".to_owned())?;
        openai::parse_response(&body)
    }
}

fn required_env(name: &str) -> Result<String, String> {
    env::var(name).ok().filter(|v| !v.trim().is_empty())
        .ok_or_else(|| format!("Set {name} before running this example"))
}

fn main() -> Result<(), String> {
    let mut model = HttpModel {
        client: Client::builder()
            .timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::none())
            .build().map_err(|_| "Failed to create HTTP client".to_owned())?,
        url: required_env("MODEL_API_URL")?,
        api_key: required_env("MODEL_API_KEY")?,
        model: required_env("MODEL_NAME")?,
        output_tokens: 4096,
    };
    let base = model.url.strip_suffix("/chat/completions")
        .ok_or("MODEL_API_URL must end with /chat/completions for metadata discovery")?;
    let response = model.client.get(format!("{base}/models"))
        .bearer_auth(&model.api_key).send().map_err(|_| "Model metadata request failed")?;
    if !response.status().is_success() {
        return Err(format!("Model metadata HTTP status: {}", response.status()));
    }
    let body = response.text().map_err(|_| "Failed to read model metadata")?;
    let limits = openai::parse_model_limits(&body, &model.model)?;
    model.output_tokens = model.output_tokens.min(limits.max_output_tokens);
    let margin = limits.context_window / 10;
    let input_budget = limits.input_budget(model.output_tokens, margin)?;
    println!("Model capacity: window={}, max_output={}", limits.context_window, limits.max_output_tokens);
    println!("Input budget: {input_budget}, reserved_output={}, margin={margin}", model.output_tokens);
    let task = env::args().nth(1).unwrap_or_else(||
        "请调用 read_page 读取当前页面，input 填 current。根据工具结果告诉我页面标题和校验码，不要猜测。".to_owned());
    let tools = [Tool {
        name: "read_page",
        description: "读取当前模拟页面，input 必须为 current，返回标题和校验码。",
        execute: |input| {
            println!("Executing read_page({input:?})");
            if input != "current" {
                return Err("Expected input: current".to_owned());
            }
            Ok("页面标题：首页；校验码：PAGE-7319".to_owned())
        },
    }];
    let mut messages = vec![
        Message::System("你是设备助手。必须根据工具结果回答，不要猜测页面内容。".into()),
        Message::User(task),
    ];
    let budget = ContextBudget { max_chars: 10000 };
    let mut context = agent_core::context::ContextUsage::default();
    context.set_input_budget(Some(input_budget));
    run_with_context(&mut messages, &mut model, &tools, 4, &budget, &mut context, |predicted, usage| {
        println!("Predicted input (rough): {predicted}");
        match usage {
            Some(usage) => println!("Tokens: input={}, output={}", usage.input_tokens, usage.output_tokens),
            None => println!("Tokens: unavailable"),
        }
    })?;
    for message in &messages {
        if let Message::ToolCall { id, name, .. } = message {
            println!("Tool call: {name}, id={id}");
        }
    }
    if let Some(Message::Assistant(answer)) = messages.last() {
        println!("{answer}");
    }
    Ok(())
}
