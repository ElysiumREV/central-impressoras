//! Núcleo da Central de Impressoras.
//!
//! Este crate não depende de nenhuma interface gráfica. A interface conversa
//! com ele apenas pelas traits [`PrintBackend`] e [`ScanBackend`], o que
//! permite trocar os backends locais por remotos (modo servidor) ou por
//! outros sistemas sem mudar a interface.

pub mod backend;
pub mod model;
pub mod scan;
pub mod update;

pub use backend::{BackendError, PrintBackend, cups::CupsBackend};
pub use model::{Job, JobFilter, JobState, Printer, PrinterState};
#[cfg(unix)]
pub use scan::sane::SaneBackend;
pub use scan::{
    ColorMode, ScanArea, ScanBackend, ScanCapabilities, ScanDevice, ScanError, ScanSettings,
    ScannedImage,
    export::{ExportFormat, encode as export_scan, thumbnail},
};
pub use update::{
    CURRENT_VERSION, CheckResult, GITHUB_REPO, ReleaseInfo, UpdateError, UpdateStage,
    can_self_update, check_for_update, cleanup_old_binary, install_update, restart_current_app,
};
