//! Controle de atualizações na interface: botão discreto no cabeçalho e
//! faixa de progresso/ação quando há nova versão disponível.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use central_core::{
    CURRENT_VERSION, CheckResult, ReleaseInfo, UpdateError, UpdateStage, check_for_update,
    install_update, restart_current_app,
};
use gpui::{Context, FontWeight, Rgba, SharedString, Task, div, prelude::*, px, relative};

use crate::{CentralApp, theme::Theme};

pub enum UpdateStatus {
    Idle,
    Checking {
        manual: bool,
    },
    UpToDate,
    Available {
        release: ReleaseInfo,
        dismissed: bool,
    },
    Installing {
        release: ReleaseInfo,
        stage: Arc<Mutex<UpdateStage>>,
    },
    Installed {
        version: String,
    },
    Failed {
        message: String,
        release_url: Option<String>,
    },
}

pub struct Updater {
    status: UpdateStatus,
    _check_task: Option<Task<()>>,
    _install_task: Option<Task<()>>,
    _progress_ticker: Option<Task<()>>,
}

impl Updater {
    pub fn new(cx: &mut Context<CentralApp>) -> Self {
        let mut updater = Self {
            status: UpdateStatus::Idle,
            _check_task: None,
            _install_task: None,
            _progress_ticker: None,
        };
        updater.check(false, cx);
        updater
    }

