//! 最小 Agent：模型决定下一步，宿主执行工具，核心记录消息并继续。
//! 不包含网络、设备或业务实现。

pub mod context;
pub mod cancellation;
pub use cancellation::{CancellationToken, CANCELLED};

pub mod message;
pub mod model;
pub mod runner;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod checkpoint_tests;
pub mod tool;

pub use message::Message;
pub use model::{Model, ModelReply, ToolCall, ModelResponse, TokenUsage, ModelLimits, ModelErrorKind};
pub use runner::{run_stream_cancellable_with_memories, run_with_memories, run, run_stream, run_stream_cancellable, run_with_usage, run_with_context};
pub use tool::{Tool, ToolHandler, ToolError};

pub mod session;
pub use session::{Session, SessionStore, SessionId, SessionManager};

pub mod memory;
pub use memory::{Memory, MemoryChange, MemoryStore, MemoryManager};
