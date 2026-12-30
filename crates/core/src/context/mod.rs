//! 上下文：组装、计量、预算和压缩扩展点。
mod assembly;
mod budget;
mod token;
mod usage;
mod compaction;
mod summary_input;

pub use assembly::{assemble, with_memories, ModelInput};
pub use budget::{ContextBudget, TokenBudget, ModelBudget};
pub use compaction::{ContextCompressor, Compaction, validate_compaction};
pub(crate) use compaction::{assembled_history, compact_with_model};
pub use usage::ContextUsage;
pub use token::estimate_tokens;
