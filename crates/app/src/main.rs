//! Central de Impressoras — interface gráfica.
//!
//! Copyright (C) 2026 os autores da Central de Impressoras.
//! Licenciado sob a GNU AGPL v3 ou posterior. Veja o arquivo LICENSE.

mod print_view;
mod scan_view;
mod theme;
mod ui;

use std::sync::Arc;

use central_core::{CupsBackend, PrintBackend, SaneBackend, ScanBackend};
use gpui::{
    App, Application, Bounds, Context, Entity, FontWeight, SharedString, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use print_view::PrintView;
use scan_view::ScanView;
use theme::Theme;
use ui::chip;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Print,
    Scan,
}

struct CentralApp {
    section: Section,
    print: Entity<PrintView>,
    scan: Entity<ScanView>,
}

impl CentralApp {
    fn new(
        print: Arc<dyn PrintBackend>,
        scan: Arc<dyn ScanBackend>,
        cx: &mut Context<Self>,
    ) -> Self {
        // `--digitalizar` abre direto na digitalização (útil para atalhos do sistema).
        let section = if std::env::args().any(|a| a == "--digitalizar") {
            Section::Scan
        } else {
            Section::Print
        };
        Self {
            section,
            print: cx.new(|cx| PrintView::new(print, cx)),
            scan: cx.new(|cx| ScanView::new(scan, cx)),
        }
    }

    fn nav_item(
        &self,
        section: Section,
        label: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        chip(
            SharedString::from(format!("nav-{label}")),
            label,
            self.section == section,
            theme,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.section = section;
            cx.notify();
        }))
    }
}

impl Render for CentralApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());

        let header = div()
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
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(self.nav_item(Section::Print, "Impressoras", &theme, cx))
                    .child(self.nav_item(Section::Scan, "Digitalizar", &theme, cx)),
            );

        let body = match self.section {
            Section::Print => self.print.clone().into_any_element(),
            Section::Scan => self.scan.clone().into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .text_sm()
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }
}

fn main() {
    let print: Arc<dyn PrintBackend> = Arc::new(CupsBackend::local());
    let scan: Arc<dyn ScanBackend> = Arc::new(SaneBackend::new());

    Application::new().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1000.), px(660.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Central de Impressoras".into()),
                    ..Default::default()
                }),
                app_id: Some("central-impressoras".into()),
                window_min_size: Some(size(px(720.), px(460.))),
                ..Default::default()
            },
            |_, cx| cx.new(|cx| CentralApp::new(print, scan, cx)),
        )
        .expect("não foi possível abrir a janela");
        cx.activate(true);
    });
}
