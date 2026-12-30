//! Minimal single-owner server host. Core owns neither HTTP nor filesystem I/O.
mod agents;
mod instances;
mod session_store;
mod tools;
mod deadline;
use agent_core::{context::{ContextBudget, ModelBudget}, Message, SessionId, SessionManager};
use agent_model_http::HttpModel;
use serde_json::{json, Value};
use std::{collections::BTreeMap, io::{Read, Write}, net::{TcpListener, TcpStream}, time::Duration};

struct AgentService {
    model: HttpModel,
    sessions: SessionManager,
    instances: instances::Instances,
    ids: BTreeMap<String, SessionId>,
    input_limit: u64,
}
impl AgentService {
    fn new(config: &Value, directory: &str) -> Result<Self, String> {
        let field = |name: &str| config[name].as_str().filter(|s| !s.is_empty())
            .map(str::to_owned).ok_or_else(|| format!("Missing model config field: {name}"));
        let url = field("url")?;
        if !url.starts_with("https://") { return Err("Model URL must use HTTPS".into()); }
        let mut model = HttpModel::new(url, field("apiKey")?, field("model")?)?;
        let budget = ModelBudget::new(&model, 4096, 10)?;
        model.set_output_tokens(budget.output_tokens);
        println!("model budget context_tokens={} output_tokens={} margin_tokens={} input_tokens={}",
            budget.limits.context_window, budget.output_tokens, budget.margin, budget.input_limit);
        Ok(Self { model, sessions:SessionManager::with_store(session_store::FileSessionStore::new(directory)),
            instances:instances::Instances::from_config(config)?,
            ids:BTreeMap::new(), input_limit:budget.input_limit })
    }
    fn session(&mut self, agent: &str) -> Result<SessionId,String> {
        let instance = self.instances.get(agent)?;
        let definition = agents::definition(&instance.role_id)?;
        if let Some(id) = self.ids.get(agent) { return Ok(*id); }
        let id = match self.sessions.restore_session(agent,Some(self.input_limit))? {
            Some(id) => id,
            None => self.sessions.create_session_with_key(agent,definition["instructions"].as_str().ok_or("Missing instructions")?,Some(self.input_limit))?,
        };
        self.ids.insert(agent.into(),id);
        Ok(id)
    }
    fn chat(&mut self, request:&Value) -> Result<Value,String> {
        let agent = match request.get("instance").or_else(|| request.get("agent")) {
            Some(value) => value.as_str().ok_or("Instance must be a string")?,
            None => "yangming",
        };
        let input = request["input"].as_str().filter(|s| !s.trim().is_empty()).ok_or("Missing input")?;
        if input.chars().count() > 8000 { return Err("Input too long".into()); }
        let id = self.session(agent)?;
        let instance = self.instances.get(agent)?;
        let mut tools = tools::for_instance(instance);
        let cleanup = tools::PhoneReturn::track(instance, &mut tools);
        let started = std::time::Instant::now();
        let deadline = deadline::Deadline::new(Duration::from_secs(180));
        let run_result = self.sessions.run_stream_cancellable(id,input,&mut self.model,&mut tools,16,
            &ContextBudget::token_only(), &deadline.cancel, |_| {});
        let expired = deadline.cancel.is_cancelled();
        drop(deadline);
        let returned = cleanup.finish();
        println!("task instance={agent} elapsed_ms={} run_ok={} return_ok={}",
                 started.elapsed().as_millis(), run_result.is_ok(), returned.is_ok());
        if let Err(error) = run_result {
            let error = if expired { "任务超过 180 秒，已停止继续调用模型和手机操作。请先确认手机状态，再决定是否重试。".to_owned() } else { error };
            return Err(match returned { Err(cleanup) => format!("{error}; return to agent failed: {cleanup}"), _ => error });
        }
        let returned = returned.map_err(|e| format!("Task finished, but returning to agent failed: {e}"))?;
        let session = self.sessions.get_session(id).ok_or("Missing session")?;
        let start = session.messages.iter().rposition(|m| matches!(m,Message::User(_))).unwrap_or(0);
        let calls:Vec<_> = session.messages[start..].iter().filter_map(|m| match m {
            Message::ToolCall {name,..} => Some(name.as_str()), _ => None,
        }).collect();
        let Some(Message::Assistant(answer)) = session.messages.last() else { return Err("No answer".into()); };
        let answer = if returned { format!("{answer}\n\n任务结束后，已自动返回 Agent 应用。") } else { answer.clone() };
        Ok(json!({"ok":true,"agent":instance.role_id,"instance":instance.id,"answer":answer,"tool_calls":calls,"host":"server","returned_to_agent":returned}))
    }
    fn history(&mut self, agent:&str) -> Result<Value,String> {
        let id = self.session(agent)?;
        let session = self.sessions.get_session(id).ok_or("Missing session")?;
        let messages:Vec<_> = session.messages.iter().filter_map(|m| match m {
            Message::User(text) => Some(json!({"user":true,"text":text})),
            Message::Assistant(text) => Some(json!({"user":false,"text":text})),_ => None,
        }).collect();
        Ok(json!({"ok":true,"messages":messages}))
    }
}
fn main() -> Result<(),String> {
    let path = std::env::var("AGENT_CONFIG").map_err(|_| "Set AGENT_CONFIG")?;
    let config:Value = serde_json::from_str(&std::fs::read_to_string(path).map_err(|_| "Cannot read config")?).map_err(|_| "Invalid config")?;
    let token = std::env::var("AGENT_TOKEN").map_err(|_| "Set AGENT_TOKEN")?;
    if token.len() < 32 { return Err("AGENT_TOKEN must have at least 32 characters".into()); }
    let directory = std::env::var("AGENT_DATA").unwrap_or_else(|_| "sessions".into());
    let listen = std::env::var("AGENT_LISTEN").unwrap_or_else(|_| "127.0.0.1:18080".into());
    let mut service = AgentService::new(&config,&directory)?;
    let server = TcpListener::bind(&listen).map_err(|_| "Cannot bind listener")?;
    println!("Agent service listening on {listen}");
    for stream in server.incoming() {
        let Ok(mut stream) = stream else { continue; };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
        let (status, body) = match read_request(&mut stream) {
            Err(error) => (400,json!({"ok":false,"error":error})),
            Ok((method,path,auth,bytes)) => {
                if method == "GET" && path == "/health" { (200,json!({"ok":true,"host":"server"})) }
                else if auth != format!("Bearer {token}") { (401,json!({"ok":false,"error":"Unauthorized"})) }
                else if method == "GET" && path == "/agents" {
                    match agents::list() {Ok(value)=>(200,serde_json::from_str(&value).unwrap()),Err(e)=>(500,json!({"ok":false,"error":e}))}
                } else if method == "GET" && path.starts_with("/history/") {
                    match service.history(&path[9..]) {Ok(v)=>(200,v),Err(e)=>(400,json!({"ok":false,"error":e}))}
                } else if method == "POST" && path == "/chat" {
                    match serde_json::from_slice::<Value>(&bytes) {
                        Ok(value) => match service.chat(&value) {Ok(v)=>(200,v),Err(e)=>(400,json!({"ok":false,"error":e}))},
                        Err(_) => (400,json!({"ok":false,"error":"Invalid JSON"})),
                    }
                } else {(404,json!({"ok":false,"error":"Not found"}))}
            }
        };
        let body = body.to_string();
        let _ = write!(stream,"HTTP/1.1 {status} Response\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",body.len(),body);
    }
    Ok(())
}
// Minimal bounded HTTP/1.1 transport; TLS frontend terminates public connections.
fn read_request(stream:&mut TcpStream) -> Result<(String,String,String,Vec<u8>),String> {
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        if header.len() >= 8192 { return Err("Headers too large".into()); }
        let mut byte = [0];
        stream.read_exact(&mut byte).map_err(|_| "Incomplete request")?;
        header.push(byte[0]);
    }
    let header = std::str::from_utf8(&header).map_err(|_| "Invalid headers")?;
    let mut lines = header.split("\r\n");
    let mut first = lines.next().ok_or("Missing request")?.split_whitespace();
    let method = first.next().ok_or("Missing method")?.to_owned();
    let path = first.next().ok_or("Missing path")?.to_owned();
    let mut length = None;
    let mut auth = None;
    for line in lines.filter(|s| !s.is_empty()) {
        let (key,value) = line.split_once(':').ok_or("Invalid header")?;
        if key.eq_ignore_ascii_case("Transfer-Encoding") { return Err("Chunked requests not supported".into()); }
        if key.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() {return Err("Duplicate content length".into());}
            length = Some(value.trim().parse::<usize>().map_err(|_| "Invalid length")?);
        }
        if key.eq_ignore_ascii_case("Authorization") {
            if auth.is_some() {return Err("Duplicate authorization".into());}
            auth = Some(value.trim().to_owned());
        }
    }
    let length = length.unwrap_or(0);
    if length > 32768 { return Err("Request too large".into()); }
    let mut body = vec![0;length];
    stream.read_exact(&mut body).map_err(|_| "Incomplete body")?;
    Ok((method,path,auth.unwrap_or_default(),body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_layout_history_is_not_limited_to_sixty_thousand_characters() {
        let messages = [Message::User("x".repeat(60_503))];
        assert!(ContextBudget::token_only().check(&messages).is_ok());
        // Removing the character cutoff does not remove model token checks.
        assert!(agent_core::context::TokenBudget { input_limit: Some(100) }.check(101).is_err());
    }

    #[test]
    fn instances_with_the_same_role_get_separate_stable_sessions() {
        // Construct the host without metadata lookup or a real model request.
        let config = json!({"instances":[
            {"id":"toy-a","role_id":"assistant","device_type":"esp32","device_id":"board-a"},
            {"id":"toy-b","role_id":"assistant","device_type":"esp32","device_id":"board-b"}
        ]});
        let mut service = AgentService {
            model: HttpModel::new("https://example.invalid/chat/completions".into(),
                                 "unused".into(), "unused".into()).unwrap(),
            sessions: SessionManager::default(),
            instances: instances::Instances::from_config(&config).unwrap(),
            ids: BTreeMap::new(), input_limit: 4096,
        };
        let a = service.session("toy-a").unwrap();
        let b = service.session("toy-b").unwrap();
        assert_ne!(a, b);
        assert_eq!(service.session("toy-a").unwrap(), a);
        assert!(service.session("unknown").is_err());
        assert_eq!(service.ids.len(), 2);
        assert_eq!(service.sessions.get_session(a).unwrap().messages,
                   service.sessions.get_session(b).unwrap().messages);
        assert_eq!(tools::for_instance(service.instances.get("toy-a").unwrap()).len(), 1);
    }
}
