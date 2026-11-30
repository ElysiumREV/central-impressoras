//! Tela de digitalização: escolher scanner e opções, digitalizar páginas e
//! salvar como PDF ou imagem.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

use central_core::{
    ExportFormat, ScanArea, ScanBackend, ScanCapabilities, ScanDevice, ScanError, ScanSettings,
    ScannedImage, export_scan, scan::export::encode_png, thumbnail,
};
use gpui::{
    Context, FontWeight, Image, ImageFormat, ObjectFit, SharedString, Task, Window, div, img,
    prelude::*, px, relative,
};

use crate::{
    theme::Theme,
    ui::{button, chip, section_title},
};

/// Lado maior da miniatura mostrada na tela, em pixels.
const PREVIEW_SIDE: u32 = 700;
/// Resoluções acima disso geram arquivos enormes e demoram muito; não oferecemos.
const MAX_OFFERED_DPI: u32 = 600;
const AREAS: [ScanArea; 3] = [ScanArea::A4, ScanArea::Letter, ScanArea::Full];
const FORMATS: [ExportFormat; 3] = [ExportFormat::Pdf, ExportFormat::Jpeg, ExportFormat::Png];

enum Loading<T> {
    Pending,
    Ready(T),
    Failed(String),
}

struct Scanning {
    /// Progresso de 0.0 a 1.0, guardado como bits de `f32`.
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
}

struct Page {
    image: ScannedImage,
    preview: Arc<Image>,
}

enum Notice {
    Info(String),
    Error(String),
    Saved { text: String, folder: PathBuf },
}

pub struct ScanView {
    backend: Arc<dyn ScanBackend>,
    devices: Loading<Vec<ScanDevice>>,
    selected: Option<String>,
    caps: Option<ScanCapabilities>,
    settings: ScanSettings,
    format: ExportFormat,
    scanning: Option<Scanning>,
    saving: bool,
    pages: Vec<Page>,
    notice: Option<Notice>,
    _devices_task: Option<Task<()>>,
    _caps_task: Option<Task<()>>,
    _scan_task: Option<Task<()>>,
    _progress_ticker: Option<Task<()>>,
    _save_task: Option<Task<()>>,
}

