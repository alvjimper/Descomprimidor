//! Colores y letra. El color nunca es la única señal: siempre va con texto y forma.
use eframe::egui::*;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct Paleta {
    pub fondo: Color32,
    pub panel: Color32,
    pub tinta: Color32,
    pub tenue: Color32,
    pub linea: Color32,
    pub acento: Color32,
    pub sobre_acento: Color32,
    pub bloqueado: Color32,
    pub aislado: Color32,
}

const fn c(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
const CLARO: Paleta = Paleta {
    fondo: c(0xE3EAE8),
    panel: c(0xF6F9F8),
    tinta: c(0x14211E),
    tenue: c(0x4C5E59),
    linea: c(0xBECBC7),
    acento: c(0x0A6A60),
    sobre_acento: c(0xFFFFFF),
    bloqueado: c(0xA62E1C),
    aislado: c(0x4B3FAE),
};
const OSCURO: Paleta = Paleta {
    fondo: c(0x1A2624),
    panel: c(0x22312E),
    tinta: c(0xE5EFEC),
    tenue: c(0xA3B7B2),
    linea: c(0x40534F),
    acento: c(0x62CDBC),
    sobre_acento: c(0x0C2420),
    bloqueado: c(0xFFA08C),
    aislado: c(0xBBB3FF),
};

pub fn paleta(ui: &Ui) -> Paleta {
    if ui.visuals().dark_mode {
        OSCURO
    } else {
        CLARO
    }
}

pub fn aplicar(ctx: &Context) {
    letras(ctx, false);
    for (tema, p) in [(Theme::Light, CLARO), (Theme::Dark, OSCURO)] {
        ctx.style_mut_of(tema, |s| {
            let v = &mut s.visuals;
            v.panel_fill = p.fondo;
            v.window_fill = p.panel;
            v.extreme_bg_color = p.panel;
            v.faint_bg_color = p.panel;
            v.override_text_color = Some(p.tinta);
            v.weak_text_color = Some(p.tenue);
            v.hyperlink_color = p.acento;
            v.window_stroke = Stroke::new(1.0, p.linea);
            v.selection.bg_fill = p.acento.gamma_multiply(0.28);
            v.selection.stroke = Stroke::new(2.0, p.acento);
            v.error_fg_color = p.bloqueado;
            for (w, borde) in [
                (&mut v.widgets.inactive, p.linea),
                (&mut v.widgets.hovered, p.acento),
                (&mut v.widgets.active, p.acento),
                (&mut v.widgets.open, p.acento),
            ] {
                // El raíl de las barras deslizantes usa este color.
                w.bg_fill = p.linea;
                w.weak_bg_fill = p.panel;
                w.bg_stroke = Stroke::new(1.0, borde);
                w.fg_stroke = Stroke::new(1.5, p.tinta);
                w.corner_radius = CornerRadius::same(4);
            }
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.linea);
            s.spacing.button_padding = vec2(12.0, 6.0);
            s.spacing.item_spacing = vec2(8.0, 8.0);
            s.spacing.window_margin = Margin::same(18);
            s.spacing.interact_size.y = 28.0;
            for (e, t) in [
                (TextStyle::Body, 14.5),
                (TextStyle::Button, 14.5),
                (TextStyle::Small, 12.5),
                (TextStyle::Heading, 23.0),
            ] {
                s.text_styles.insert(e, FontId::proportional(t));
            }
            s.text_styles
                .insert(TextStyle::Monospace, FontId::monospace(13.5));
        });
    }
    // Ctrl + y Ctrl - son el zoom del documento, no el de toda la ventana.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
}

/// Usa las letras que ya trae Windows. Las asiáticas ocupan mucho y solo se
/// cargan cuando aparece un texto que las necesita.
fn letras(ctx: &Context, asiaticas: bool) {
    let mut f = FontDefinitions::default();
    let base = std::env::var_os("SystemRoot").map(|r| std::path::Path::new(&r).join("Fonts"));
    let mut poner = |archivo: &str, familia: FontFamily, primera: bool| {
        let Some(d) = base
            .as_ref()
            .and_then(|b| std::fs::read(b.join(archivo)).ok())
        else {
            return;
        };
        f.font_data
            .insert(archivo.into(), Arc::new(FontData::from_owned(d)));
        let v = f.families.entry(familia).or_default();
        v.insert(if primera { 0 } else { v.len() }, archivo.into());
    };
    poner("SegUIVar.ttf", FontFamily::Proportional, true);
    poner("consola.ttf", FontFamily::Monospace, true);
    let mut resto = vec!["segoeui.ttf", "seguisym.ttf"];
    if asiaticas {
        resto.extend(["msyh.ttc", "malgun.ttf", "YuGothR.ttc"]);
    }
    for r in resto {
        poner(r, FontFamily::Proportional, false);
        poner(r, FontFamily::Monospace, false);
    }
    ctx.set_fonts(f);
}

