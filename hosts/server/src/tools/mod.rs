//! Assemble tools for one instance/run, rather than exposing every device's tools.
mod server;
mod phone;
mod esp32;

use agent_core::Tool;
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
