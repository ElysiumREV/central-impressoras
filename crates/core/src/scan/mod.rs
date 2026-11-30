//! Digitalização.
//!
//! A interface usa só a trait [`ScanBackend`]. No Linux a implementação é o
//! [`sane::SaneBackend`]; no Windows virá uma baseada em WIA.

pub mod export;
#[cfg(unix)]
pub mod sane;

use std::sync::{Arc, atomic::AtomicBool};

/// Um scanner encontrado no sistema ou na rede.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanDevice {
    /// Identificador usado pelo backend (ex.: `airscan:w1:EPSON L3250 Series`).
    pub id: String,
    pub vendor: String,
    pub model: String,
    /// Tipo informado pelo backend (ex.: `flatbed scanner`).
    pub kind: String,
}

impl ScanDevice {
    /// Nome para mostrar, sem repetir o fabricante quando o modelo já o inclui.
    pub fn display_name(&self) -> String {
        let vendor = self.vendor.trim();
        let model = self.model.trim();
        if vendor.is_empty() || model.to_lowercase().starts_with(&vendor.to_lowercase()) {
            model.to_owned()
        } else {
            format!("{vendor} {model}")
        }
    }
}

/// Organiza a lista crua de scanners para mostrar ao usuário:
///
/// - remove webcams (o SANE as lista como scanners);
/// - quando o mesmo aparelho de rede aparece por mais de um caminho (driver
///   do fabricante e protocolo genérico WSD/eSCL), mantém um só. Fica o driver
///   do fabricante, que costuma oferecer mais opções, com o nome que o próprio
///   aparelho anuncia pelo protocolo genérico;
/// - tira o nome do protocolo ("WSD", "eSCL") do lugar do fabricante.
pub fn tidy_devices(devices: Vec<ScanDevice>) -> Vec<ScanDevice> {
    let mut out: Vec<ScanDevice> = Vec::new();
    for mut device in devices {
        if device.id.starts_with("v4l:") {
            continue;
        }
        let generic = is_generic_protocol(&device);
        if generic {
            device.vendor.clear();
        }

        let address = network_address(&device);
        let existing = address.as_ref().and_then(|addr| {
            out.iter_mut()
                .find(|d| network_address(d).as_ref() == Some(addr))
        });
        match existing {
            // O que já está na lista é do fabricante: só adota o nome do aparelho.
            Some(kept) if generic => {
                kept.vendor.clear();
                kept.model = device.model;
            }
            // O que já está é genérico e chegou o do fabricante: troca o caminho, mantém o nome.
            Some(kept) if is_generic_protocol(kept) => {
                kept.id = device.id;
                kept.kind = device.kind;
            }
            Some(_) => {}
            None => out.push(device),
        }
    }
    out
}

fn is_generic_protocol(device: &ScanDevice) -> bool {
    device.id.starts_with("airscan:") || device.id.starts_with("escl:")
}

/// IP do aparelho, quando ele está na rede. O formato varia por backend:
/// `epsonds:net:192.168.0.5`, ou `ip=192.168.0.5` no tipo (sane-airscan).
fn network_address(device: &ScanDevice) -> Option<String> {
    let from_id = device.id.split_once("net:").map(|(_, rest)| rest);
    let from_text = [&device.kind, &device.model]
        .into_iter()
        .find_map(|text| text.split_once("ip=").map(|(_, rest)| rest));
    from_id
        .or(from_text)
        .map(|addr| {
            addr.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .filter(|addr| !addr.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    Color,
    Gray,
}

impl ColorMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Color => "Colorido",
            Self::Gray => "Preto e branco",
        }
    }

    /// Bytes por pixel da imagem final.
    pub fn channels(self) -> usize {
        match self {
            Self::Color => 3,
            Self::Gray => 1,
        }
    }
}

/// Área a digitalizar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanArea {
    /// Folha A4 (210 × 297 mm).
    A4,
    /// Folha carta (215,9 × 279,4 mm).
    Letter,
    /// Toda a área do vidro.
    Full,
}