impl ScanView {
    pub fn new(backend: Arc<dyn ScanBackend>, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            backend,
            devices: Loading::Pending,
            selected: None,
            caps: None,
            settings: ScanSettings::default(),
            format: ExportFormat::Pdf,
            scanning: None,
            saving: false,
            pages: Vec::new(),
            notice: None,
            _devices_task: None,
            _caps_task: None,
            _scan_task: None,
            _progress_ticker: None,
            _save_task: None,
        };
        view.load_devices(false, cx);
        view
    }

    // --- Ações ---

    fn load_devices(&mut self, refresh: bool, cx: &mut Context<Self>) {
        self.devices = Loading::Pending;
        let backend = self.backend.clone();
        self._devices_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.devices(refresh) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(devices) => {
                        let keep = this
                            .selected
                            .clone()
                            .filter(|id| devices.iter().any(|d| &d.id == id));
                        this.selected = keep.or_else(|| devices.first().map(|d| d.id.clone()));
                        this.devices = Loading::Ready(devices);
                        if let Some(id) = this.selected.clone() {
                            this.load_capabilities(id, cx);
                        }
                    }
                    Err(e) => this.devices = Loading::Failed(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn select_device(&mut self, id: String, cx: &mut Context<Self>) {
        if self.scanning.is_some() || self.selected.as_ref() == Some(&id) {
            return;
        }
        self.selected = Some(id.clone());
        self.load_capabilities(id, cx);
    }

    fn load_capabilities(&mut self, id: String, cx: &mut Context<Self>) {
        self.caps = None;
        let backend = self.backend.clone();
        self._caps_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.capabilities(&id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(caps) => {
                        this.settings = caps.fit(this.settings);
                        this.caps = Some(caps);
                    }
                    Err(e) => this.notice = Some(Notice::Error(e.to_string())),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn start_scan(&mut self, cx: &mut Context<Self>) {
        let Some(device_id) = self.selected.clone() else {
            return;
        };
        if self.scanning.is_some() {
            return;
        }

        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        self.scanning = Some(Scanning {
            progress: progress.clone(),
            cancel: cancel.clone(),
        });
        self.notice = None;

        let backend = self.backend.clone();
        let settings = self.settings;
        self._scan_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let report =
                        Box::new(move |p: f32| progress.store(p.to_bits(), Ordering::Relaxed));
                    let image = backend.scan(&device_id, settings, report, cancel)?;
                    let preview = make_preview(&image);
                    Ok::<_, ScanError>(Page { image, preview })
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                this.scanning = None;
                this.notice = match result {
                    Ok(page) => {
                        this.pages.push(page);
                        None
                    }
                    Err(ScanError::Cancelled) => {
                        Some(Notice::Info("Digitalização cancelada.".into()))
                    }
                    Err(e) => Some(Notice::Error(e.to_string())),
                };
                cx.notify();
            });
        }));

        // Redesenha a barra de progresso enquanto digitaliza.
        self._progress_ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let running = this.update(cx, |this, cx| {
                    cx.notify();
                    this.scanning.is_some()
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn cancel_scan(&mut self, cx: &mut Context<Self>) {
        if let Some(scanning) = &self.scanning {
            scanning.cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.pages.is_empty() || self.saving {
            return;
        }
        self.saving = true;
        let images: Vec<ScannedImage> = self.pages.iter().map(|p| p.image.clone()).collect();
        let format = self.format;

        self._save_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { save_files(&images, format) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                this.notice = Some(match result {
                    Ok((folder, files)) => {
                        let text = match files.as_slice() {
                            [one] => format!("Salvo: {}", file_name(one)),
                            many => format!("{} arquivos salvos", many.len()),
                        };
                        Notice::Saved { text, folder }
                    }
                    Err(e) => Notice::Error(format!("Não foi possível salvar: {e}")),
                });
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for ScanView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        div()
            .size_full()
            .flex()
            .min_h_0()
            .child(self.render_settings(&theme, cx))
            .child(self.render_document(&theme, cx))
    }
}

// --- Painel de opções -----------------------------------------------------------

impl ScanView {
    fn render_settings(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("scan-settings")
            .w(px(300.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_4()
            .p_3()
            .border_r_1()
            .border_color(theme.border)
            .overflow_y_scroll()
            .child(self.render_devices(theme, cx))
            .when(self.caps.is_some(), |el| {
                el.child(self.render_options(theme, cx))
            })
            .when(self.selected.is_some() && self.caps.is_none(), |el| {
                el.child(
                    div()
                        .px_1()
                        .text_color(theme.text_muted)
                        .child("Lendo opções do scanner…"),
                )
            })
            .child(self.render_scan_button(theme, cx))
    }

    fn render_devices(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut block = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title("Scanner", theme));

        match &self.devices {
            Loading::Pending => {
                block = block.child(
                    div()
                        .px_1()
                        .text_color(theme.text_muted)
                        .child("Procurando scanners… (pode levar alguns segundos)"),
                );
            }
            Loading::Failed(error) => {
                block = block.child(div().px_1().text_color(theme.error).child(error.clone()));
            }
            Loading::Ready(devices) if devices.is_empty() => {
                block = block.child(
                    div()
                        .px_1()
                        .text_color(theme.text_muted)
                        .child("Nenhum scanner encontrado. Verifique se está ligado."),
                );
            }
            Loading::Ready(devices) => {
                for device in devices {
                    block = block.child(self.device_card(device, theme, cx));
                }
            }
        }

        if !matches!(self.devices, Loading::Pending) {
            block = block.child(
                div()
                    .id("refresh-devices")
                    .px_1()
                    .text_xs()
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .child("Procurar de novo")
                    .on_click(cx.listener(|this, _, _, cx| this.load_devices(true, cx))),
            );
        }
        block
    }

    fn device_card(
        &self,
        device: &ScanDevice,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.selected.as_ref() == Some(&device.id);
        let id = device.id.clone();
        let hover_bg = theme.surface_hover;
        div()
            .id(SharedString::from(format!("scanner-{}", device.id)))
            .px_3()
            .py_2()
            .rounded_lg()
            .border_1()
            .cursor_pointer()
            .bg(theme.surface)
            .border_color(if selected { theme.accent } else { theme.border })
            .hover(move |style| style.bg(hover_bg))
            .on_click(cx.listener(move |this, _, _, cx| this.select_device(id.clone(), cx)))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(device.display_name()),
            )
    }

    fn render_options(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let caps = self
            .caps
            .as_ref()
            .expect("chamado só com opções carregadas");

        let mut modes = div().flex().flex_wrap().gap_2();
        for mode in &caps.modes {
            let mode = *mode;
            modes = modes.child(
                chip(
                    SharedString::from(format!("mode-{mode:?}")),
                    mode.label(),
                    self.settings.mode == mode,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.scanning.is_none() {
                        this.settings.mode = mode;
                        cx.notify();
                    }
                })),
            );
        }

        let mut resolutions = div().flex().flex_wrap().gap_2();
        for dpi in caps
            .resolutions
            .iter()
            .copied()
            .filter(|r| *r <= MAX_OFFERED_DPI)
        {
            resolutions = resolutions.child(
                chip(
                    SharedString::from(format!("dpi-{dpi}")),
                    format!("{dpi} dpi"),
                    self.settings.resolution == dpi,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.scanning.is_none() {
                        this.settings.resolution = dpi;
                        cx.notify();
                    }
                })),
            );
        }

        let mut areas = div().flex().flex_wrap().gap_2();
        for area in AREAS {
            areas = areas.child(
                chip(
                    SharedString::from(format!("area-{area:?}")),
                    area.label(),
                    self.settings.area == area,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.scanning.is_none() {
                        this.settings.area = area;
                        cx.notify();
                    }
                })),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .when(!caps.modes.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(section_title("Cor", theme))
                        .child(modes),
                )
            })
            .when(!caps.resolutions.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(section_title("Qualidade", theme))
                        .child(resolutions)
                        .child(
                            div()
                                .px_1()
                                .text_xs()
                                .text_color(theme.text_muted)
                                .child(resolution_hint(self.settings.resolution)),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(section_title("Tamanho", theme))
                    .child(areas),
            )
    }

    fn render_scan_button(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(scanning) = &self.scanning {
            let progress =
                f32::from_bits(scanning.progress.load(Ordering::Relaxed)).clamp(0.0, 1.0);
            let cancelling = scanning.cancel.load(Ordering::Relaxed);
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_color(theme.text_muted).child(if cancelling {
                    "Cancelando…".to_owned()
                } else if progress == 0.0 {
                    "Preparando o scanner…".to_owned()
                } else {
                    format!("Digitalizando… {:.0}%", progress * 100.0)
                }))
                .child(
                    div()
                        .h(px(6.))
                        .w_full()
                        .rounded_full()
                        .bg(theme.border)
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(theme.accent)
                                .w(relative(progress)),
                        ),
                )
                .child(
                    button("cancel-scan", "Cancelar", false, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_scan(cx))),
                )
                .into_any_element();
        }

        let ready = self.selected.is_some() && self.caps.is_some();
        let label = if self.pages.is_empty() {
            "Digitalizar".to_owned()
        } else {
            format!("Digitalizar página {}", self.pages.len() + 1)
        };
        button("start-scan", label, true, theme)
            .when(!ready, |el| el.opacity(0.5).cursor_default())
            .on_click(cx.listener(move |this, _, _, cx| {
                if ready {
                    this.start_scan(cx);
                }
            }))
            .into_any_element()
    }
}

