//! Panel derecho: enseña lo que dibuja el visor aislado. Aquí nunca se interpreta el archivo.
use crate::estilo::{Estado, asegurar_letras, duracion, paleta};
use crate::hilo::{Da, Hilo, Pide};
use crate::texto::Texto;
use eframe::egui::*;
use operaciones::{Audio, Boveda, Medios, Secreto, Zona};
use politica::Tipo;
use std::sync::{Arc, Mutex};

const LADO: f32 = 4096.0;

pub struct Panel {
    pub id: String,
    pub nombre: String,
    hilo: Option<Hilo>,
    pub tipo: Option<Tipo>,
    paginas: u32,
    medios: Option<Medios>,
    pub error: Option<String>,
    /// Falta la contraseña del PDF. `true` si la que se dio no vale.
    pub sin_clave: Option<bool>,
    aviso: Option<String>,
    textura: Option<(u32, TextureHandle)>,
    pub pagina: u32,
    pedida: Option<(u32, u32, u32)>,
    pub zoom: f32,
    pub posicion: u64,
    pub reproduciendo: bool,
    pub texto: Texto,
    buscado: String,
    buscando: bool,
    enfocar: bool,
    hallazgos: Vec<(u32, Zona)>,
    elegido: usize,
    ir_a_zona: bool,
}

#[derive(PartialEq, Eq, Debug)]
pub enum Pedido {
    Cerrar,
    PantallaCompleta,
    Volumen(u8),
}

impl Panel {
    pub fn nuevo(
        ctx: &Context,
        boveda: Arc<Mutex<Boveda>>,
        id: String,
        nombre: String,
        volumen: u8,
        clave: Option<Secreto>,
    ) -> Self {
        Self {
            hilo: Some(Hilo::nuevo(ctx, boveda, id.clone(), volumen, clave)),
            id,
            nombre,
            tipo: None,
            paginas: 0,
            medios: None,
            error: None,
            sin_clave: None,
            aviso: None,
            textura: None,
            pagina: 0,
            pedida: None,
            zoom: 1.0,
            posicion: 0,
            reproduciendo: false,
            texto: Texto::default(),
            buscado: String::new(),
            buscando: false,
            enfocar: false,
            hallazgos: Vec::new(),
            elegido: 0,
            ir_a_zona: false,
        }
    }

    pub fn cerrar(mut self) {
        if let Some(h) = self.hilo.take() {
            h.cerrar();
        }
    }

    fn pide(&self, p: Pide) {
        if let Some(h) = &self.hilo {
            let _ = h.pide.send(p);
        }
    }

    pub fn dibujado(&self) -> bool {
        self.textura.is_some()
    }
    pub fn hallados(&self) -> usize {
        self.hallazgos.len()
    }

    fn recibir(&mut self, ctx: &Context) {
        let mut llegado = Vec::new();
        if let Some(h) = &self.hilo {
            llegado.extend(h.da.try_iter());
        }
        for d in llegado {
            match d {
                Da::Listo {
                    tipo,
                    paginas,
                    medios,
                } => {
                    (self.tipo, self.paginas, self.medios) = (Some(tipo), paginas, medios);
                }
                Da::Pagina(n, i) => self.poner(ctx, n, i),
                Da::Cuadro(i) => self.poner(ctx, 0, i),
                Da::Posicion { ms, reproduciendo } => {
                    (self.posicion, self.reproduciendo) = (ms, reproduciendo)
                }
                Da::Texto { texto, mas } => {
                    asegurar_letras(ctx, &texto);
                    self.texto.anadir(&texto, mas);
                }
                Da::Hallazgo(n, z) => {
                    let primero = self.hallazgos.is_empty();
                    self.hallazgos.extend(z.into_iter().map(|z| (n, z)));
                    if primero {
                        self.saltar(0);
                    }
                }
                Da::BusquedaFin => self.buscando = false,
                Da::Aviso(a) => self.aviso = Some(a),
                Da::Clave(mal) => self.sin_clave = Some(mal),
                Da::Cerrado(e) => {
                    self.error = Some(e);
                    self.textura = None;
                }
            }
        }
        if self.error.is_some()
            && let Some(h) = self.hilo.take()
        {
            h.cerrar();
        }
    }

