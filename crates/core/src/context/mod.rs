//! 上下文：组装、计量、预算和压缩扩展点。
mod assembly;
mod budget;
mod token;
mod usage;
mod compaction;

pub use assembly::{assemble, with_memories, ModelInput};
pub use budget::{ContextBudget, TokenBudget, ModelBudget};
pub use compaction::ContextCompressor;
pub use usage::ContextUsage;
pub use token::estimate_tokens;