// --- Documento (páginas digitalizadas) -------------------------------------------

impl ScanView {
    fn render_document(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match self.pages.len() {
            0 => "Documento".to_owned(),
            1 => "Documento · 1 página".to_owned(),
            n => format!("Documento · {n} páginas"),
        };

        let mut toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            );

        if !self.pages.is_empty() {
            let mut actions = div().flex().items_center().gap_2();
            for format in FORMATS {
                actions = actions.child(
                    chip(
                        SharedString::from(format!("fmt-{format:?}")),
                        format.label(),
                        self.format == format,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.format = format;
                        cx.notify();
                    })),
                );
            }
            actions = actions
                .child(
                    button("clear-pages", "Limpar", false, theme).on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.scanning.is_none() {
                                this.pages.clear();
                                this.notice = None;
                                cx.notify();
                            }
                        },
                    )),
                )
                .child(
                    button(
                        "save",
                        if self.saving { "Salvando…" } else { "Salvar" },
                        true,
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                );
            toolbar = toolbar.child(actions);
        }

        let mut grid = div()
            .id("pages")
            .flex_1()
            .flex()
            .flex_wrap()
            .content_start()
            .gap_4()
            .overflow_y_scroll();

        if self.pages.is_empty() {
            grid = grid.child(div().p_6().text_color(theme.text_muted).child(
                "Coloque o documento com a face para baixo no vidro e clique em Digitalizar.",
            ));
        }
        for (index, page) in self.pages.iter().enumerate() {
            grid = grid.child(self.page_card(index, page, theme, cx));
        }

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .min_w_0()
            .child(toolbar)
            .when_some(self.notice.as_ref(), |el, notice| {
                el.child(self.render_notice(notice, theme, cx))
            })
            .child(grid)
    }

    fn render_notice(
        &self,
        notice: &Notice,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (text, color, folder) = match notice {
            Notice::Info(text) => (text.clone(), theme.text_muted, None),
            Notice::Error(text) => (text.clone(), theme.error, None),
            Notice::Saved { text, folder } => (text.clone(), theme.ok, Some(folder.clone())),
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(Theme::tint(color))
            .child(div().flex_1().text_color(color).child(text))
            .when_some(folder, |el, folder| {
                el.child(
                    div()
                        .id("open-folder")
                        .text_color(theme.accent)
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .child("Abrir pasta")
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&folder))),
                )
            })
    }

    fn page_card(
        &self,
        index: usize,
        page: &Page,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_lg()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .child(
                img(page.preview.clone())
                    .w(px(170.))
                    .h(px(240.))
                    .object_fit(ObjectFit::Contain),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child(format!("Página {}", index + 1)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("remove-page-{index}")))
                            .text_color(theme.error)
                            .cursor_pointer()
                            .child("Remover")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.scanning.is_none() && index < this.pages.len() {
                                    this.pages.remove(index);
                                    cx.notify();
                                }
                            })),
                    ),
            )
    }
}

