//! Núcleo da Central de Impressoras.
//!
//! Este crate não depende de nenhuma interface gráfica. A interface conversa
//! com ele apenas pela trait [`PrintBackend`], o que permite trocar o backend
//! local por um remoto (modo servidor) sem mudar a interface.

pub mod backend;
pub mod model;

pub use backend::{BackendError, PrintBackend, cups::CupsBackend};
pub use model::{Job, JobFilter, JobState, Printer, PrinterState};
