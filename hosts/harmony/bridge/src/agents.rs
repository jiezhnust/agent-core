//! Shared definitions are bundled by the host; core knows nothing about agents.
use serde_json::{json, Value};

const DEFINITIONS: [(&str, &str); 2] = [
    ("assistant", include_str!("../../../../agents/assistant/agent.json")),
    ("yangming", include_str!("../../../../agents/yangming/agent.json")),
];

pub fn definition(id: &str) -> Result<Value, String> {
    let body = DEFINITIONS.iter().find(|(key, _)| *key == id).ok_or("Unknown agent")?.1;
    let value: Value = serde_json::from_str(body).map_err(|_| "Invalid agent definition")?;
    for field in ["name", "instructions"] {
        if value[field].as_str().is_none_or(|s| s.trim().is_empty()) {
            return Err(format!("Missing agent {field}"));
        }
    }
    Ok(value)
}

pub fn list() -> Result<String, String> {
    DEFINITIONS.iter().map(|(id, _)| {
        let value = definition(id)?;
        Ok(json!({"id":id,"name":value["name"]}))
    }).collect::<Result<Vec<_>, String>>().map(|items| json!(items).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_definitions_have_distinct_instructions_and_stable_ids() {
        assert_ne!(definition("assistant").unwrap()["instructions"], definition("yangming").unwrap()["instructions"]);
        assert!(definition("missing").is_err());
        assert_eq!(serde_json::from_str::<Value>(&list().unwrap()).unwrap().as_array().unwrap().len(), 2);
    }
}