// --- Auxiliares --------------------------------------------------------------

fn make_preview(image: &ScannedImage) -> Arc<Image> {
    let small = thumbnail(image, PREVIEW_SIDE);
    let bytes = encode_png(&small).unwrap_or_default();
    Arc::new(Image::from_bytes(ImageFormat::Png, bytes))
}

fn resolution_hint(dpi: u32) -> &'static str {
    match dpi {
        0..=100 => "Rascunho: rápido e leve, bom para conferir.",
        101..=200 => "Boa para documentos de texto.",
        201..=300 => "Recomendada para documentos e fotos.",
        _ => "Alta qualidade: mais lenta e arquivos maiores.",
    }
}

/// Pasta onde as digitalizações são salvas: `~/Documentos/Digitalizações`.
fn scans_folder() -> PathBuf {
    dirs::document_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Digitalizações")
}

/// Grava as páginas e devolve a pasta e os arquivos criados. PDF junta todas
/// as páginas num arquivo; JPEG e PNG geram um arquivo por página.
fn save_files(
    pages: &[ScannedImage],
    format: ExportFormat,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let folder = scans_folder();
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;

    let stamp = jiff::ZonedDateTime::now()
        .strftime("%Y-%m-%d %H-%M-%S")
        .to_string();
    let base = format!("Digitalização {stamp}");
    let ext = format.extension();

    let mut files = Vec::new();
    if format == ExportFormat::Pdf || pages.len() == 1 {
        let path = folder.join(format!("{base}.{ext}"));
        let bytes = export_scan(pages, format).map_err(|e| e.to_string())?;
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        files.push(path);
    } else {
        for (index, page) in pages.iter().enumerate() {
            let path = folder.join(format!("{base} - página {}.{ext}", index + 1));
            let bytes =
                export_scan(std::slice::from_ref(page), format).map_err(|e| e.to_string())?;
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            files.push(path);
        }
    }
    Ok((folder, files))
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}
