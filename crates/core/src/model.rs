//! Tipos de dados compartilhados entre o núcleo, a interface e (futuramente) o servidor.

/// Estado geral de uma impressora.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrinterState {
    /// Pronta para imprimir.
    Idle,
    /// Imprimindo agora.
    Processing,
    /// Parada (erro, sem papel, pausada pelo usuário...).
    Stopped,
    /// Estado não informado ou desconhecido.
    Unknown,
}

impl PrinterState {
    /// Converte o enum `printer-state` do IPP (RFC 8011, seção 5.4.11).
    pub fn from_ipp(value: i32) -> Self {
        match value {
            3 => Self::Idle,
            4 => Self::Processing,
            5 => Self::Stopped,
            _ => Self::Unknown,
        }
    }

    /// Texto curto para mostrar ao usuário.
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Pronta",
            Self::Processing => "Imprimindo",
            Self::Stopped => "Parada",
            Self::Unknown => "Desconhecido",
        }
    }
}

/// Uma impressora configurada no sistema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printer {
    /// Nome da fila no sistema (ex.: `EPSON_L3250_Series`).
    pub queue: String,
    /// Nome amigável (`printer-info`), cai para o nome da fila se vazio.
    pub display_name: String,
    /// Fabricante e modelo.
    pub make_and_model: String,
    /// Identificador estável do aparelho. É por ele que reencontramos a
    /// impressora quando o IP muda.
    pub uuid: Option<String>,
    /// Endereço do aparelho de verdade (ex.: `dnssd://...`, `ipp://...`).
    pub device_uri: Option<String>,
    pub state: PrinterState,
    /// Motivos do estado (ex.: `media-empty`), sem o `none`.
    pub state_reasons: Vec<String>,
    /// Mensagem livre do sistema sobre o estado.
    pub state_message: String,
    pub accepting_jobs: bool,
    pub is_default: bool,
}

/// Estado de um trabalho de impressão.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Pending,
    Held,
    Processing,
    Stopped,
    Canceled,
    Aborted,
    Completed,
    Unknown,
}

impl JobState {
    /// Converte o enum `job-state` do IPP (RFC 8011, seção 5.3.7).
    pub fn from_ipp(value: i32) -> Self {
        match value {
            3 => Self::Pending,
            4 => Self::Held,
            5 => Self::Processing,
            6 => Self::Stopped,
            7 => Self::Canceled,
            8 => Self::Aborted,
            9 => Self::Completed,
            _ => Self::Unknown,
        }
    }

    /// `true` para trabalhos que ainda não terminaram.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Pending | Self::Held | Self::Processing | Self::Stopped
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Na fila",
            Self::Held => "Em espera",
            Self::Processing => "Imprimindo",
            Self::Stopped => "Parado",
            Self::Canceled => "Cancelado",
            Self::Aborted => "Falhou",
            Self::Completed => "Concluído",
            Self::Unknown => "Desconhecido",
        }
    }
}

/// Um trabalho de impressão (pendente ou já finalizado).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: i32,
    pub title: String,
    pub user: String,
    /// Nome da fila em que o trabalho foi enviado.
    pub queue: String,
    pub state: JobState,
    /// Páginas já impressas, quando o sistema informa.
    pub pages: Option<i32>,
    /// Momento de criação, em segundos desde 1970 (UTC).
    pub created_at: Option<i64>,
    /// Momento de conclusão, em segundos desde 1970 (UTC).
    pub completed_at: Option<i64>,
}

/// Quais trabalhos listar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobFilter {
    /// Pendentes, em espera ou imprimindo.
    Active,
    /// Concluídos, cancelados ou com falha.
    Finished,
}
