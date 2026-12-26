//! Minimal single-owner server host. Core owns neither HTTP nor filesystem I/O.
mod agents;
mod session_store;
mod tools;
use agent_core::{context::{ContextBudget, ModelBudget}, Message, SessionId, SessionManager};
use agent_model_http::HttpModel;
use serde_json::{json, Value};
use std::{collections::BTreeMap, io::{Read, Write}, net::{TcpListener, TcpStream}, time::Duration};

struct AgentService {
    model: HttpModel,
    sessions: SessionManager,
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
        Ok(Self { model, sessions:SessionManager::with_store(session_store::FileSessionStore::new(directory)),
            ids:BTreeMap::new(), input_limit:budget.input_limit })
    }
    fn session(&mut self, agent: &str) -> Result<SessionId,String> {
        let definition = agents::definition(agent)?;
        if let Some(id) = self.ids.get(agent) { return Ok(*id); }
        let id = match self.sessions.restore_session(agent,Some(self.input_limit))? {
            Some(id) => id,
            None => self.sessions.create_session_with_key(agent,definition["instructions"].as_str().ok_or("Missing instructions")?,Some(self.input_limit))?,
        };
        self.ids.insert(agent.into(),id);
        Ok(id)
    }
    fn chat(&mut self, request:&Value) -> Result<Value,String> {
        let agent = request["agent"].as_str().unwrap_or("yangming");
        let input = request["input"].as_str().filter(|s| !s.trim().is_empty()).ok_or("Missing input")?;
        if input.chars().count() > 8000 { return Err("Input too long".into()); }
        let id = self.session(agent)?;
        let mut tools = [tools::get_current_time()];
        self.sessions.run(id,input,&mut self.model,&mut tools,6,&ContextBudget {max_chars:60000})?;
        let session = self.sessions.get_session(id).ok_or("Missing session")?;
        let start = session.messages.iter().rposition(|m| matches!(m,Message::User(_))).unwrap_or(0);
        let calls:Vec<_> = session.messages[start..].iter().filter_map(|m| match m {
            Message::ToolCall {name,..} => Some(name.as_str()), _ => None,
        }).collect();
        let Some(Message::Assistant(answer)) = session.messages.last() else { return Err("No answer".into()); };
        Ok(json!({"ok":true,"agent":agent,"answer":answer,"tool_calls":calls,"host":"server"}))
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
