//! Cloud mode by default; explicit `mode: "local"` runs the on-phone agent.
use agent_core::{CancellationToken, CANCELLED};
use serde_json::{json, Value};
use std::time::Duration;

pub fn request(path:&str, agent:&str, input:Option<&str>, cancel:&CancellationToken) -> Option<Result<String,String>> {
    let config:Value = match std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()) {
        Some(value) => value, None => return Some(Err("Missing or invalid agent configuration".into())),
    };
    if config["mode"].as_str() == Some("local") { return None; }
    Some((|| {
        if !matches!(config["mode"].as_str(), None | Some("cloud")) {
            return Err("Agent mode must be cloud or local".into());
        }
        let base = config["serviceUrl"].as_str().filter(|s| !s.is_empty()).ok_or("Missing cloud service URL")?;
        if !base.starts_with("https://") { return Err("Agent service must use HTTPS".into()); }
        let token = config["serviceToken"].as_str().filter(|s| !s.is_empty()).ok_or("Missing service token")?;
        crate::agents::definition(agent)?;
        let pem = config["serviceCaPem"].as_str().ok_or("Missing service trust certificate")?;
        let cert = reqwest::Certificate::from_pem(pem.as_bytes()).map_err(|_| "Invalid service certificate")?;
        let client = reqwest::Client::builder().add_root_certificate(cert)
            .redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(if input.is_some() { 330 } else { 30 }))
            .build().map_err(|_| "Cannot create service client")?;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| "Cannot create service runtime")?;
        cancel.check()?;
        runtime.block_on(async {
            let operation = async {
                let response = match input {
                    Some(text) => client.post(format!("{base}/chat")).bearer_auth(token)
                        .header("Content-Type","application/json")
                        .body(json!({"agent":agent,"input":text}).to_string()).send().await,
                    None => client.get(format!("{base}/history/{agent}")).bearer_auth(token).send().await,
                }.map_err(|error| if error.is_timeout() {
                    "云端请求超时。请先查看手机状态，不要重复发送可能已经执行的任务。"
                } else if error.is_connect() {
                    "无法连接云端服务，请检查网络、服务地址和证书。"
                } else {
                    "云端连接在接收结果前中断。任务可能已执行，请先查看手机状态。"
                })?;
                let status = response.status();
                let body = response.text().await.map_err(|_| "Cannot read service response")?;
                let result:Value = serde_json::from_str(&body).map_err(|_| "Invalid service response")?;
                if !status.is_success() || result["ok"] != true {
                    return Err(result["error"].as_str().unwrap_or("Agent service failed").to_owned());
                }
                Ok(body)
            };
            tokio::select! {
                biased;
                _ = async { while !cancel.is_cancelled() { tokio::time::sleep(Duration::from_millis(20)).await; } } => Err(CANCELLED.into()),
                result = operation => { cancel.check()?; result }
            }
        })
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_is_default_and_local_requires_explicit_selection() {
        let path = std::env::temp_dir().join(format!("agent-mode-{}.json", std::process::id()));
        let cancel = CancellationToken::default();
        std::fs::write(&path, r#"{}"#).unwrap();
        assert_eq!(request(path.to_str().unwrap(), "yangming", None, &cancel),
            Some(Err("Missing cloud service URL".into())));
        std::fs::write(&path, r#"{"mode":"local"}"#).unwrap();
        assert!(request(path.to_str().unwrap(), "yangming", None, &cancel).is_none());
        std::fs::remove_file(path).unwrap();
    }
}
