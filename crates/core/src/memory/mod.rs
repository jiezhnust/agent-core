//! Long-term facts and preferences, separate from conversation history.
//! Storage, IDs, and user/agent scope keys are supplied by the host.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory {
    pub id: String,
    pub content: String,
}

/// A persisted change with a host-supplied UTC Unix millisecond timestamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryChange {
    pub memory_id: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub recorded_at_ms: u64,
}

/// The host must isolate records by scope (for example, user + agent).
/// Failures must be returned, never treated as an empty collection.
pub trait MemoryStore {
    /// Insert or replace the record with this ID within the scope.
    fn save(&mut self, scope: &str, memory: &Memory) -> Result<(), String>;
    fn list(&mut self, scope: &str) -> Result<Vec<Memory>, String>;
    fn history(&mut self, _scope: &str, _id: &str) -> Result<Vec<MemoryChange>, String> {
        Err("Memory history is not supported by this store".into())
    }
    /// Return false when the record does not exist.
    fn delete(&mut self, scope: &str, id: &str) -> Result<bool, String>;
}

/// Validates memory operations and delegates storage to the injected host.
/// Does not infer facts or automatically include memories in model requests.
pub struct MemoryManager<S: MemoryStore> {
    store: S,
}

impl<S: MemoryStore> MemoryManager<S> {
    pub fn new(store: S) -> Self { Self { store } }

    /// Reuse an exact-content match within this scope, otherwise save a new record.
    /// The host supplies a fresh ID. Callers must serialize writes per scope.
    /// Returns the persisted ID; duplicate content never reaches store.save.
    pub fn create(&mut self, scope: &str, memory: &Memory) -> Result<String, String> {
        require_text(scope, "Memory scope")?;
        require_text(&memory.id, "Memory ID")?;
        require_text(&memory.content, "Memory content")?;
        let records = self.store.list(scope)?;
        if let Some(existing) = records.iter().find(|m| m.content == memory.content) {
            return Ok(existing.id.clone());
        }
        if records.iter().any(|m| m.id == memory.id) {
            return Err("Memory ID already exists; create cannot overwrite it".into());
        }
        self.store.save(scope, memory)?;
        Ok(memory.id.clone())
    }

    pub fn save(&mut self, scope: &str, memory: &Memory) -> Result<(), String> {
        require_text(scope, "Memory scope")?;
        require_text(&memory.id, "Memory ID")?;
        require_text(&memory.content, "Memory content")?;
        self.store.save(scope, memory)
    }

    pub fn list(&mut self, scope: &str) -> Result<Vec<Memory>, String> {
        require_text(scope, "Memory scope")?;
        self.store.list(scope)
    }

    pub fn history(&mut self, scope: &str, id: &str) -> Result<Vec<MemoryChange>, String> {
        require_text(scope, "Memory scope")?;
        require_text(id, "Memory ID")?;
        self.store.history(scope, id)
    }

    pub fn delete(&mut self, scope: &str, id: &str) -> Result<bool, String> {
        require_text(scope, "Memory scope")?;
        require_text(id, "Memory ID")?;
        self.store.delete(scope, id)
    }
}

fn require_text(value: &str, label: &str) -> Result<(), String> {
    if value.trim().is_empty() { Err(format!("{label} is empty")) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Store(BTreeMap<(String, String), Memory>);

    impl MemoryStore for Store {
        fn save(&mut self, scope: &str, memory: &Memory) -> Result<(), String> {
            self.0.insert((scope.into(), memory.id.clone()), memory.clone());
            Ok(())
        }
        fn list(&mut self, scope: &str) -> Result<Vec<Memory>, String> {
            Ok(self.0.iter().filter(|((key, _), _)| key == scope)
                .map(|(_, memory)| memory.clone()).collect())
        }
        fn delete(&mut self, scope: &str, id: &str) -> Result<bool, String> {
            Ok(self.0.remove(&(scope.into(), id.into())).is_some())
        }
    }

    #[test]
    fn memories_are_scoped_updated_and_forgotten() {
        let mut manager = MemoryManager::new(Store::default());
        let mut memory = Memory { id: "preference".into(), content: "Prefer short advice".into() };
        manager.save("user/yangming", &memory).unwrap();
        assert!(manager.list("user/assistant").unwrap().is_empty());
        memory.content = "Prefer one practical action".into();
        manager.save("user/yangming", &memory).unwrap();
        assert_eq!(manager.list("user/yangming").unwrap(), vec![memory]);
        assert!(!manager.delete("user/assistant", "preference").unwrap());
        assert!(manager.delete("user/yangming", "preference").unwrap());
        assert!(!manager.delete("user/yangming", "preference").unwrap());
        assert!(manager.list("user/yangming").unwrap().is_empty());
    }

    #[test]
    fn invalid_memories_do_not_reach_storage() {
        let mut manager = MemoryManager::new(Store::default());
        for (scope, id, content) in [(" ", "id", "fact"), ("scope", "", "fact"), ("scope", "id", "\n")] {
            let memory = Memory { id: id.into(), content: content.into() };
            assert!(manager.save(scope, &memory).is_err());
        }
        assert!(manager.list("").is_err());
        assert!(manager.delete("scope", " ").is_err());
        assert!(manager.list("scope").unwrap().is_empty());
    }

    struct Unavailable;
    impl MemoryStore for Unavailable {
        fn save(&mut self, _: &str, _: &Memory) -> Result<(), String> { Err("offline".into()) }
        fn list(&mut self, _: &str) -> Result<Vec<Memory>, String> { Err("offline".into()) }
        fn delete(&mut self, _: &str, _: &str) -> Result<bool, String> { Err("offline".into()) }
    }

    #[test]
    fn storage_errors_are_visible() {
        let mut manager = MemoryManager::new(Unavailable);
        let memory = Memory { id: "id".into(), content: "fact".into() };
        assert_eq!(manager.save("scope", &memory), Err("offline".into()));
        assert_eq!(manager.list("scope"), Err("offline".into()));
        assert_eq!(manager.delete("scope", "id"), Err("offline".into()));
    }
}
