//! Phone actions are implemented by a loopback Hypium worker, outside core.
use agent_core::{Tool, ToolHandler, ToolError};
use serde_json::{json, Value};
use std::{io::{Read, Write}, net::TcpStream, time::Duration};

pub fn available(device_id: &str) -> Vec<Tool> {
    if device_id != "phone" { return Vec::new(); }
    [
        ("phone_list_apps", "Query installed phone apps and launcher entries without changing the UI. input: {\"query\":\"alipay\",\"offset\":0,\"limit\":20}. query filters package IDs, not Chinese labels; omit for all apps. limit 1-30. Returns package IDs, available names (null if resource unresolved), launch entries and next_offset. Use these exact identifiers to launch apps; do not invent missing names or entries."),
        ("phone_read_layout", "Read connected phone UI text, bounds and checked state. input: {}. Every successful phone action already returns the updated layout; use that to plan/verify, without a redundant read. Read explicitly initially, after external UI changes, or if the returned state is uncertain."),
        ("phone_launch_app", "Launch a phone app and return its updated layout. input: {\"bundle\":\"com.huawei.hmos.settings\",\"ability\":\"com.huawei.hmos.settings.MainAbility\"}. Agent app: com.zj67.myapplication / EntryAbility. Use the returned layout for the next step; no separate read needed."),
        ("phone_click_text", "Click exact visible text and return the updated layout. input: {\"text\":\"WLAN\"}. Use the latest returned layout; do not guess text. Verify the effect from this result, without a separate read."),
        ("phone_tap", "Tap coordinates from the latest layout and return the updated layout. input: {\"x\":100,\"y\":200}. Prefer click_text. Verify the effect from this result, without a separate read."),
        ("phone_swipe", "Scroll phone UI and return the updated layout. input: {\"direction\":\"up\"}; direction: up, down, left, right. Use the returned layout for the next step."),
        ("phone_back", "Press Back and return the updated layout. input: {}. Use the returned layout for the next step."),
    ].into_iter().map(|(name, description)| {
        let device = device_id.to_owned();
        Tool { name, description, execute: Box::new(PhoneHandler { device, action: name }) }
    }).collect()
}

struct PhoneHandler { device: String, action: &'static str }
impl ToolHandler for PhoneHandler {
    fn execute(&mut self, input: &str) -> Result<String, ToolError> {
        call(&self.device, self.action, input).map_err(classify_error)
    }
}
fn classify_error(error: String) -> ToolError {
    let fatal = serde_json::from_str::<Value>(&error).ok()
        .is_some_and(|value| value["fatal"] == true);
    if fatal || error == "Phone executor is unavailable" || error == "Phone action timed out or disconnected" {
        ToolError::Fatal(error)
    } else { ToolError::Recoverable(error) }
}

fn call(device: &str, action: &str, input: &str) -> Result<String, String> {
    let args: Value = serde_json::from_str(input).map_err(|_| "Tool input must be a JSON object")?;
    if !args.is_object() { return Err("Tool input must be a JSON object".into()); }
    let body = json!({"device":device,"action":action,"args":args}).to_string();
    let mut stream = TcpStream::connect_timeout(&"127.0.0.1:18084".parse().unwrap(), Duration::from_secs(3))
        .map_err(|_| "Phone executor is unavailable")?;
    stream.set_read_timeout(Some(Duration::from_secs(50))).map_err(|e|e.to_string())?;
    stream.set_write_timeout(Some(Duration::from_secs(5))).map_err(|e|e.to_string())?;
    write!(stream, "POST /action HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).map_err(|_| "Cannot send phone action")?;
    let mut bytes = Vec::new();
    stream.take(131073).read_to_end(&mut bytes).map_err(|_| "Phone action timed out or disconnected")?;
    if bytes.len() > 131072 { return Err("Phone response too large".into()); }
    let response = String::from_utf8(bytes).map_err(|_| "Invalid phone response")?;
    let (_, body) = response.split_once("\r\n\r\n").ok_or("Invalid phone HTTP response")?;
    let result: Value = serde_json::from_str(body).map_err(|_| "Invalid phone JSON response")?;
    if result["ok"] != true {
        // Preserve uncertainty/completion metadata so the model cannot mistake a
        // failed post-action layout read for an action that never happened.
        return Err(result.to_string());
    }
    Ok(result.to_string())
}

pub(super) fn return_to_agent(device: &str) -> Result<(), String> {
    let result: Value = serde_json::from_str(&call(device, "phone_return_to_agent", "{}")?)
        .map_err(|_| "Invalid return-to-agent response")?;
    if result["result"]["returned_to_agent"] != true {
        return Err("Agent app foreground was not verified".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tools_are_bound_and_reject_invalid_input_without_execution() {
        assert!(available("another-phone").is_empty());
        let mut tools = available("phone");
        assert_eq!(tools.len(), 7);
        assert!(tools[0].execute.execute("not json").is_err());
        assert!(tools[0].execute.execute("[]").is_err());
    }
    #[test]
    fn timeout_stops_run_but_missing_text_can_be_recovered() {
        assert!(matches!(classify_error(r#"{"fatal":true,"error":"timeout"}"#.into()), ToolError::Fatal(_)));
        assert!(matches!(classify_error(r#"{"error":"text not found"}"#.into()), ToolError::Recoverable(_)));
    }
}
