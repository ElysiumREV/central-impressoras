//! Central de Impressoras — interface gráfica.
//!
//! Copyright (C) 2026 os autores da Central de Impressoras.
//! Licenciado sob a GNU AGPL v3 ou posterior. Veja o arquivo LICENSE.

mod theme;

use std::{sync::Arc, time::Duration};

use central_core::{CupsBackend, Job, JobFilter, JobState, PrintBackend, Printer, PrinterState};
use gpui::{
    App, Application, Bounds, Context, FontWeight, Rgba, SharedString, Task, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use theme::Theme;

/// De quanto em quanto tempo a tela busca novidades.
const REFRESH_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Pending,
    History,
}

/// Tudo o que a tela mostra, buscado de uma vez em segundo plano.
struct Snapshot {
    printers: Vec<Printer>,
    active_jobs: Vec<Job>,
    finished_jobs: Vec<Job>,
}

fn fetch(backend: &dyn PrintBackend) -> Result<Snapshot, String> {
    Ok(Snapshot {
        printers: backend.printers().map_err(|e| e.to_string())?,
        active_jobs: backend.jobs(JobFilter::Active).map_err(|e| e.to_string())?,
        finished_jobs: backend.jobs(JobFilter::Finished).map_err(|e| e.to_string())?,
    })
}

struct CentralApp {
    snapshot: Option<Snapshot>,
    error: Option<String>,
    tab: Tab,
    /// Fila selecionada para filtrar os trabalhos; `None` mostra todas.
    selected_queue: Option<String>,
    _refresh_loop: Task<()>,
}

impl CentralApp {
    fn new(backend: Arc<dyn PrintBackend>, cx: &mut Context<Self>) -> Self {
        let refresh_loop = cx.spawn(async move |this, cx| {
            loop {
                let backend = backend.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { fetch(backend.as_ref()) })
                    .await;

                let still_open = this.update(cx, |this, cx| {
                    match result {
                        Ok(snapshot) => {
                            this.snapshot = Some(snapshot);
                            this.error = None;
                        }
                        Err(e) => this.error = Some(e),
                    }
                    cx.notify();
                });
                if still_open.is_err() {
                    break; // janela fechada
                }

                cx.background_executor().timer(REFRESH_INTERVAL).await;
            }
        });

        Self {
            snapshot: None,
            error: None,
            tab: Tab::Pending,
            selected_queue: None,
            _refresh_loop: refresh_loop,
        }
    }

    fn visible_jobs(&self) -> Vec<&Job> {
        let Some(snapshot) = &self.snapshot else {
            return Vec::new();
        };
        let jobs = match self.tab {
            Tab::Pending => &snapshot.active_jobs,
            Tab::History => &snapshot.finished_jobs,
        };
        jobs.iter()
            .filter(|job| match &self.selected_queue {
                Some(queue) => &job.queue == queue,
                None => true,
            })
            .collect()
    }
}

impl Render for CentralApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .text_sm()
            .child(self.render_header(&theme))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .min_h_0()
                    .child(self.render_printers(&theme, cx))
                    .child(self.render_jobs(&theme, cx)),
            )
    }
}

// --- Partes da tela -----------------------------------------------------------

impl CentralApp {
    fn render_header(&self, theme: &Theme) -> impl IntoElement {
        let status = match (&self.error, &self.snapshot) {
            (Some(err), _) => div().text_color(theme.error).child(err.clone()),
            (None, None) => div().text_color(theme.text_muted).child("Carregando…"),
            (None, Some(_)) => div()
                .text_color(theme.text_muted)
                .child("Atualizado automaticamente"),
        };

        div()
            .flex()
            .items_center()
            .justify_between()
            .px_5()
            .py_3()
            .bg(theme.surface)
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Central de Impressoras"),
            )
            .child(status.text_xs())
    }

    fn render_printers(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let printers = self
            .snapshot
            .as_ref()
            .map(|s| s.printers.as_slice())
            .unwrap_or_default();

        let mut list = div()
            .id("printers")
            .w(px(280.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_r_1()
            .border_color(theme.border)
            .overflow_y_scroll()
            .child(section_title("Impressoras", theme))
            .child(self.printer_filter_item(None, "Todas", None, theme, cx));

        if self.snapshot.is_some() && printers.is_empty() {
            list = list.child(
                div()
                    .p_3()
                    .text_color(theme.text_muted)
                    .child("Nenhuma impressora configurada ainda."),
            );
        }

        for printer in printers {
            list = list.child(self.printer_filter_item(
                Some(printer.queue.clone()),
                &printer.display_name,
                Some(printer),
                theme,
                cx,
            ));
        }
        list
    }

    /// Um cartão clicável na lista lateral. Sem `printer`, é a opção "Todas".
    fn printer_filter_item(
        &self,
        queue: Option<String>,
        title: &str,
        printer: Option<&Printer>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.selected_queue == queue;
        let id: SharedString = format!("printer-{}", queue.as_deref().unwrap_or("*")).into();

        let mut card = div()
            .id(id)
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .rounded_lg()
            .border_1()
            .cursor_pointer()
            .border_color(if selected { theme.accent } else { theme.border })
            .bg(theme.surface)
            .hover(|style| style.bg(theme.surface_hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected_queue = queue.clone();
                cx.notify();
            }))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title.to_owned()),
            );

        if let Some(printer) = printer {
            let color = printer_color(printer, theme);
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(theme.text_muted)
                    .child(div().size_2().rounded_full().bg(color))
                    .child(printer_status_text(printer)),
            );
            if printer.is_default {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(theme.accent)
                        .child("Padrão"),
                );
            }
        }
        card
    }

    fn render_jobs(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let jobs = self.visible_jobs();
        let empty_message = match self.tab {
            Tab::Pending => "Nada na fila. Tudo impresso!",
            Tab::History => "Nenhum trabalho no histórico.",
        };

        let mut list = div()
            .id("jobs")
            .flex_1()
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll();

        if self.snapshot.is_some() && jobs.is_empty() {
            list = list.child(
                div()
                    .p_6()
                    .text_color(theme.text_muted)
                    .child(empty_message),
            );
        }
        for job in jobs {
            list = list.child(job_row(job, theme));
        }

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(self.tab_button(Tab::Pending, "Pendentes", theme, cx))
                    .child(self.tab_button(Tab::History, "Histórico", theme, cx)),
            )
            .child(list)
    }

    fn tab_button(
        &self,
        tab: Tab,
        label: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.tab == tab;
        let count = self.snapshot.as_ref().map(|s| match tab {
            Tab::Pending => s.active_jobs.len(),
            Tab::History => s.finished_jobs.len(),
        });
        let text = match count {
            Some(n) if tab == Tab::Pending && n > 0 => format!("{label} ({n})"),
            _ => label.to_owned(),
        };

        div()
            .id(SharedString::from(format!("tab-{label}")))
            .px_4()
            .py_1p5()
            .rounded_full()
            .cursor_pointer()
            .font_weight(FontWeight::MEDIUM)
            .when(selected, |el| el.bg(theme.accent).text_color(theme.accent_text))
            .when(!selected, |el| {
                el.bg(theme.surface)
                    .border_1()
                    .border_color(theme.border)
                    .hover(|style| style.bg(theme.surface_hover))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tab = tab;
                cx.notify();
            }))
            .child(text)
    }
}

