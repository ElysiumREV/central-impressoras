//! Backend que conversa com o CUPS local por IPP.
//!
//! Usamos IPP puro (crate `ipp`) em vez de ligar com a libcups: não há
//! dependência de biblioteca C e o mesmo código serve para falar com
//! impressoras diretamente pela rede.

use std::time::Duration;

use ipp::{
    attribute::{IppAttribute, IppAttributes},
    model::{DelimiterTag, IppVersion, Operation},
    prelude::{IppClient, Uri},
    request::IppRequestResponse,
    value::IppValue,
};

use super::{BackendError, PrintBackend, Result};
use crate::model::{Job, JobFilter, JobState, Printer, PrinterState};

const PRINTER_ATTRIBUTES: &[&str] = &[
    "printer-name",
    "printer-info",
    "printer-make-and-model",
    "device-uri",
    "printer-state",
    "printer-state-reasons",
    "printer-state-message",
    "printer-is-accepting-jobs",
];

const JOB_ATTRIBUTES: &[&str] = &[
    "job-id",
    "job-name",
    "job-originating-user-name",
    "job-printer-uri",
    "job-state",
    "job-media-sheets-completed",
    "time-at-creation",
    "time-at-completed",
];

/// Conexão com um servidor CUPS (por padrão, o da própria máquina).
pub struct CupsBackend {
    /// Endereço HTTP usado para enviar os pedidos.
    endpoint: Uri,
    /// Nome do usuário que faz os pedidos (o CUPS esconde detalhes de
    /// trabalhos de outros usuários).
    user: String,
}

impl CupsBackend {
    /// CUPS da própria máquina.
    pub fn local() -> Self {
        Self::new("http://localhost:631/").expect("endereço fixo válido")
    }

    /// CUPS em outro endereço (ex.: `http://192.168.0.10:631/`).
    pub fn new(endpoint: &str) -> Result<Self> {
        let endpoint = endpoint
            .parse()
            .map_err(|e| BackendError::Connection(format!("endereço inválido: {e}")))?;
        let user = std::env::var("USER").unwrap_or_else(|_| "anonymous".into());
        Ok(Self { endpoint, user })
    }

    fn send(&self, request: IppRequestResponse) -> Result<IppAttributes> {
        let client = IppClient::builder(self.endpoint.clone())
            .request_timeout(Duration::from_secs(10))
            .build();
        let response = client
            .send(request)
            .map_err(|e| BackendError::Connection(e.to_string()))?;
        let status = response.header().status_code();
        if !status.is_success() {
            return Err(BackendError::Rejected(format!("{status:?}")));
        }
        Ok(response.attributes().clone())
    }

    fn new_request(
        &self,
        operation: Operation,
        printer_uri: Option<Uri>,
    ) -> Result<IppRequestResponse> {
        let mut request = IppRequestResponse::new(IppVersion::v2_0(), operation, printer_uri)
            .map_err(|e| BackendError::InvalidResponse(e.to_string()))?;
        add_operation_attr(
            &mut request,
            "requesting-user-name",
            IppValue::new_name_without_language(self.user.clone()),
        )?;
        Ok(request)
    }

    /// Endereço `ipp://localhost/` que o CUPS entende como "todas as filas".
    fn all_queues_uri() -> Uri {
        "ipp://localhost/".parse().expect("endereço fixo válido")
    }

    /// Nome da fila padrão do usuário (`lpoptions -d`) ou do sistema.
    fn default_queue(&self) -> Option<String> {
        let request = self.new_request(Operation::CupsGetDefault, None).ok()?;
        let attrs = self.send(request).ok()?;
        let group = attrs.groups_of(DelimiterTag::PrinterAttributes).next()?;
        text(group.attributes(), "printer-name")
    }
}

impl PrintBackend for CupsBackend {
    fn printers(&self) -> Result<Vec<Printer>> {
        let mut request = self.new_request(Operation::CupsGetPrinters, None)?;
        add_operation_attr(
            &mut request,
            "requested-attributes",
            keywords(PRINTER_ATTRIBUTES),
        )?;
        let attrs = self.send(request)?;
        let default = self.default_queue();

        let mut printers: Vec<Printer> = attrs
            .groups_of(DelimiterTag::PrinterAttributes)
            .filter_map(|group| {
                let a = group.attributes();
                let queue = text(a, "printer-name")?;
                let display_name = text(a, "printer-info")
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| queue.replace('_', " "));
                Some(Printer {
                    is_default: default.as_deref() == Some(queue.as_str()),
                    display_name,
                    make_and_model: text(a, "printer-make-and-model").unwrap_or_default(),
                    uuid: text(a, "device-uri").as_deref().and_then(device_uuid),
                    device_uri: text(a, "device-uri"),
                    state: integer(a, "printer-state")
                        .map(PrinterState::from_ipp)
                        .unwrap_or(PrinterState::Unknown),
                    state_reasons: texts(a, "printer-state-reasons")
                        .into_iter()
                        .filter(|r| r != "none")
                        .collect(),
                    state_message: text(a, "printer-state-message").unwrap_or_default(),
                    accepting_jobs: boolean(a, "printer-is-accepting-jobs").unwrap_or(true),
                    queue,
                })
            })
            .collect();

