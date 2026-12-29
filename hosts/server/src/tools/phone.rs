//! Cloud-side phone tool handlers belong here. No phone executor is connected yet.
use agent_core::Tool;

pub fn available(_device_id: &str) -> Vec<Tool> {
    Vec::new() // Do not advertise phone actions that cannot execute.
}
