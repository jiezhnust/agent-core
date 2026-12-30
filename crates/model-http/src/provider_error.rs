const CONTEXT_LIMIT: &str = "Model context limit exceeded";

pub fn classify(error: &str) -> agent_core::ModelErrorKind {
    if error == CONTEXT_LIMIT { agent_core::ModelErrorKind::ContextLimit }
    else { agent_core::ModelErrorKind::Other }
}

pub async fn from_response(mut response: reqwest::Response) -> String {
    let status = response.status();
    let fallback = format!("Model HTTP status: {status}");
    if status.as_u16() != 400 && status.as_u16() != 413 { return fallback; }
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        if body.len() + chunk.len() > 65_536 { return fallback; }
        body.extend_from_slice(&chunk);
    }
    if is_context_error(&body) { CONTEXT_LIMIT.into() } else { fallback }
}

fn is_context_error(body: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else { return false; };
    ["code","type"].iter().any(|field| matches!(value["error"][field].as_str(),
        Some("context_length_exceeded" | "context_window_exceeded" | "max_context_length_exceeded")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::Model;
    #[test]
    fn http_rejections_are_classified_in_sync_and_streaming_paths() {
        use std::io::{BufRead,Read,Write};
        for stream in [false,true] {
            for context in [false,true] {
                let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let address=listener.local_addr().unwrap();
                let worker=std::thread::spawn(move || {
                    let (mut socket,_)=listener.accept().unwrap();
                    socket.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                    let mut reader=std::io::BufReader::new(&mut socket);
                    let mut length=0;
                    loop {
                        let mut line=String::new(); reader.read_line(&mut line).unwrap();
                        if line=="\r\n" {break;}
                        if let Some(value)=line.to_lowercase().strip_prefix("content-length:") {length=value.trim().parse().unwrap();}
                    }
                    reader.read_exact(&mut vec![0;length]).unwrap();
                    drop(reader);
                    let code=if context {"context_length_exceeded"}else{"invalid_request_error"};
                    let body=format!(r#"{{"error":{{"code":"{code}"}}}}"#);
                    write!(socket,"HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                });
                let mut model=crate::HttpModel::new(format!("http://{address}/chat/completions"),"unused".into(),"test".into()).unwrap();
                let error=if stream {model.stream(&[],&[],&mut |_| {}).unwrap_err()} else {model.reply(&[],&[]).unwrap_err()};
                assert_eq!(model.error_kind(&error),if context {agent_core::ModelErrorKind::ContextLimit}else{agent_core::ModelErrorKind::Other});
                worker.join().unwrap();
            }
        }
    }
    #[test]
    fn recognizes_explicit_codes_only() {
        assert!(is_context_error(br#"{"error":{"code":"context_length_exceeded"}}"#));
        assert!(!is_context_error(br#"{"error":{"code":"invalid_api_key","message":"context too long"}}"#));
        assert!(!is_context_error(b"not json"));
        assert_eq!(classify(CONTEXT_LIMIT),agent_core::ModelErrorKind::ContextLimit);
        assert_eq!(classify("Model HTTP status: 400"),agent_core::ModelErrorKind::Other);
    }
}