    fn poner(&mut self, ctx: &Context, n: u32, i: ColorImage) {
        self.aviso = None;
        match &mut self.textura {
            Some((m, t)) => {
                *m = n;
                t.set(i, TextureOptions::LINEAR);
            }
            None => {
                self.textura = Some((n, ctx.load_texture("visor", i, TextureOptions::LINEAR)));
            }
        }
    }

    fn saltar(&mut self, n: usize) {
        if let Some((p, _)) = self.hallazgos.get(n) {
            (self.elegido, self.pagina, self.ir_a_zona) = (n, *p, true);
        }
    }

    fn buscar(&mut self) {
        self.hallazgos.clear();
        self.elegido = 0;
        self.buscando = !self.buscado.trim().is_empty();
        if self.buscando {
            self.pide(Pide::Buscar(self.buscado.trim().to_owned()));
        }
    }

    fn con_zoom(&self) -> bool {
        self.medios.is_none_or(|m| !m.video || self.animacion())
            && !matches!(self.tipo, Some(Tipo::Texto) | None)
            && !self.solo_sonido()
    }
    fn animacion(&self) -> bool {
        self.medios.is_some() && matches!(self.tipo, Some(Tipo::Gif | Tipo::Webp | Tipo::Png))
    }
    fn solo_sonido(&self) -> bool {
        self.medios.is_some_and(|m| !m.video)
    }
    fn acercar(&mut self, por: f32) {
        self.zoom = (self.zoom * por).clamp(0.25, 8.0);
    }
    fn alternar(&self) {
        self.pide(if self.reproduciendo {
            Pide::Pausar
        } else {
            Pide::Reproducir
        });
    }
    fn a_pagina(&mut self, n: u32) {
        self.pagina = n.min(self.paginas.saturating_sub(1));
    }

    fn teclas(&mut self, ui: &Ui) -> Option<Pedido> {
        let t = |m, k| ui.input_mut(|i| i.consume_key(m, k));
        if t(Modifiers::NONE, Key::F11) {
            return Some(Pedido::PantallaCompleta);
        }
        if t(Modifiers::CTRL, Key::W) {
            return Some(Pedido::Cerrar);
        }
        if self.con_zoom() {
            if t(Modifiers::CTRL, Key::Plus) || t(Modifiers::CTRL, Key::Equals) {
                self.acercar(1.25);
            }
            if t(Modifiers::CTRL, Key::Minus) {
                self.acercar(0.8);
            }
            if t(Modifiers::CTRL, Key::Num0) {
                self.zoom = 1.0;
            }
        }
        if self.tipo == Some(Tipo::Pdf) {
            if t(Modifiers::CTRL, Key::F) {
                self.enfocar = true;
            }
            if t(Modifiers::CTRL, Key::PageDown) {
                self.a_pagina(self.pagina + 1);
            }
            if t(Modifiers::CTRL, Key::PageUp) {
                self.a_pagina(self.pagina.saturating_sub(1));
            }
        }
        if self.medios.is_some() {
            if t(Modifiers::CTRL, Key::Space) || t(Modifiers::NONE, Key::F8) {
                self.alternar();
            }
            if !self.animacion() {
                if t(Modifiers::CTRL, Key::ArrowRight) {
                    self.pide(Pide::Ir(self.posicion + 5000));
                }
                if t(Modifiers::CTRL, Key::ArrowLeft) {
                    self.pide(Pide::Ir(self.posicion.saturating_sub(5000)));
                }
            }
        }
        None
    }

