//! Shared HTTP/SSE integration. Synchronous core API, cancellable async I/O.
use agent_core::{CancellationToken, Message, Model, ModelResponse, Tool};
use agent_openai_adapter as openai;
use reqwest::Client;
use std::time::Duration;
use futures::StreamExt;
mod provider_error;
#[cfg(test)]
mod cancellation_tests;

pub struct HttpModel {
    client: Client,
    runtime: tokio::runtime::Runtime,
    url: String,
    api_key: String,
    model: String,
    output_tokens: u64,
}

// Core stays independent of async runtimes. Polling the atomic signal also
// works when no network bytes arrive, including DNS, headers and metadata.
async fn cancelled(cancel: &CancellationToken) {
    while !cancel.is_cancelled() { tokio::time::sleep(Duration::from_millis(20)).await; }
}

impl HttpModel {
    fn wait<T>(&self, cancel: &CancellationToken,
        operation: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
        cancel.check()?;
        self.runtime.block_on(async {
            tokio::select! {
                biased;
                _ = cancelled(cancel) => Err(agent_core::CANCELLED.into()),
                result = operation => { cancel.check()?; result }
            }
        })
    }

    pub fn new(url: String, api_key: String, model: String) -> Result<Self, String> {
        Ok(Self {
            client: Client::builder().timeout(Duration::from_secs(120))
                .redirect(reqwest::redirect::Policy::none()).build()
                .map_err(|_| "Failed to create HTTP client")?,
            // Keep the I/O driver alive after returning so stream resets and
            // connection cleanup are flushed even before the next request.
            runtime: tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build()
                .map_err(|_| "Failed to create HTTP runtime")?,
            url, api_key, model, output_tokens: 4096,
        })
    }

    pub fn set_output_tokens(&mut self, tokens: u64) { self.output_tokens = tokens; }
}

impl Model for HttpModel {
    fn error_kind(&self, error: &str) -> agent_core::ModelErrorKind { provider_error::classify(error) }
    fn stream(&mut self, messages: &[Message], tools: &[Tool], on_text: &mut dyn FnMut(&str)) -> Result<ModelResponse, String> {
        self.stream_cancellable(messages, tools, &CancellationToken::default(), on_text)
    }

    fn stream_cancellable(&mut self, messages: &[Message], tools: &[Tool], cancel: &CancellationToken,
        on_text: &mut dyn FnMut(&str)) -> Result<ModelResponse, String> {
        cancel.check()?;
        let mut body: serde_json::Value = serde_json::from_str(&openai::build_request_with_tools(&self.model, messages, tools)?)
            .map_err(|_| "Invalid request JSON")?;
        body["stream"] = true.into();
        body["stream_options"] = serde_json::json!({"include_usage":true});
        body["max_tokens"] = self.output_tokens.into();
        self.wait(cancel, async {
            let response = self.client.post(&self.url).bearer_auth(&self.api_key)
                .header("Content-Type", "application/json").body(body.to_string()).send().await
                .map_err(|_| "Model streaming HTTP request failed")?;
            if !response.status().is_success() { return Err(provider_error::from_response(response).await); }
            if !response.headers().get("content-type").and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("text/event-stream")) {
                return Err("Expected text/event-stream response".into());
            }
            use eventsource_stream::Eventsource;
            let mut events = response.bytes_stream().eventsource();
            let mut parser = openai::streaming::ResponseStream::default();
            while let Some(event) = events.next().await {
                cancel.check()?;
                let event = event.map_err(|_| "Failed to read SSE event")?;
                if parser.push(&event.data, on_text)? { break; }
            }
            cancel.check()?;
            parser.finish()
        })
    }

    fn limits(&self) -> Result<agent_core::ModelLimits, String> {
        self.limits_cancellable(&CancellationToken::default())
    }

    fn limits_cancellable(&self, cancel: &CancellationToken) -> Result<agent_core::ModelLimits, String> {
        let base = self.url.strip_suffix("/chat/completions")
            .ok_or("MODEL_API_URL must end with /chat/completions for metadata discovery")?;
        self.wait(cancel, async {
            let response = self.client.get(format!("{base}/models"))
                .bearer_auth(&self.api_key).send().await.map_err(|_| "Model metadata request failed")?;
            if !response.status().is_success() { return Err(format!("Model metadata HTTP status: {}", response.status())); }
            let body = response.text().await.map_err(|_| "Failed to read model metadata")?;
            openai::parse_model_limits(&body, &self.model)
        })
    }

    fn estimate_prompt(&self, messages: &[Message], tools: &[Tool]) -> Result<Option<u64>, String> {
        openai::estimate_prompt(messages, tools).map(Some)
    }

    fn reply(&mut self, messages: &[Message], tools: &[Tool]) -> Result<ModelResponse, String> {
        let body = openai::build_request_with_tools(&self.model, messages, tools)?;
        let mut body: serde_json::Value = serde_json::from_str(&body).map_err(|_| "Invalid request JSON")?;
        body["max_tokens"] = self.output_tokens.into();
        self.wait(&CancellationToken::default(), async {
            let response = self.client.post(&self.url).bearer_auth(&self.api_key)
                .header("Content-Type", "application/json").body(body.to_string()).send().await
                .map_err(|_| "Model HTTP request failed or timed out")?;
            if !response.status().is_success() { return Err(provider_error::from_response(response).await); }
            let body = response.text().await.map_err(|_| "Failed to read model response")?;
            openai::parse_response(&body)
        })
    }
}

/// Decode bytes independently from HTTP; model-specific events stay in the adapter.
#[cfg(test)]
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
