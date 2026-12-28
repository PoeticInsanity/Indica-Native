//! The native workspace shares the outer crate's root/layout implementation.
//! Both workspaces resolve the same `%LOCALAPPDATA%\IndicaNative` root (or an
//! absolute `INDICA_ROOT` override) and never fall back to legacy paths.

#[path = "../../../../crates/darner-core/src/paths.rs"]
mod shared;

pub use shared::{APP_DIR, IGNORED_STORAGE_ENV, ROOT_ENV};
pub use shared::Roots;
