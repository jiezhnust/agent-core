//! Assemble tools for one instance/run, rather than exposing every device's tools.
mod server;
mod phone;
mod esp32;

use agent_core::Tool;
use agent_core::{ToolHandler, ToolError};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use crate::instances::{AgentInstance, Device};

pub fn for_instance(instance: &AgentInstance) -> Vec<Tool> {
    let mut tools = vec![server::get_current_time()];
    tools.extend(match &instance.device {
        Device::Server => Vec::new(),
        Device::Phone(id) => phone::available(id),
        Device::Esp32(id) => esp32::available(id),
    });
    tools
}

// Per-request host cleanup; it runs even if the model loop returns an error.
pub struct PhoneReturn {
    used: Arc<AtomicBool>,
    device: Option<String>,
}
struct TrackPhone {
    used: Arc<AtomicBool>,
    inner: Box<dyn ToolHandler>,
}
impl ToolHandler for TrackPhone {
    fn execute(&mut self, input: &str) -> Result<String, ToolError> {
        self.used.store(true, Ordering::Relaxed);
        self.inner.execute(input)
    }
}
impl PhoneReturn {
    pub fn track(instance: &AgentInstance, tools: &mut [Tool]) -> Self {
        let used = Arc::new(AtomicBool::new(false));
        let device = match &instance.device { Device::Phone(id) => Some(id.clone()), _ => None };
        for tool in tools.iter_mut().filter(|t| device.is_some() && t.name.starts_with("phone_")) {
            let inner = std::mem::replace(&mut tool.execute, Box::new(|_: &str| Ok(String::new())));
            tool.execute = Box::new(TrackPhone { used: used.clone(), inner });
        }
        Self { used, device }
    }
    pub fn finish(self) -> Result<bool, String> {
        self.finish_with(phone::return_to_agent)
    }
    fn finish_with(self, returner: impl FnOnce(&str) -> Result<(), String>) -> Result<bool, String> {
        if !self.used.load(Ordering::Relaxed) { return Ok(false); }
        if let Some(device) = self.device { returner(&device)?; return Ok(true); }
        Ok(false)
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;
    fn instance() -> AgentInstance {
        AgentInstance { id: "test".into(), role_id: "assistant".into(), device: Device::Phone("phone".into()) }
    }
    #[test]
    fn returns_after_both_successful_and_failed_phone_tools_but_not_plain_chat() {
        for fails in [false, true] {
            let mut tools = [Tool { name: "phone_back", description: "test", execute: Box::new(move |_: &str| {
                if fails { Err("failed".into()) } else { Ok("done".into()) }
            }) }];
            let cleanup = PhoneReturn::track(&instance(), &mut tools);
            let _ = tools[0].execute.execute("{}");
            assert!(cleanup.finish_with(|id| { assert_eq!(id, "phone"); Ok(()) }).unwrap());
        }
        let cleanup = PhoneReturn::track(&instance(), &mut []);
        assert!(!cleanup.finish_with(|_| panic!("plain chat must not launch apps")).unwrap());
    }
}