fn section_title(text: &str, theme: &Theme) -> impl IntoElement {
    div()
        .px_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(text.to_uppercase())
}

fn job_row(job: &Job, theme: &Theme) -> impl IntoElement {
    let color = job_color(job.state, theme);
    let when = job.completed_at.or(job.created_at).map(format_time);
    let mut details = vec![job.queue.replace('_', " ")];
    if let Some(when) = when {
        details.push(when);
    }
    if let Some(pages) = job.pages.filter(|p| *p > 0) {
        details.push(if pages == 1 {
            "1 página".into()
        } else {
            format!("{pages} páginas")
        });
    }

    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .px_4()
        .py_3()
        .rounded_lg()
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .min_w_0()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(job.title.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.text_muted)
                        .child(details.join(" · ")),
                ),
        )
        .child(
            div()
                .flex_none()
                .px_2p5()
                .py_0p5()
                .rounded_full()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .bg(Theme::tint(color))
                .text_color(color)
                .child(job.state.label()),
        )
}

fn printer_color(printer: &Printer, theme: &Theme) -> Rgba {
    match printer.state {
        PrinterState::Idle if printer.accepting_jobs => theme.ok,
        PrinterState::Processing => theme.busy,
        PrinterState::Unknown => theme.text_muted,
        _ => theme.error,
    }
}

fn printer_status_text(printer: &Printer) -> String {
    if !printer.accepting_jobs {
        return "Não aceita trabalhos".into();
    }
    match printer.state_reasons.first() {
        Some(reason) if printer.state != PrinterState::Idle => {
            format!("{} — {}", printer.state.label(), describe_reason(reason))
        }
        _ => printer.state.label().into(),
    }
}

/// Traduz os motivos de estado mais comuns do IPP.
fn describe_reason(reason: &str) -> String {
    let base = reason
        .trim_end_matches("-error")
        .trim_end_matches("-warning")
        .trim_end_matches("-report");
    match base {
        "media-empty" | "media-needed" => "sem papel".into(),
        "media-jam" => "papel atolado".into(),
        "marker-supply-low" | "toner-low" => "tinta acabando".into(),
        "marker-supply-empty" | "toner-empty" => "sem tinta".into(),
        "door-open" | "cover-open" => "tampa aberta".into(),
        "offline" | "connecting-to-device" => "desconectada".into(),
        "paused" => "pausada".into(),
        other => other.replace('-', " "),
    }
}

fn job_color(state: JobState, theme: &Theme) -> Rgba {
    match state {
        JobState::Completed => theme.ok,
        JobState::Processing | JobState::Pending | JobState::Held => theme.busy,
        JobState::Canceled | JobState::Unknown => theme.text_muted,
        JobState::Stopped | JobState::Aborted => theme.error,
    }
}

/// Data e hora no fuso do sistema, ex.: `30/11 14:05`.
fn format_time(unix_seconds: i64) -> String {
    jiff::Timestamp::from_second(unix_seconds)
        .map(|ts| {
            ts.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%d/%m/%Y %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn main() {
    let backend: Arc<dyn PrintBackend> = Arc::new(CupsBackend::local());

    Application::new().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(960.), px(620.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Central de Impressoras".into()),
                    ..Default::default()
                }),
                app_id: Some("central-impressoras".into()),
                window_min_size: Some(size(px(640.), px(420.))),
                ..Default::default()
            },
            |_, cx| cx.new(|cx| CentralApp::new(backend, cx)),
        )
        .expect("não foi possível abrir a janela");
        cx.activate(true);
    });
}
