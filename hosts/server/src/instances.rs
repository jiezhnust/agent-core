//! Host-owned identities and device bindings; core remains device-independent.
use std::collections::BTreeMap;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Device {
    Server,
    Phone(String),
    Esp32(String),
}

#[derive(Clone, Debug)]
pub struct AgentInstance {
    pub id: String,
    pub role_id: String,
    pub device: Device,
}

pub struct Instances(BTreeMap<String, AgentInstance>);

impl Instances {
    pub fn from_config(config: &Value) -> Result<Self, String> {
        // Preserve the existing phone's two session keys and conversation files.
        let defaults = serde_json::json!([
            {"id":"assistant","role_id":"assistant","device_type":"phone","device_id":"phone"},
            {"id":"yangming","role_id":"yangming","device_type":"phone","device_id":"phone"}
        ]);
        let entries = config.get("instances").unwrap_or(&defaults).as_array()
            .ok_or("instances must be an array")?;
        let mut instances = BTreeMap::new();
        for entry in entries {
            let field = |key: &str| entry[key].as_str().filter(|s| !s.is_empty())
                .map(str::to_owned).ok_or_else(|| format!("Missing instance {key}"));
            let id = field("id")?;
            if id.len() > 100 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
                return Err("Invalid instance ID".into());
            }
            let role_id = field("role_id")?;
            crate::agents::definition(&role_id)?;
            let device = match field("device_type")?.as_str() {
                "server" => Device::Server,
                "phone" => Device::Phone(field("device_id")?),
                "esp32" => Device::Esp32(field("device_id")?),
                _ => return Err("Unknown instance device_type".into()),
            };
            let instance = AgentInstance { id: id.clone(), role_id, device };
            if instances.insert(id, instance).is_some() { return Err("Duplicate instance ID".into()); }
        }
        Ok(Self(instances))
    }

    pub fn get(&self, id: &str) -> Result<&AgentInstance, String> {
        self.0.get(id).ok_or_else(|| "Unknown agent instance".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn default_phone_sessions_keep_existing_keys() {
        let instances = Instances::from_config(&json!({})).unwrap();
        assert_eq!(instances.get("yangming").unwrap().id, "yangming");
        assert_eq!(instances.get("assistant").unwrap().device, Device::Phone("phone".into()));
        assert!(instances.get("unknown").is_err());
    }

    #[test]
    fn same_role_can_have_distinct_device_instances() {
        let instances = Instances::from_config(&json!({"instances":[
            {"id":"toy-a","role_id":"assistant","device_type":"esp32","device_id":"board-a"},
            {"id":"toy-b","role_id":"assistant","device_type":"esp32","device_id":"board-b"}
        ]})).unwrap();
        assert_ne!(instances.get("toy-a").unwrap().id, instances.get("toy-b").unwrap().id);
        assert_eq!(instances.get("toy-b").unwrap().device, Device::Esp32("board-b".into()));
    }

    #[test]
    fn rejects_invalid_bindings() {
        for entry in [
            json!({"id":"../bad","role_id":"assistant","device_type":"server"}),
            json!({"id":"toy","role_id":"missing","device_type":"server"}),
            json!({"id":"toy","role_id":"assistant","device_type":"esp32"}),
            json!({"id":"toy","role_id":"assistant","device_type":"other"}),
        ] { assert!(Instances::from_config(&json!({"instances":[entry]})).is_err()); }
        let entry = json!({"id":"toy","role_id":"assistant","device_type":"server"});
        assert!(Instances::from_config(&json!({"instances":[entry.clone(),entry]})).is_err());
        assert!(Instances::from_config(&json!({"instances":null})).is_err());
    }
}