    pub fn mostrar(&mut self, ui: &mut Ui, completa: bool, volumen: u8) -> Option<Pedido> {
        let p = paleta(ui);
        self.recibir(ui.ctx());
        let mut pedido = self.teclas(ui);
        // La vitrina: un marco propio deja claro que lo de dentro está encerrado.
        let marco = if completa {
            Frame::NONE.fill(p.panel)
        } else {
            Frame::NONE
                .fill(p.panel)
                .stroke(Stroke::new(3.0, p.aislado))
                .inner_margin(Margin::same(3))
        };
        marco.show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    if let Some(x) = self.cabecera(ui, completa) {
                        pedido = Some(x);
                    }
                });
            if let Some(e) = &self.error {
                centrado(ui, "No se puede mostrar", e);
                return;
            }
            let Some(tipo) = self.tipo else {
                centrado(ui, "Preparando el visor aislado…", "");
                return;
            };
            if self.medios.is_some() {
                Panel::controles(self, ui, volumen, &mut pedido);
            }
            if tipo == Tipo::Texto {
                self.pintar_texto(ui);
            } else if self.solo_sonido() {
                let m = self.medios.is_some_and(|m| m.falta_codec_video);
                centrado(
                    ui,
                    "Solo sonido",
                    if m {
                        "Este vídeo está guardado con un códec que el visor no conoce, así que solo se oye."
                    } else {
                        ""
                    },
                );
            } else {
                self.pintar_imagen(ui);
            }
        });
        pedido
    }

    fn cabecera(&mut self, ui: &mut Ui, completa: bool) -> Option<Pedido> {
        let p = paleta(ui);
        let mut pedido = None;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(16.0, 28.0), Sense::hover());
            Estado::Aislado.dibujar(ui, r.center());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Cerrar").on_hover_text("Ctrl+W").clicked() {
                    pedido = Some(Pedido::Cerrar);
                }
                let t = if completa {
                    "Salir de pantalla completa"
                } else {
                    "Pantalla completa"
                };
                if ui.button(t).on_hover_text("F11").clicked() {
                    pedido = Some(Pedido::PantallaCompleta);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(RichText::new(&self.nombre).strong()).truncate());
                });
            });
        });
        ui.label(
            RichText::new("Aislado: solo lectura, sin red y sin acceso a tus archivos.")
                .small()
                .color(p.aislado),
        );
        if self.error.is_some() {
            return pedido;
        }
        if self.con_zoom() {
            ui.horizontal_wrapped(|ui| {
                if self.paginas > 1 {
                    if ui
                        .add_enabled(self.pagina > 0, Button::new("Anterior"))
                        .on_hover_text("Ctrl+RePág")
                        .clicked()
                    {
                        self.a_pagina(self.pagina - 1);
                    }
                    let mut n = self.pagina + 1;
                    let v = DragValue::new(&mut n).range(1..=self.paginas).speed(0.1);
                    if ui.add(v).on_hover_text("Página").changed() {
                        self.a_pagina(n - 1);
                    }
                    ui.label(format!("de {}", self.paginas));
                    let quedan = self.pagina + 1 < self.paginas;
                    if ui
                        .add_enabled(quedan, Button::new("Siguiente"))
                        .on_hover_text("Ctrl+AvPág")
                        .clicked()
                    {
                        self.a_pagina(self.pagina + 1);
                    }
                    ui.separator();
                }
                if ui.button("Alejar").on_hover_text("Ctrl y -").clicked() {
                    self.acercar(0.8);
                }
                ui.label(format!("{:.0} %", self.zoom * 100.0));
                if ui.button("Acercar").on_hover_text("Ctrl y +").clicked() {
                    self.acercar(1.25);
                }
                if ui.button("Ajustar").on_hover_text("Ctrl+0").clicked() {
                    self.zoom = 1.0;
                }
                if self.tipo == Some(Tipo::Pdf) {
                    ui.separator();
                    self.buscador(ui);
                }
            });
        }
        if let Some(a) = &self.aviso {
            ui.colored_label(p.bloqueado, a);
        }
        pedido
    }

    fn buscador(&mut self, ui: &mut Ui) {
        let caja = ui.add(
            TextEdit::singleline(&mut self.buscado)
                .hint_text("Buscar en el PDF")
                .char_limit(100)
                .desired_width(150.0),
        );
        if std::mem::take(&mut self.enfocar) {
            caja.request_focus();
        }
        if caja.changed() {
            self.buscar();
        }
        let total = self.hallazgos.len();
        if caja.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && total > 0 {
            self.saltar((self.elegido + 1) % total);
            caja.request_focus();
        }
        if total > 0 {
            if ui.button("‹").on_hover_text("Resultado anterior").clicked() {
                self.saltar((self.elegido + total - 1) % total);
            }
            ui.label(format!("{} de {total}", self.elegido + 1));
            if ui
                .button("›")
                .on_hover_text("Resultado siguiente")
                .clicked()
            {
                self.saltar((self.elegido + 1) % total);
            }
        } else if self.buscando {
            ui.label("Buscando…");
        } else if !self.buscado.trim().is_empty() {
            ui.label("Sin resultados");
        }
    }

    fn controles(&mut self, ui: &mut Ui, volumen: u8, pedido: &mut Option<Pedido>) {
        let m = self.medios.unwrap_or(Medios {
            duracion_ms: 0,
            video: false,
            falta_codec_video: false,
            audio: Audio::No,
        });
        eframe::egui::Panel::bottom("controles")
            .frame(Frame::NONE.inner_margin(Margin::symmetric(12, 8)))
            .show_separator_line(false)
            .show(ui, |ui| {
                let estrecho = ui.available_width() < 480.0;
                ui.horizontal(|ui| {
                    let t = if self.reproduciendo {
                        "Pausar"
                    } else {
                        "Reproducir"
                    };
                    if ui
                        .add(Button::new(t).min_size(vec2(96.0, 28.0)))
                        .on_hover_text("Ctrl+Espacio")
                        .clicked()
                    {
                        self.alternar();
                    }
                    if self.animacion() {
                        return;
                    }
                    ui.label(duracion(self.posicion / 1000));
                    let reservado = if estrecho { 60.0 } else { 240.0 };
                    ui.spacing_mut().slider_width = (ui.available_width() - reservado).max(60.0);
                    let mut s = self.posicion.min(m.duracion_ms) as f64 / 1000.0;
                    let total = m.duracion_ms as f64 / 1000.0;
                    let barra = ui.add(
                        Slider::new(&mut s, 0.0..=total)
                            .show_value(false)
                            .trailing_fill(true),
                    );
                    barra.widget_info(|| WidgetInfo::slider(true, s, "Posición"));
                    if barra.changed() {
                        self.posicion = (s * 1000.0) as u64;
                        self.pide(Pide::Ir(self.posicion));
                    }
                    ui.label(duracion(m.duracion_ms / 1000));
                    if !estrecho {
                        self.sonido(ui, m.audio, volumen, pedido);
                    }
                });
                if estrecho && !self.animacion() {
                    ui.horizontal(|ui| self.sonido(ui, m.audio, volumen, pedido));
                }
            });
    }

    fn sonido(&self, ui: &mut Ui, audio: Audio, volumen: u8, pedido: &mut Option<Pedido>) {
        match audio {
            Audio::Si => {
                ui.label("Volumen");
                ui.spacing_mut().slider_width = 70.0;
                let mut n = volumen;
                let b = ui.add(
                    Slider::new(&mut n, 0..=100)
                        .show_value(false)
                        .trailing_fill(true),
                );
                b.widget_info(|| WidgetInfo::slider(true, f64::from(n), "Volumen"));
                if b.changed() {
                    self.pide(Pide::Volumen(n));
                    *pedido = Some(Pedido::Volumen(n));
                }
            }
            Audio::No => {
                ui.label("Sin sonido");
            }
            Audio::FaltaCodec => {
                ui.label("Sonido no compatible");
            }
            Audio::SinSalida => {
                ui.label("No hay altavoces");
            }
        }
    }

    fn pintar_imagen(&mut self, ui: &mut Ui) {
        let p = paleta(ui);
        let hueco = ui.available_size();
        let ppp = ui.ctx().pixels_per_point();
        if self.con_zoom() && ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
            let z = ui.input(|i| i.zoom_delta());
            if z != 1.0 {
                self.acercar(z);
            }
        }
        let caja = (hueco - Vec2::splat(4.0)).max(Vec2::splat(16.0)) * self.zoom;
        if self.medios.is_none() {
            let lado = |v: f32| (v * ppp).clamp(1.0, LADO) as u32;
            let q = (self.pagina, lado(caja.x), lado(caja.y));
            if self.pedida != Some(q) {
                self.pedida = Some(q);
                self.pide(Pide::Pagina {
                    n: q.0,
                    ancho: q.1,
                    alto: q.2,
                });
            }
        }
        let Some((n, t)) = &self.textura else {
            if self.aviso.is_none() {
                centrado(ui, "Dibujando…", "");
            }
            return;
        };
        let (n, t) = (*n, load::SizedTexture::from_handle(t));
        // Una foto pequeña no se agranda sola, pero un vídeo o una página sí llenan el hueco.
        let mut escala = (caja.x / t.size.x).min(caja.y / t.size.y);
        if self.con_zoom() && self.tipo != Some(Tipo::Pdf) {
            escala = escala.min(self.zoom.max(1.0) / ppp);
        }
        let medida = t.size * escala;
        ScrollArea::both()
            .id_salt("lienzo")
            .auto_shrink(false)
            .scroll_source(scroll_area::ScrollSource::ALL)
            .show(ui, |ui| {
                let (r, _) = ui.allocate_exact_size(medida.max(hueco), Sense::hover());
                let r = Rect::from_center_size(r.center(), medida);
                let todo = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(t.id, r, todo, Color32::WHITE);
                for (i, (_, z)) in self.hallazgos.iter().enumerate().filter(|(_, h)| h.0 == n) {
                    let a = |x: u16, y: u16| r.lerp_inside(vec2(x.into(), y.into()) / 10_000.0);
                    let z = Rect::from_min_max(a(z[0], z[1]), a(z[2], z[3])).expand(2.0);
                    let actual = i == self.elegido;
                    ui.painter()
                        .rect_filled(z, 1.0, p.aislado.gamma_multiply(0.25));
                    if actual {
                        let s = Stroke::new(2.0, p.aislado);
                        ui.painter().rect_stroke(z, 1.0, s, StrokeKind::Outside);
                        if self.ir_a_zona && n == self.pagina {
                            self.ir_a_zona = false;
                            ui.scroll_to_rect(z, Some(Align::Center));
                        }
                    }
                }
            });
    }

    fn pintar_texto(&mut self, ui: &mut Ui) {
        let letra = TextStyle::Monospace.resolve(ui.style());
        let (ancho, alto) = ui.fonts_mut(|f| (f.glyph_width(&letra, 'm'), f.row_height(&letra)));
        let columnas = ((ui.available_width() - 40.0) / ancho).clamp(10.0, 400.0) as usize;
        self.texto.ajustar(columnas);
        ui.spacing_mut().item_spacing.y = 0.0;
        let total = self.texto.renglones();
        let mut cerca = total == 0;
        Frame::NONE
            .inner_margin(Margin {
                left: 14,
                ..Margin::ZERO
            })
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt("texto")
                    .auto_shrink(false)
                    .show_rows(ui, alto, total, |ui, filas| {
                        cerca |= filas.end + 200 > total;
                        for f in filas {
                            let t = RichText::new(self.texto.renglon(f)).monospace();
                            ui.add(Label::new(t).extend().selectable(true));
                        }
                    });
            });
        let falta = self.texto.mas || self.texto.todo.is_empty();
        if self.texto.lleno() && self.texto.mas {
            self.aviso = Some("Es muy largo: aquí solo se ven los primeros 64 MB.".into());
        } else if cerca && falta && !self.texto.pedido {
            self.texto.pedido = true;
            self.pide(Pide::Leer);
        }
    }
}

pub fn centrado(ui: &mut Ui, titulo: &str, texto: &str) {
    let alto = ui.available_height();
    ui.vertical_centered(|ui| {
        ui.add_space((alto / 2.0 - 40.0).max(8.0));
        ui.label(RichText::new(titulo).size(18.0));
        if !texto.is_empty() {
            parrafo(ui, texto, paleta(ui).tinta);
        }
        // El marco de alrededor llega hasta abajo.
        ui.add_space((ui.available_height() - 1.0).max(0.0));
    });
}

/// Texto centrado que no ocupa todo el ancho, para que se lea bien.
pub fn parrafo(ui: &mut Ui, texto: &str, color: Color32) {
    let ancho = ui.available_width().min(480.0);
    let mut t = text::LayoutJob::simple(
        texto.to_owned(),
        TextStyle::Body.resolve(ui.style()),
        color,
        ancho,
    );
    t.halign = Align::Center;
    let g = ui.painter().layout_job(t);
    let (r, resp) = ui.allocate_exact_size(vec2(ancho, g.size().y), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, texto));
    ui.painter().galley(pos2(r.center().x, r.top()), g, color);
}
