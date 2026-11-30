//! Pequenos componentes visuais reaproveitados pelas telas.

use gpui::{Div, ElementId, FontWeight, Stateful, div, prelude::*};

use crate::theme::Theme;

/// Título pequeno em maiúsculas que separa blocos.
pub fn section_title(text: &str, theme: &Theme) -> Div {
    div()
        .px_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(text.to_uppercase())
}

/// Opção selecionável em formato de pílula. O chamador adiciona `on_click`.
pub fn chip(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    selected: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let theme = *theme;
    div()
        .id(id.into())
        .px_3()
        .py_1()
        .rounded_full()
        .cursor_pointer()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .when(selected, |el| {
            el.bg(theme.accent).text_color(theme.accent_text)
        })
        .when(!selected, |el| {
            el.bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .hover(move |style| style.bg(theme.surface_hover))
        })
        .child(label.into())
}

/// Botão de ação. `primary` usa a cor de destaque.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    primary: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let theme = *theme;
    div()
        .id(id.into())
        .flex()
        .justify_center()
        .px_4()
        .py_2()
        .rounded_lg()
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .when(primary, |el| {
            el.bg(theme.accent)
                .text_color(theme.accent_text)
                .hover(move |style| style.opacity(0.9))
        })
        .when(!primary, |el| {
            el.bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .hover(move |style| style.bg(theme.surface_hover))
        })
        .child(label.into())
}
