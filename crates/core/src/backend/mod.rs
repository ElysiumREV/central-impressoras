//! Backends de impressão.
//!
//! Hoje existe só o [`cups::CupsBackend`] (Linux/macOS). Depois virão o do
//! Windows (Print Spooler) e o remoto (conversa com outra instância em modo
//! servidor).

pub mod cups;

use crate::model::{Job, JobFilter, Printer};

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("não foi possível falar com o serviço de impressão: {0}")]
    Connection(String),
    #[error("o serviço de impressão recusou o pedido: {0}")]
    Rejected(String),
    #[error("resposta inválida do serviço de impressão: {0}")]
    InvalidResponse(String),
}

pub type Result<T> = std::result::Result<T, BackendError>;

/// Tudo o que a interface pode pedir sobre impressão.
///
/// As chamadas são bloqueantes: a interface deve executá-las fora da thread
/// principal.
pub trait PrintBackend: Send + Sync {
    /// Impressoras configuradas no sistema.
    fn printers(&self) -> Result<Vec<Printer>>;

    /// Trabalhos de todas as impressoras, mais recentes primeiro.
    fn jobs(&self, filter: JobFilter) -> Result<Vec<Job>>;
}
