//! 桌面模型接入：HTTP 传输与共享协议转换。
use agent_core::{Message, Model, ModelResponse, Tool};
use agent_openai_adapter as openai;
use reqwest::blocking::Client;
use std::time::Duration;

pub struct HttpModel {
    client: Client,
    url: String,
    api_key: String,
    model: String,
    output_tokens: u64,
}

impl Model for HttpModel {
    fn stream(&mut self, messages: &[Message], tools: &[Tool], on_text: &mut dyn FnMut(&str)) -> Result<ModelResponse, String> {
        use std::io::Read;
        use eventsource_stream::Eventsource;
        use futures::StreamExt;
        if !tools.is_empty() { return Err("Text streaming currently requires no tools".into()); }
        let mut body: serde_json::Value = serde_json::from_str(&openai::build_request(&self.model, messages)?).map_err(|_| "Invalid request JSON")?;
        body["stream"] = true.into();
        body["stream_options"] = serde_json::json!({"include_usage":true});
        body["max_tokens"] = self.output_tokens.into();
        let mut response = self.client.post(&self.url).bearer_auth(&self.api_key)
            .header("Content-Type", "application/json").body(body.to_string()).send()
            .map_err(|_| "Model streaming HTTP request failed")?;
        if !response.status().is_success() { return Err(format!("Model HTTP status: {}", response.status())); }
        if !response.headers().get("content-type").and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("text/event-stream")) {
            return Err("Expected text/event-stream response".into());
        }
        // 阻塞读取产生字节块；复用不绑定 HTTP 客户端的 SSE 库，不自动重连。
        let chunks = std::iter::from_fn(move || {
            let mut buffer = vec![0u8; 4096];
            match response.read(&mut buffer) {
                Ok(0) => None,
                Ok(n) => { buffer.truncate(n); Some(Ok(buffer)) }
                Err(error) => Some(Err(error)),
            }
        });
        let mut events = futures::stream::iter(chunks).eventsource();
        let mut parser = openai::streaming::TextStream::default();
        while let Some(event) = futures::executor::block_on(events.next()) {
            let event = event.map_err(|_| "Failed to read SSE event")?;
            if parser.push(&event.data, on_text)? { break; }
        }
        parser.finish()
    }

    fn limits(&self) -> Result<agent_core::ModelLimits, String> {
        let base = self.url.strip_suffix("/chat/completions")
            .ok_or("MODEL_API_URL must end with /chat/completions for metadata discovery")?;
        let response = self.client.get(format!("{base}/models"))
            .bearer_auth(&self.api_key).send().map_err(|_| "Model metadata request failed")?;
        if !response.status().is_success() {
            return Err(format!("Model metadata HTTP status: {}", response.status()));
        }
        let body = response.text().map_err(|_| "Failed to read model metadata")?;
        openai::parse_model_limits(&body, &self.model)
    }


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

impl HttpModel {
    pub fn new(url: String, api_key: String, model: String) -> Result<Self, String> {
        Ok(Self {
            client: Client::builder()
                .timeout(Duration::from_secs(120))
                .redirect(reqwest::redirect::Policy::none())
                .build().map_err(|_| "Failed to create HTTP client".to_owned())?,
            url, api_key, model, output_tokens: 4096,
        })
    }

    pub fn set_output_tokens(&mut self, tokens: u64) { self.output_tokens = tokens; }
}


#[cfg(test)]
mod streaming_tests {
    use eventsource_stream::Eventsource;
    use futures::StreamExt;
    #[test]
    fn sse_handles_split_utf8_crlf_and_multiline_data() {
        let bytes = ": ping\r\ndata: 你\r\ndata: 好\r\n\r\n".as_bytes();
        let chunks = bytes.iter().map(|b| Ok::<_, std::io::Error>(vec![*b]));
        let events = futures::stream::iter(chunks).eventsource();
        let events = futures::executor::block_on(events.collect::<Vec<_>>());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].as_ref().unwrap().data, "你\n好");
    }
}