    pub fn check(&mut self, manual: bool, cx: &mut Context<CentralApp>) {
        if matches!(
            self.status,
            UpdateStatus::Checking { .. }
                | UpdateStatus::Installing { .. }
                | UpdateStatus::Installed { .. }
        ) {
            return;
        }

        self.status = UpdateStatus::Checking { manual };
        self._check_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { check_for_update() })
                .await;

            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(CheckResult::Available(release)) => {
                        app.updater.status = UpdateStatus::Available {
                            release,
                            dismissed: false,
                        };
                    }
                    Ok(CheckResult::UpToDate { .. }) => {
                        app.updater.status = if manual {
                            UpdateStatus::UpToDate
                        } else {
                            UpdateStatus::Idle
                        };
                    }
                    Err(UpdateError::NoRelease) => {
                        app.updater.status = if manual {
                            UpdateStatus::UpToDate
                        } else {
                            UpdateStatus::Idle
                        };
                    }
                    Err(err) => {
                        app.updater.status = if manual {
                            UpdateStatus::Failed {
                                message: err.to_string(),
                                release_url: None,
                            }
                        } else {
                            // Falhas de rede ao abrir (ex.: sem internet) ficam silenciosas.
                            UpdateStatus::Idle
                        };
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn start_install(&mut self, cx: &mut Context<CentralApp>) {
        let release = match &self.status {
            UpdateStatus::Available { release, .. } => release.clone(),
            _ => return,
        };

        let stage = Arc::new(Mutex::new(UpdateStage::Downloading {
            downloaded: 0,
            total: release.asset_size,
        }));
        self.status = UpdateStatus::Installing {
            release: release.clone(),
            stage: stage.clone(),
        };

        // Atualiza a interface periodicamente enquanto o download progride.
        self._progress_ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let still_installing = this
                    .update(cx, |app, cx| {
                        let active = matches!(app.updater.status, UpdateStatus::Installing { .. });
                        if active {
                            cx.notify();
                        }
                        active
                    })
                    .unwrap_or(false);
                if !still_installing {
                    break;
                }
            }
        }));

        let release_for_task = release.clone();
        let stage_for_task = stage.clone();
        self._install_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    install_update(&release_for_task, |next| {
                        if let Ok(mut guard) = stage_for_task.lock() {
                            *guard = next;
                        }
                    })
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.updater._progress_ticker = None;
                match result {
                    Ok(_) => {
                        app.updater.status = UpdateStatus::Installed {
                            version: release.version.clone(),
                        };
                    }
                    Err(err) => {
                        app.updater.status = UpdateStatus::Failed {
                            message: err.to_string(),
                            release_url: Some(release.release_url.clone()),
                        };
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn dismiss(&mut self, cx: &mut Context<CentralApp>) {
        match &mut self.status {
            UpdateStatus::Available { dismissed, .. } => *dismissed = true,
            UpdateStatus::UpToDate | UpdateStatus::Failed { .. } => {
                self.status = UpdateStatus::Idle;
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn reopen_available(&mut self, cx: &mut Context<CentralApp>) {
        if let UpdateStatus::Available { dismissed, .. } = &mut self.status {
            *dismissed = false;
            cx.notify();
        }
    }

    /// Indicador discreto de versão no cabeçalho. Clicar verifica atualizações.
    pub fn render_header_badge(
        &self,
        theme: &Theme,
        cx: &mut Context<CentralApp>,
    ) -> impl IntoElement {
        let theme = *theme;
        match &self.status {
            UpdateStatus::Available { release, .. } => div()
                .id("update-badge")
                .px_2p5()
                .py_0p5()
                .rounded_full()
                .cursor_pointer()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .bg(Theme::tint(theme.accent))
                .text_color(theme.accent)
                .hover(move |s| s.opacity(0.85))
                .child(SharedString::from(format!(
                    "Nova versão v{}",
                    release.version
                )))
                .on_click(cx.listener(|app, _, _, cx| app.updater.reopen_available(cx))),

            UpdateStatus::Checking { manual: true } => div()
                .id("update-badge")
                .px_2()
                .py_0p5()
                .rounded_full()
                .text_xs()
                .text_color(theme.text_muted)
                .child("Verificando…"),

            UpdateStatus::Installed { version } => div()
                .id("update-badge")
                .px_2p5()
                .py_0p5()
                .rounded_full()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .bg(Theme::tint(theme.ok))
                .text_color(theme.ok)
                .child(SharedString::from(format!("v{version} pronta"))),

            _ => div()
                .id("update-badge")
                .px_2()
                .py_0p5()
                .rounded_full()
                .cursor_pointer()
                .text_xs()
                .text_color(theme.text_muted)
                .border_1()
                .border_color(theme.border)
                .hover(move |s| s.bg(theme.surface_hover).text_color(theme.text))
                .child(SharedString::from(format!("v{CURRENT_VERSION}")))
                .on_click(cx.listener(|app, _, _, cx| app.updater.check(true, cx))),
        }
    }

    /// Faixa exibida logo abaixo do cabeçalho quando há algo para mostrar ao usuário.
    pub fn render_banner(
        &self,
        theme: &Theme,
        cx: &mut Context<CentralApp>,
    ) -> Option<impl IntoElement> {
        let content = match &self.status {
            UpdateStatus::Idle | UpdateStatus::Checking { .. } => return None,
            UpdateStatus::Available {
                dismissed: true, ..
            } => return None,

            UpdateStatus::UpToDate => banner_shell(theme.ok, theme)
                .child(
                    div().flex_1().child(SharedString::from(format!(
                        "Você já está na versão mais recente (v{CURRENT_VERSION})."
                    ))),
                )
                .child(small_link("update-dismiss", "Fechar", theme.text_muted).on_click(
                    cx.listener(|app, _, _, cx| app.updater.dismiss(cx)),
                )),

            UpdateStatus::Available { release, .. } => {
                let size_hint = release
                    .asset_size
                    .map(|bytes| format!(" ({})", format_bytes(bytes)))
                    .unwrap_or_default();
                let url = release.release_url.clone();
                banner_shell(theme.accent, theme)
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::MEDIUM)
                            .child(SharedString::from(format!(
                                "Nova versão v{} disponível{size_hint}",
                                release.version
                            ))),
                    )
                    .child(
                        small_link("update-notes", "Notas", theme.accent)
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                    )
                    .child(
                        small_link("update-later", "Depois", theme.text_muted)
                            .on_click(cx.listener(|app, _, _, cx| app.updater.dismiss(cx))),
                    )
                    .child(
                        small_primary_button("update-install", "Atualizar", theme)
                            .on_click(cx.listener(|app, _, _, cx| app.updater.start_install(cx))),
                    )
            }

            UpdateStatus::Installing { release, stage } => {
                let snapshot = stage.lock().map(|g| *g).unwrap_or(UpdateStage::Installing);
                let (label, fraction) = match snapshot {
                    UpdateStage::Downloading { downloaded, total } => match total {
                        Some(total) if total > 0 => {
                            let ratio = (downloaded as f32 / total as f32).clamp(0.0, 1.0);
                            let pct = (ratio * 100.0).round() as u32;
                            (
                                format!(
                                    "Baixando v{}… {pct}% ({} / {})",
                                    release.version,
                                    format_bytes(downloaded),
                                    format_bytes(total)
                                ),
                                Some(ratio),
                            )
                        }
                        _ => (
                            format!(
                                "Baixando v{}… {}",
                                release.version,
                                format_bytes(downloaded)
                            ),
                            None,
                        ),
                    },
                    UpdateStage::Verifying => ("Verificando integridade (SHA-256)…".into(), Some(1.0)),
                    UpdateStage::Installing => ("Instalando atualização…".into(), Some(1.0)),
                };

                banner_shell(theme.accent, theme).child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(div().font_weight(FontWeight::MEDIUM).child(label))
                        .when_some(fraction, |el, ratio| {
                            el.child(
                                div()
                                    .h(px(4.))
                                    .w_full()
                                    .rounded_full()
                                    .bg(theme.border)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(ratio))
                                            .rounded_full()
                                            .bg(theme.accent),
                                    ),
                            )
                        }),
                )
            }

            UpdateStatus::Installed { version } => banner_shell(theme.ok, theme)
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::MEDIUM)
                        .child(SharedString::from(format!(
                            "Atualizado para v{version}. Reinicie para aplicar."
                        ))),
                )
                .child(
                    small_primary_button("update-restart", "Reiniciar agora", theme).on_click(
                        cx.listener(|app, _, _, cx| match restart_current_app() {
                            Ok(()) => cx.quit(),
                            Err(err) => {
                                app.updater.status = UpdateStatus::Failed {
                                    message: format!(
                                        "Atualização instalada, mas não foi possível reiniciar automaticamente: {err}. Feche e abra o programa."
                                    ),
                                    release_url: None,
                                };
                                cx.notify();
                            }
                        }),
                    ),
                ),

            UpdateStatus::Failed {
                message,
                release_url,
            } => {
                let url = release_url.clone();
                banner_shell(theme.error, theme)
                    .child(div().flex_1().child(message.clone()))
                    .when_some(url, |el, url| {
                        el.child(
                            small_link("update-open-release", "Abrir release", theme.accent)
                                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                        )
                    })
                    .child(
                        small_link("update-close-error", "Fechar", theme.text_muted)
                            .on_click(cx.listener(|app, _, _, cx| app.updater.dismiss(cx))),
                    )
            }
        };

        Some(content)
    }
}

fn banner_shell(accent: Rgba, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_5()
        .py_2()
        .bg(Theme::tint(accent))
        .border_b_1()
        .border_color(theme.border)
        .text_sm()
}

fn small_link(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    color: Rgba,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .px_2()
        .py_1()
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .hover(|s| s.opacity(0.8))
        .child(label)
}

fn small_primary_button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let theme = *theme;
    div()
        .id(id.into())
        .px_3()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .bg(theme.accent)
        .text_color(theme.accent_text)
        .hover(|s| s.opacity(0.9))
        .child(label)
}

fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}
