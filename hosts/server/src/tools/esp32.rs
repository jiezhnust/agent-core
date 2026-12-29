//! Cloud-side ESP32 proxy handlers belong here; hardware code runs on the board.
use agent_core::Tool;

pub fn available(_device_id: &str) -> Vec<Tool> {
    Vec::new() // Device registration and command transport are not implemented yet.
}