        printers.sort_by(|a, b| {
            b.is_default
                .cmp(&a.is_default)
                .then_with(|| a.display_name.cmp(&b.display_name))
        });
        Ok(printers)
    }

    fn jobs(&self, filter: JobFilter) -> Result<Vec<Job>> {
        let mut request = self.new_request(Operation::GetJobs, Some(Self::all_queues_uri()))?;
        let which = match filter {
            JobFilter::Active => "not-completed",
            JobFilter::Finished => "completed",
        };
        add_operation_attr(&mut request, "which-jobs", keyword(which))?;
        add_operation_attr(
            &mut request,
            "requested-attributes",
            keywords(JOB_ATTRIBUTES),
        )?;
        let attrs = self.send(request)?;

        let mut jobs: Vec<Job> = attrs
            .groups_of(DelimiterTag::JobAttributes)
            .filter_map(|group| {
                let a = group.attributes();
                Some(Job {
                    id: integer(a, "job-id")?,
                    title: text(a, "job-name").unwrap_or_else(|| "(sem título)".into()),
                    user: text(a, "job-originating-user-name").unwrap_or_default(),
                    queue: text(a, "job-printer-uri")
                        .and_then(|uri| uri.rsplit('/').next().map(str::to_owned))
                        .unwrap_or_default(),
                    state: integer(a, "job-state")
                        .map(JobState::from_ipp)
                        .unwrap_or(JobState::Unknown),
                    pages: integer(a, "job-media-sheets-completed"),
                    created_at: integer(a, "time-at-creation").map(i64::from),
                    completed_at: integer(a, "time-at-completed")
                        .filter(|t| *t > 0)
                        .map(i64::from),
                })
            })
            .collect();

        jobs.sort_by_key(|job| std::cmp::Reverse(job.id));
        Ok(jobs)
    }
}

/// UUID do aparelho, que o CUPS guarda no `device-uri` de impressoras sem
/// driver (ex.: `dnssd://EPSON...._ipp._tcp.local/?uuid=cfe92100-...`).
///
/// Não usamos `printer-uuid`: ele identifica a fila do CUPS, não o aparelho.
fn device_uuid(device_uri: &str) -> Option<String> {
    let query = device_uri.split_once('?')?.1;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("uuid="))
        .filter(|uuid| !uuid.is_empty())
        .map(str::to_owned)
}

// --- Auxiliares para montar pedidos e ler respostas IPP ---------------------

fn add_operation_attr(
    request: &mut IppRequestResponse,
    name: &str,
    value: std::result::Result<IppValue, ipp::parser::IppParseError>,
) -> Result<()> {
    let value = value.map_err(|e| BackendError::InvalidResponse(e.to_string()))?;
    let attribute = IppAttribute::with_name(name, value)
        .map_err(|e| BackendError::InvalidResponse(e.to_string()))?;
    request
        .attributes_mut()
        .add(DelimiterTag::OperationAttributes, attribute);
    Ok(())
}

fn keyword(value: &str) -> std::result::Result<IppValue, ipp::parser::IppParseError> {
    IppValue::new_keyword(value)
}

fn keywords(values: &[&str]) -> std::result::Result<IppValue, ipp::parser::IppParseError> {
    values
        .iter()
        .map(|v| IppValue::new_keyword(*v))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map(IppValue::Array)
}

fn find<'a>(attrs: &'a [IppAttribute], name: &str) -> Option<&'a IppValue> {
    attrs
        .iter()
        .find(|a| a.name().as_str() == name)
        .map(IppAttribute::value)
}

fn text(attrs: &[IppAttribute], name: &str) -> Option<String> {
    match find(attrs, name)? {
        IppValue::NoValue => None,
        IppValue::Array(values) => values.first().map(ToString::to_string),
        value => Some(value.to_string()),
    }
}

fn texts(attrs: &[IppAttribute], name: &str) -> Vec<String> {
    match find(attrs, name) {
        Some(IppValue::Array(values)) => values.iter().map(ToString::to_string).collect(),
        Some(IppValue::NoValue) | None => Vec::new(),
        Some(value) => vec![value.to_string()],
    }
}

fn integer(attrs: &[IppAttribute], name: &str) -> Option<i32> {
    match find(attrs, name)? {
        IppValue::Integer(i) | IppValue::Enum(i) => Some(*i),
        _ => None,
    }
}

fn boolean(attrs: &[IppAttribute], name: &str) -> Option<bool> {
    match find(attrs, name)? {
        IppValue::Boolean(b) => Some(*b),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::device_uuid;

    #[test]
    fn extrai_uuid_do_device_uri() {
        assert_eq!(
            device_uuid(
                "dnssd://EPSON%20L3250%20Series._ipp._tcp.local/?uuid=cfe92100-67c4-11d4-a45f-e0bb9e7647af"
            ),
            Some("cfe92100-67c4-11d4-a45f-e0bb9e7647af".into())
        );
        assert_eq!(
            device_uuid("ipp://192.168.0.5/ipp/print?foo=1&uuid=abc"),
            Some("abc".into())
        );
        assert_eq!(device_uuid("usb://EPSON/L3250"), None);
        assert_eq!(device_uuid("ipp://x/?uuid="), None);
    }
}
