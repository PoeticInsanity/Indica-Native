//! The native workspace shares the outer crate's root/layout implementation.
//! Both workspaces resolve the same `%LOCALAPPDATA%\IndicaNative` root (or an
//! absolute `INDICA_ROOT` override). Legacy settings, saves and storage are never
//! read or written; read-only stock vendor-SDK discovery is resolved by `SdkPaths`.

#[path = "../../../../crates/darner-core/src/paths.rs"]
mod shared;

pub use shared::{
    AMD_FETCHED, AMD_FRAMEGEN, AMD_USED, APP_DIR, IGNORED_STORAGE_ENV, INTEL_FILES, NVIDIA_FETCHED, NVIDIA_FRAMEGEN, NVIDIA_NEURAL,
    NVIDIA_RAYS, NVIDIA_UPSCALER, ROOT_ENV, STREAMLINE_INTERPOSER, STREAMLINE_PLUGINS, SdkPaths, SdkPlace, first_sdk_place,
};
pub use shared::Roots;