pub fn asegurar_letras(ctx: &Context, texto: &str) {
    let id = Id::unique("letras-asiaticas");
    let faltan = !ctx.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    if faltan
        && texto
            .chars()
            .any(|c| matches!(c as u32, 0x1100..=0x11FF | 0x2E80..=0xD7FF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF))
    {
        ctx.data_mut(|d| d.insert_temp(id, true));
        letras(ctx, true);
    }
}

pub fn principal(ui: &mut Ui, texto: impl Into<String>, activo: bool) -> Response {
    let p = paleta(ui);
    let b = Button::new(RichText::new(texto).color(p.sobre_acento)).fill(p.acento);
    ui.add_enabled(activo, b)
}

/// La forma cambia además del color: punto, señal de prohibido y vitrina.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Estado {
    Permitido,
    Guardado,
    Aislado,
    Bloqueado,
}
impl Estado {
    pub fn nombre(self) -> &'static str {
        match self {
            Self::Permitido => "Se puede ver",
            Self::Guardado => "En la carpeta segura",
            Self::Aislado => "Abierto aislado",
            Self::Bloqueado => "Bloqueado",
        }
    }
    pub fn color(self, p: &Paleta) -> Color32 {
        match self {
            Self::Permitido | Self::Guardado => p.acento,
            Self::Aislado => p.aislado,
            Self::Bloqueado => p.bloqueado,
        }
    }
    pub fn dibujar(self, ui: &Ui, centro: Pos2) {
        let color = self.color(&paleta(ui));
        let (d, s) = (ui.painter(), Stroke::new(1.8, color));
        match self {
            Self::Permitido => {
                d.circle_stroke(centro, 4.5, s);
            }
            Self::Guardado => {
                d.circle_filled(centro, 5.0, color);
            }
            Self::Aislado => {
                let r = Rect::from_center_size(centro, Vec2::splat(12.0));
                d.rect_stroke(r, 1.0, s, StrokeKind::Inside);
                d.circle_filled(centro, 2.5, color);
            }
            Self::Bloqueado => {
                d.circle_stroke(centro, 5.0, s);
                let q = vec2(3.4, 3.4);
                d.line_segment([centro - q, centro + q], s);
            }
        }
    }
}

pub fn tamano(b: u64) -> String {
    if b == 1 {
        return "1 byte".into();
    }
    let (mut v, mut u) = (b as f64, 0);
    while v >= 1000.0 && u < 4 {
        v /= 1000.0;
        u += 1;
    }
    let n = if u == 0 || v >= 100.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}").replace('.', ",")
    };
    format!("{n} {}", ["bytes", "KB", "MB", "GB", "TB"][u])
}

/// «1 archivo», «2 archivos».
pub fn cuantos(n: usize, que: &str) -> String {
    format!("{n} {que}{}", if n == 1 { "" } else { "s" })
}

pub fn duracion(s: u64) -> String {
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, m, s) => format!("{m}:{s:02}"),
        (h, m, s) => format!("{h}:{m:02}:{s:02}"),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    /// Contraste según las pautas de accesibilidad (WCAG): 4,5 es el mínimo para leer bien.
    #[test]
    fn se_lee_en_claro_y_oscuro() {
        let luz = |c: Color32| {
            let r = Rgba::from(c);
            0.2126 * r.r() + 0.7152 * r.g() + 0.0722 * r.b()
        };
        let contraste = |a, b| {
            let (a, b) = (luz(a), luz(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for p in [CLARO, OSCURO] {
            for letra in [p.tinta, p.tenue, p.acento, p.bloqueado, p.aislado] {
                for fondo in [p.fondo, p.panel] {
                    let c = contraste(letra, fondo);
                    assert!(c >= 4.5, "{letra:?} sobre {fondo:?}: {c}");
                }
            }
            assert!(contraste(p.sobre_acento, p.acento) >= 4.5);
        }
    }
}