impl ScanArea {
    /// Largura e altura em milímetros; `None` para a área toda.
    pub fn size_mm(self) -> Option<(f64, f64)> {
        match self {
            Self::A4 => Some((210.0, 297.0)),
            Self::Letter => Some((215.9, 279.4)),
            Self::Full => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::Letter => "Carta",
            Self::Full => "Vidro inteiro",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanSettings {
    /// Resolução em pontos por polegada.
    pub resolution: u32,
    pub mode: ColorMode,
    pub area: ScanArea,
}

impl Default for ScanSettings {
    fn default() -> Self {
        Self {
            resolution: 300,
            mode: ColorMode::Color,
            area: ScanArea::A4,
        }
    }
}

/// O que um scanner aceita, para a interface montar as opções.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanCapabilities {
    /// Resoluções disponíveis, em ordem crescente.
    pub resolutions: Vec<u32>,
    pub modes: Vec<ColorMode>,
}

impl ScanCapabilities {
    /// Ajusta as configurações para valores que o scanner aceita.
    pub fn fit(&self, settings: ScanSettings) -> ScanSettings {
        let resolution = self
            .resolutions
            .iter()
            .copied()
            .min_by_key(|r| r.abs_diff(settings.resolution))
            .unwrap_or(settings.resolution);
        let mode = if self.modes.is_empty() || self.modes.contains(&settings.mode) {
            settings.mode
        } else {
            self.modes[0]
        };
        ScanSettings {
            resolution,
            mode,
            ..settings
        }
    }
}

/// Imagem digitalizada, 8 bits por canal, linhas sem preenchimento.
#[derive(Clone, PartialEq, Eq)]
pub struct ScannedImage {
    pub width: u32,
    pub height: u32,
    pub mode: ColorMode,
    pub resolution: u32,
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for ScannedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScannedImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("mode", &self.mode)
            .field("resolution", &self.resolution)
            .field("bytes", &self.pixels.len())
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error("a digitalização não está disponível: {0}")]
    Unavailable(String),
    #[error("scanner não encontrado. Ele está ligado e conectado?")]
    DeviceNotFound,
    #[error("o scanner está ocupado. Tente de novo em instantes.")]
    Busy,
    #[error("a tampa do scanner está aberta")]
    CoverOpen,
    #[error("o papel atolou no alimentador")]
    Jammed,
    #[error("não há folhas no alimentador")]
    NoDocuments,
    #[error("digitalização cancelada")]
    Cancelled,
    #[error("acesso ao scanner negado")]
    AccessDenied,
    #[error("o scanner devolveu um formato que ainda não suportamos: {0}")]
    Unsupported(String),
    #[error("erro de comunicação com o scanner: {0}")]
    Io(String),
}

pub type Result<T> = std::result::Result<T, ScanError>;

/// Recebe o progresso da digitalização, de 0.0 a 1.0.
pub type ProgressFn = Box<dyn FnMut(f32) + Send>;

/// Tudo o que a interface pode pedir sobre digitalização.
///
/// As chamadas são bloqueantes: a interface deve executá-las fora da thread
/// principal.
pub trait ScanBackend: Send + Sync {
    /// Scanners disponíveis. Com `refresh`, procura de novo (pode levar
    /// alguns segundos, porque inclui a rede).
    fn devices(&self, refresh: bool) -> Result<Vec<ScanDevice>>;

    /// Opções aceitas pelo scanner.
    fn capabilities(&self, device_id: &str) -> Result<ScanCapabilities>;

    /// Digitaliza uma página. Pôr `cancel` em `true` interrompe.
    fn scan(
        &self,
        device_id: &str,
        settings: ScanSettings,
        progress: ProgressFn,
        cancel: Arc<AtomicBool>,
    ) -> Result<ScannedImage>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nome_sem_fabricante_repetido() {
        let device = ScanDevice {
            id: "x".into(),
            vendor: "EPSON".into(),
            model: "EPSON L3250 Series".into(),
            kind: String::new(),
        };
        assert_eq!(device.display_name(), "EPSON L3250 Series");

        let device = ScanDevice {
            vendor: "HP".into(),
            model: "DeskJet 2700".into(),
            ..device
        };
        assert_eq!(device.display_name(), "HP DeskJet 2700");
    }

    fn device(id: &str, vendor: &str, model: &str, kind: &str) -> ScanDevice {
        ScanDevice {
            id: id.into(),
            vendor: vendor.into(),
            model: model.into(),
            kind: kind.into(),
        }
    }

    #[test]
    fn organiza_lista_como_no_linux_real() {
        // Lista exatamente como o SANE devolveu nesta máquina.
        let raw = vec![
            device(
                "v4l:/dev/video0",
                "Noname",
                "Integrated Camera",
                "virtual device",
            ),
            device(
                "epsonds:net:192.168.15.5",
                "Epson",
                "ET-2810 Series",
                "ESC/I-2",
            ),
            device(
                "airscan:w1:EPSON L3250 Series",
                "WSD",
                "EPSON L3250 Series",
                "ip=192.168.15.5",
            ),
        ];
        let tidy = tidy_devices(raw);
        assert_eq!(tidy.len(), 1);
        assert_eq!(tidy[0].id, "epsonds:net:192.168.15.5");
        assert_eq!(tidy[0].display_name(), "EPSON L3250 Series");
    }

    #[test]
    fn generico_antes_do_fabricante_tambem_e_unificado() {
        let raw = vec![
            device("airscan:e0:HP", "eSCL", "HP Laser MFP", "ip=10.0.0.9"),
            device(
                "hpaio:/net/x?ip=10.0.0.9",
                "HP",
                "Laser_MFP",
                "all-in-one ip=10.0.0.9",
            ),
            device(
                "genesys:libusb:001:004",
                "Canon",
                "LiDE 300",
                "flatbed scanner",
            ),
        ];
        let tidy = tidy_devices(raw);
        assert_eq!(tidy.len(), 2);
        assert_eq!(tidy[0].id, "hpaio:/net/x?ip=10.0.0.9");
        assert_eq!(tidy[0].display_name(), "HP Laser MFP");
        assert_eq!(tidy[1].display_name(), "Canon LiDE 300");
    }

    #[test]
    fn ajusta_para_opcoes_aceitas() {
        let caps = ScanCapabilities {
            resolutions: vec![100, 300],
            modes: vec![ColorMode::Gray],
        };
        let fitted = caps.fit(ScanSettings {
            resolution: 200,
            mode: ColorMode::Color,
            area: ScanArea::A4,
        });
        assert_eq!(fitted.mode, ColorMode::Gray);
        assert!(fitted.resolution == 100 || fitted.resolution == 300);

        let fitted = caps.fit(ScanSettings {
            resolution: 600,
            ..fitted
        });
        assert_eq!(fitted.resolution, 300);
    }
}
