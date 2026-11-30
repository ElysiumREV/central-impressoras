//! Cores da interface, com variantes clara e escura que seguem o sistema.

use gpui::{Hsla, Rgba, WindowAppearance, rgb};

#[derive(Clone, Copy)]
pub struct Theme {
    pub background: Rgba,
    pub surface: Rgba,
    pub surface_hover: Rgba,
    pub border: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub accent_text: Rgba,
    pub ok: Rgba,
    pub busy: Rgba,
    pub error: Rgba,
}

impl Theme {
    pub fn for_appearance(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::dark(),
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::light(),
        }
    }

    fn light() -> Self {
        Self {
            background: rgb(0xf4f5f7),
            surface: rgb(0xffffff),
            surface_hover: rgb(0xeef1f5),
            border: rgb(0xdfe3e8),
            text: rgb(0x1d2430),
            text_muted: rgb(0x667085),
            accent: rgb(0x2f6fec),
            accent_text: rgb(0xffffff),
            ok: rgb(0x1f9d55),
            busy: rgb(0xd98a00),
            error: rgb(0xd92d20),
        }
    }

    fn dark() -> Self {
        Self {
            background: rgb(0x15181d),
            surface: rgb(0x1e2229),
            surface_hover: rgb(0x272c35),
            border: rgb(0x323843),
            text: rgb(0xe8eaed),
            text_muted: rgb(0x9aa3af),
            accent: rgb(0x5b8def),
            accent_text: rgb(0xffffff),
            ok: rgb(0x3ccf7a),
            busy: rgb(0xf0b429),
            error: rgb(0xf87171),
        }
    }

    /// Cor de fundo suave derivada de uma cor de status (para "pílulas").
    pub fn tint(color: Rgba) -> Hsla {
        let mut hsla: Hsla = color.into();
        hsla.a = 0.15;
        hsla
    }
}
