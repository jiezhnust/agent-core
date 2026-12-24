//! Shared blocking HTTP/SSE model transport for desktop and native hosts.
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
        let mut body: serde_json::Value = serde_json::from_str(&openai::build_request_with_tools(&self.model, messages, tools)?).map_err(|_| "Invalid request JSON")?;
        body["stream"] = true.into();
        body["stream_options"] = serde_json::json!({"include_usage":true});
        body["max_tokens"] = self.output_tokens.into();
        let response = self.client.post(&self.url).bearer_auth(&self.api_key)
            .header("Content-Type", "application/json").body(body.to_string()).send()
            .map_err(|_| "Model streaming HTTP request failed")?;
        if !response.status().is_success() { return Err(format!("Model HTTP status: {}", response.status())); }
        if !response.headers().get("content-type").and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("text/event-stream")) {
            return Err("Expected text/event-stream response".into());
        }
        read_sse(response, on_text)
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


/// Decode bytes independently from HTTP; model-specific events stay in the adapter.
fn read_sse(mut reader: impl std::io::Read, on_text: &mut dyn FnMut(&str)) -> Result<ModelResponse, String> {
    use eventsource_stream::Eventsource;
    use futures::StreamExt;
    let chunks = std::iter::from_fn(move || {
        let mut buffer = vec![0u8; 4096];
        match reader.read(&mut buffer) {
            Ok(0) => None,
            Ok(n) => { buffer.truncate(n); Some(Ok(buffer)) }
            Err(error) => Some(Err(error)),
        }
    });
    let mut events = futures::stream::iter(chunks).eventsource();
    let mut parser = openai::streaming::ResponseStream::default();
    while let Some(event) = futures::executor::block_on(events.next()) {
        let event = event.map_err(|_| "Failed to read SSE event")?;
        if parser.push(&event.data, on_text)? { break; }
    }
    parser.finish()
}

#[cfg(test)]
mod streaming_tests {
    use super::*;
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

    const FIRST: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"你好\"},\"finish_reason\":null}]}\n\n";
    const END: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":8,\"completion_tokens\":2}}\n\ndata: [DONE]\n\n";

    #[test]
    fn http_stream_delivers_text_before_server_finishes_and_records_usage() {
        use std::io::{BufRead, Read, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/chat/completions", listener.local_addr().unwrap());
        let (sent, received) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut reader = std::io::BufReader::new(socket.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" { break; }
                if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse::<usize>().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["stream"], true);
            assert_eq!(body["stream_options"]["include_usage"], true);
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n").unwrap();
            socket.write_all(FIRST.as_bytes()).unwrap();
            socket.flush().unwrap();
            // No sleeps: the server withholds completion until the callback ran.
            received.recv_timeout(Duration::from_secs(5)).unwrap();
            socket.write_all(END.as_bytes()).unwrap();
        });
        let mut model = HttpModel::new(url, "test-key".into(), "test-model".into()).unwrap();
        model.client = Client::builder().no_proxy().timeout(Duration::from_secs(10)).build().unwrap();
        let mut deltas = String::new();
        let result = model.stream(&[Message::User("hi".into())], &[], &mut |text| {
            deltas.push_str(text);
            sent.send(()).unwrap();
        });
        server.join().unwrap();
        let response = result.unwrap();
        assert_eq!(deltas, "你好");
        assert_eq!(response.reply, agent_core::ModelReply::FinalAnswer(deltas));
        assert_eq!(response.usage, Some(agent_core::TokenUsage { input_tokens: 8, output_tokens: 2 }));
    }

    #[test]
    fn truncated_or_broken_stream_reports_error_after_partial_text() {
        use std::io::{self, Read};
        struct Broken { first: bool }
        impl Read for Broken {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if !self.first { return Err(io::Error::new(io::ErrorKind::ConnectionReset, "test")); }
                self.first = false;
                buffer[..FIRST.len()].copy_from_slice(FIRST.as_bytes());
                Ok(FIRST.len())
            }
        }
        for broken in [false, true] {
            let reader: Box<dyn Read> = if broken { Box::new(Broken { first: true }) }
                else { Box::new(std::io::Cursor::new(FIRST.as_bytes())) };
            let mut partial = String::new();
            assert!(read_sse(reader, &mut |text| partial.push_str(text)).is_err());
            assert_eq!(partial, "你好");
        }
    }
}
