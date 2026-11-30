//! Optional AMD FidelityFX SDK 2.4.0 Vulkan upscaling files (#5016).
//! The launcher starts the download only on explicit acceptance. The engine only reads
//! an installed pair and can verify it with no network access.

pub const LOADER_NAME: &str = "amd_fidelityfx_loader_vk.dll";
pub const FOLDER_NAME: &str = "ffx";
pub const LICENCE_URL: &str = "https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/v2.4.0/docs/license.md";

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Bundle, download};

/// One acceptance of AMD's licence, made by the launcher's confirmation button.
#[cfg(windows)]
pub struct LicenceAccepted(());

#[cfg(windows)]
impl LicenceAccepted {
    pub fn by_player() -> Self {
        Self(())
    }
}
