//! 桌面宿主：负责配置与 HTTP，复用核心循环和共享协议转换。
use agent_core::{providers::openai, run, Message, Model, ModelReply, Tool};
use reqwest::blocking::Client;
use std::{env, time::Duration};

struct HttpModel {
    client: Client,
    url: String,
    api_key: String,
    model: String,
}

impl Model for HttpModel {
    fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelReply, String> {
        if !tools.is_empty() {
            return Err("This example supports text only".to_owned());
        }
        let body = openai::build_request(&self.model, messages)?;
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
    };
    let task = env::args().nth(1).unwrap_or_else(|| "请用一句话解释什么是 Agent。".to_owned());
    let messages = run(&task, &mut model, &[], 1)?;
    if let Some(Message::Assistant(answer)) = messages.last() {
        println!("{answer}");
    }
    Ok(())
}
