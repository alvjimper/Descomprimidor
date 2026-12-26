//! Ventana de la app. Solo muestra y pregunta: abrir, extraer y dibujar lo hacen
//! `operaciones` y los procesos aislados.
#![deny(unsafe_code)]

mod dialogos;
pub mod escritorio;
mod estilo;
mod hilo;
pub mod lista;
pub mod panel;
mod tareas;
mod texto;

use dialogos::{ConClave, Dialogo};
use eframe::egui::{self, *};
use estilo::{Estado, cuantos, duracion, paleta, principal, tamano};
use lista::{Accion, Arbol, Entrada, Orden};
use operaciones::{Boveda, Comprimido, Guardado, Progreso};
use panel::{Panel as Visor, Pedido, centrado, parrafo};
use politica::{Bloqueo, Tipo, visible};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use tareas::Tarea;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
enum Tema {
    Sistema,
    Claro,
    Oscuro,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Ajustes {
    tema: Tema,
    vaciar_al_cerrar: bool,
    volumen: u8,
    orden: Orden,
}
impl Default for Ajustes {
    fn default() -> Self {
        Self {
            tema: Tema::Sistema,
            vaciar_al_cerrar: false,
            volumen: 70,
            orden: Orden::Nombre,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pestana {
    Comprimido,
    Segura,
}

pub enum Elegir {
    Comprimido,
    Carpeta(PathBuf),
}
type Selector = Arc<dyn Fn(Elegir) -> Option<PathBuf> + Send + Sync>;

struct Abierto {
    c: Arc<Comprimido>,
    nombre: String,
    /// Qué se puede ver, por posición. Cambia si el contenido resulta ser otro.
    estados: Vec<Result<Tipo, String>>,
    /// Identificador en la carpeta segura de lo ya guardado.
    guardado: HashMap<usize, String>,
    bloqueados: usize,
    arbol: Arbol,
    /// Está dentro de la carpeta segura.
    anidado: bool,
}

pub struct App {
    ctx: Context,
    base: Option<PathBuf>,
    boveda: Result<Arc<Mutex<Boveda>>, String>,
    guardados: Vec<Guardado>,
    arbol_segura: Arbol,
    /// El último es el que se ve; los demás son los que lo contienen.
    pila: Vec<Abierto>,
    pestana: Pestana,
    visor: Option<Visor>,
    /// Visores cerrándose: hay que esperarlos antes de vaciar la carpeta.
    cerrandose: Vec<JoinHandle<()>>,
    completa: bool,
    tarea: Option<Tarea>,
    dialogo: Option<Dialogo>,
    nota: Option<(bool, String)>,
    ajustes: Ajustes,
    selector: Selector,
    eligiendo: Option<(bool, Receiver<Option<PathBuf>>)>,
    cerrando: bool,
    enfocar: bool,
}

fn leer_ajustes(r: &Path) -> Option<Ajustes> {
    let abrir = || File::open(r).ok();
    if let Ok(a) = protocolo::recibir_hasta(&mut abrir()?, 1024) {
        return Some(a);
    }
    // Los de antes de poder ordenar la lista.
    let (tema, vaciar_al_cerrar, volumen) = protocolo::recibir_hasta(&mut abrir()?, 1024).ok()?;
    Some(Ajustes {
        tema,
        vaciar_al_cerrar,
        volumen,
        ..Default::default()
    })
}

fn corto(n: &str) -> String {
    let mut s: String = n.chars().take(300).collect();
    if s.len() < n.len() {
        s.push('…');
    }
    visible(&s)
}

impl App {
    pub fn carpeta_de_datos() -> Option<PathBuf> {
        Boveda::sitio()?.parent().map(Path::to_owned)
    }

    pub fn nueva(ctx: &Context, base: Option<PathBuf>) -> Self {
        estilo::aplicar(ctx);
        let boveda = match &base {
            Some(b) => Boveda::abrir(&b.join("segura")).map_err(|e| e.to_string()),
            None => Err("Windows no indica dónde guardar los datos de la app".into()),
        };
        let ajustes = base
            .as_ref()
            .filter(|b| operaciones::sistema::exigir_local(b).is_ok())
            .and_then(|b| leer_ajustes(&b.join("ajustes")))
            .unwrap_or_default();
        let nota = boveda.as_ref().err().map(|e| {
            (
                true,
                format!("La carpeta segura no está disponible: {e}. Solo se puede extraer a una carpeta normal."),
            )
        });
        let nota = nota.or_else(|| {
            let n = boveda.as_ref().ok()?.recuperados;
            (n > 0).then(|| (
                true,
                format!("El índice de la carpeta segura estaba estropeado. No se ha borrado nada, pero se ha perdido el nombre de {}: aparece como «recuperado».", cuantos(n, "archivo")),
            ))
        });
        let guardados = boveda
            .as_ref()
            .map_or(Vec::new(), |b| b.elementos().to_vec());
        let mut s = Self {
            ctx: ctx.clone(),
            base,
            boveda: boveda.map(|b| Arc::new(Mutex::new(b))),
            guardados: Vec::new(),
            arbol_segura: Arbol::default(),
            pila: Vec::new(),
            pestana: Pestana::Comprimido,
            visor: None,
            cerrandose: Vec::new(),
            completa: false,
            tarea: None,
            dialogo: None,
            nota,
            ajustes,
            selector: Arc::new(|_| None),
            eligiendo: None,
            cerrando: false,
            enfocar: false,
        };
        s.poner_guardados(guardados);
        s.poner_tema();
        s
    }

    /// Diálogos de Windows para elegir archivos, por delante de esta ventana.
    pub fn con_dialogos(&mut self, cc: &eframe::CreationContext) {
        let d = rfd::FileDialog::new().set_parent(cc);
        self.con_selector(Arc::new(move |que| match que {
            Elegir::Comprimido => d
                .clone()
                .set_title("Abrir un comprimido")
                .add_filter(
                    "Comprimidos",
                    &[
                        "zip", "7z", "rar", "tar", "gz", "tgz", "xz", "txz", "zst", "001", "01",
                    ],
                )
                .add_filter("Todos los archivos", &["*"])
                .pick_file(),
            Elegir::Carpeta(desde) => d
                .clone()
                .set_title("Elegir la carpeta de destino")
                .set_directory(desde)
                .pick_folder(),
        }));
    }
    pub fn con_selector(&mut self, s: Selector) {
        self.selector = s;
    }

    fn poner_tema(&self) {
        self.ctx.set_theme(match self.ajustes.tema {
            Tema::Sistema => ThemePreference::System,
            Tema::Claro => ThemePreference::Light,
            Tema::Oscuro => ThemePreference::Dark,
        });
    }
    fn guardar_ajustes(&mut self) {
        let Some(b) = &self.base else { return };
        let r = fs::create_dir_all(b)
            .and_then(|()| File::create(b.join("ajustes")))
            .and_then(|mut f| protocolo::escribir(&mut f, &self.ajustes, 1024));
        if let Err(e) = r {
            self.nota = Some((true, format!("No se pudieron guardar los ajustes: {e}")));
        }
    }

    fn poner_guardados(&mut self, v: Vec<Guardado>) {
        self.arbol_segura = Arbol::nuevo(
            v.iter()
                .map(|g| {
                    let mut partes = vec![g.origen.clone()];
                    partes.extend(g.partes.iter().cloned());
                    Entrada {
                        partes,
                        carpeta: false,
                        bytes: Some(g.bytes),
                    }
                })
                .collect(),
            self.ajustes.orden,
        );
        self.guardados = v;
    }

    fn abierto(c: Comprimido, nombre: String, anidado: bool, orden: Orden) -> Abierto {
        let mut bloqueados = 0;
        let mut entradas = Vec::with_capacity(c.elementos.len());
        let mut estados = Vec::with_capacity(c.elementos.len());
        for (i, e) in c.elementos.iter().enumerate() {
            let estado = c.permitido(i);
            let carpeta = e.carpeta && e.ruta.is_ok();
            bloqueados += usize::from(!carpeta && estado.is_err());
            estados.push(estado.map_err(|b| motivo(&b)));
            entradas.push(Entrada {
                partes: match &e.ruta {
                    Ok(r) => r.clone(),
                    Err(_) => vec![corto(&e.nombre)],
                },
                carpeta,
                bytes: e.bytes,
            });
        }
        Abierto {
            c: Arc::new(c),
            nombre,
            estados,
            guardado: HashMap::new(),
            bloqueados,
            arbol: Arbol::nuevo(entradas, orden),
            anidado,
        }
    }

    /// Si toca devolver el teclado a la lista. Con una pregunta en pantalla, o recién quitada,
    /// egui no se lo daría y además se lo quitaría a ella: se espera.
    fn toca_enfocar(&mut self) -> bool {
        if !self.enfocar || self.dialogo.is_some() {
            return false;
        }
        if self.ctx.memory(|m| m.top_modal_layer().is_some()) {
            self.ctx.request_repaint();
            return false;
        }
        std::mem::take(&mut self.enfocar)
    }

    fn cerrar_visor(&mut self) {
        self.cerrandose.retain(|h| !h.is_finished());
        if let Some(v) = self.visor.take() {
            self.cerrandose.push(std::thread::spawn(move || v.cerrar()));
        }
        self.poner_completa(false);
        self.enfocar = true;
    }
    fn poner_completa(&mut self, si: bool) {
        if self.completa != si {
            self.completa = si;
            self.ctx.send_viewport_cmd(ViewportCommand::Fullscreen(si));
        }
    }

    /// Cierra los visores, y vacía la carpeta segura si así se ha pedido.
    pub fn salir(&mut self) {
        if let Some(t) = self.tarea.take() {
            t.cancelar();
            t.esperar();
        }
        self.cerrar_visor();
        for h in self.cerrandose.drain(..) {
            let _ = h.join();
        }
        self.pila.clear();
        if let Ok(b) = std::mem::replace(&mut self.boveda, Err("cerrada".into())) {
            b.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .vaciar_al_cerrar = self.ajustes.vaciar_al_cerrar;
        }
    }

    // ---- Ventana ----

    pub fn pintar(&mut self, ui: &mut Ui) {
        self.recibir();
        self.entrada_externa(ui);
        ui.painter()
            .rect_filled(ui.ctx().content_rect(), 0.0, paleta(ui).fondo);
        let libre = self.dialogo.is_none();
        if libre {
            self.teclas(ui);
        }
        ui.add_enabled_ui(libre, |ui| {
            if self.completa && self.visor.is_some() {
                self.pintar_visor(ui);
                return;
            }
            self.barra(ui);
            self.pie(ui);
            if self.pila.is_empty() && self.guardados.is_empty() && self.visor.is_none() {
                egui::CentralPanel::default().show(ui, |ui| self.bienvenida(ui));
                return;
            }
            let ancho = (ui.available_width() * 0.42).clamp(300.0, 480.0);
            egui::Panel::left("lista")
                .default_size(ancho)
                .size_range(280.0..=(ui.available_width() - 340.0).max(290.0))
                .resizable(true)
                .frame(Frame::NONE.inner_margin(Margin::symmetric(10, 8)))
                .show(ui, |ui| self.izquierda(ui));
            egui::CentralPanel::default()
                .frame(Frame::NONE.inner_margin(Margin::same(10)))
                .show(ui, |ui| self.pintar_visor(ui));
        });
        self.pintar_dialogo();
        self.zona_de_soltar(ui);
    }

    fn entrada_externa(&mut self, ui: &Ui) {
        if let Some((abrir, rx)) = &self.eligiendo
            && let Ok(r) = rx.try_recv()
        {
            let abrir = *abrir;
            self.eligiendo = None;
            match (r, &mut self.dialogo) {
                (Some(r), _) if abrir => self.abrir_ruta(r),
                (Some(r), Some(Dialogo::Extraer { base, .. } | Dialogo::Exportar { base, .. })) => {
                    *base = r;
                }
                _ => {}
            }
        }
        let soltados: Vec<PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(r) = soltados.first()
            && self.dialogo.is_none()
        {
            self.abrir_ruta(r.clone());
            if !operaciones::mismo_comprimido(&soltados) {
                self.nota = Some((
                    false,
                    "Se abre un comprimido cada vez: he abierto el primero.".into(),
                ));
            }
        }
        if ui.input(|i| i.viewport().close_requested())
            && let Some(t) = &self.tarea
        {
            // Primero se borra lo que esté a medias.
            t.cancelar();
            self.cerrando = true;
            self.ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
    }

    fn elegir(&mut self, abrir: bool, que: Elegir) {
        if self.eligiendo.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (s, ctx) = (self.selector.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(s(que));
            ctx.request_repaint();
        });
        self.eligiendo = Some((abrir, rx));
    }

    fn teclas(&mut self, ui: &Ui) {
        let t = |m, k| ui.input_mut(|i| i.consume_key(m, k));
        if t(Modifiers::CTRL, Key::O) {
            self.elegir(true, Elegir::Comprimido);
        }
        if t(Modifiers::NONE, Key::F1) {
            self.dialogo = Some(Dialogo::Teclas);
        }
        if t(Modifiers::CTRL, Key::Num1) {
            self.pestana = Pestana::Comprimido;
            self.enfocar = true;
        }
        if t(Modifiers::CTRL, Key::Num2) {
            self.pestana = Pestana::Segura;
            self.enfocar = true;
        }
        if self.completa {
            if t(Modifiers::NONE, Key::Escape) {
                self.poner_completa(false);
            }
            return;
        }
        // En una casilla de texto, Ctrl+A y compañía son de la casilla.
        if ui.ctx().text_edit_focused() {
            return;
        }
        if t(Modifiers::CTRL, Key::A) {
            self.lista_actual().marcar_todo(true);
        }
        if t(Modifiers::CTRL, Key::D) {
            self.lista_actual().marcar_todo(false);
        }
        if t(Modifiers::ALT, Key::ArrowLeft) {
            self.volver();
        }
        if t(Modifiers::CTRL, Key::E) {
            match self.pestana {
                Pestana::Comprimido => self.pedir_extraer(None, None),
                Pestana::Segura => self.pedir_exportar(None, None),
            }
        }
        if t(Modifiers::CTRL, Key::G) && self.pestana == Pestana::Comprimido {
            self.guardar_marcados();
        }
    }

    fn lista_actual(&mut self) -> &mut Arbol {
        match (self.pestana, self.pila.last_mut()) {
            (Pestana::Comprimido, Some(a)) => &mut a.arbol,
            _ => &mut self.arbol_segura,
        }
    }

    fn volver(&mut self) {
        if self.pila.len() > 1 && self.tarea.is_none() {
            self.pila.pop();
            self.enfocar = true;
        }
    }

    fn barra(&mut self, ui: &mut Ui) {
        let p = paleta(ui);
        egui::Panel::top("barra")
            .frame(
                Frame::NONE
                    .fill(p.panel)
                    .inner_margin(Margin::symmetric(12, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let libre = self.tarea.is_none();
                    if ui
                        .add_enabled(libre, Button::new("Abrir comprimido…"))
                        .on_hover_text("Ctrl+O")
                        .clicked()
                    {
                        self.elegir(true, Elegir::Comprimido);
                    }
                    if self.pila.len() > 1
                        && ui
                            .add_enabled(libre, Button::new("Volver"))
                            .on_hover_text("Alt+Izquierda")
                            .clicked()
                    {
                        self.volver();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Teclas").on_hover_text("F1").clicked() {
                            self.dialogo = Some(Dialogo::Teclas);
                        }
                        let antes = self.ajustes.tema;
                        let combo = ComboBox::from_id_salt("tema")
                            .selected_text(match antes {
                                Tema::Sistema => "Tema de Windows",
                                Tema::Claro => "Tema claro",
                                Tema::Oscuro => "Tema oscuro",
                            })
                            .show_ui(ui, |ui| {
                                for (t, n) in [
                                    (Tema::Sistema, "Tema de Windows"),
                                    (Tema::Claro, "Tema claro"),
                                    (Tema::Oscuro, "Tema oscuro"),
                                ] {
                                    ui.selectable_value(&mut self.ajustes.tema, t, n);
                                }
                            });
                        combo.response.widget_info(|| {
                            WidgetInfo::labeled(Role::ComboBox, true, "Tema de la ventana")
                        });
                        if antes != self.ajustes.tema {
                            self.poner_tema();
                            self.guardar_ajustes();
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let v: Vec<&str> =
                                self.pila.iter().map(|a| a.nombre.as_str()).collect();
                            ui.add(Label::new(RichText::new(v.join("  ›  ")).strong()).truncate());
                        });
                    });
                });
            });
    }

    fn pie(&mut self, ui: &mut Ui) {
        if self.tarea.is_none() && self.nota.is_none() {
            return;
        }
        let p = paleta(ui);
        egui::Panel::bottom("pie")
            .frame(
                Frame::NONE
                    .fill(p.panel)
                    .inner_margin(Margin::symmetric(12, 8)),
            )
            .show(ui, |ui| {
                if let Some(t) = &self.tarea {
                    let g = t.progreso();
                    ui.horizontal(|ui| {
                        if ui.button("Cancelar").clicked() {
                            t.cancelar();
                        }
                        let parte = g.and_then(|g| {
                            g.total
                                .filter(|t| *t > 0)
                                .map(|t| (g.bytes as f32 / t as f32).min(1.0))
                        });
                        let mut barra = ProgressBar::new(parte.unwrap_or(0.0))
                            .desired_width(200.0)
                            .desired_height(10.0)
                            .fill(p.acento);
                        if parte.is_none() {
                            barra = barra.animate(true);
                        }
                        ui.add(barra);
                        let que = if t.cancelada() {
                            "Cancelando…"
                        } else {
                            &t.que
                        };
                        let datos = g.map_or(String::new(), |g| avance(&g));
                        ui.add(Label::new(format!("{que}  {datos}")).truncate());
                    });
                    self.ctx
                        .request_repaint_after(std::time::Duration::from_millis(100));
                } else if let Some((mal, t)) = &self.nota {
                    let c = if *mal { p.bloqueado } else { p.tinta };
                    let cerrar = ui
                        .horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let b = ui.button("Entendido").clicked();
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add(Label::new(RichText::new(t).color(c)).wrap());
                                });
                                b
                            })
                            .inner
                        })
                        .inner;
                    if cerrar {
                        self.nota = None;
                    }
                }
            });
    }

    fn bienvenida(&mut self, ui: &mut Ui) {
        let p = paleta(ui);
        let r = ui.available_rect_before_wrap().shrink(18.0);
        ui.painter().rect(
            r,
            0.0,
            p.panel,
            Stroke::new(3.0, p.aislado),
            StrokeKind::Inside,
        );
        ui.scope_builder(UiBuilder::new().max_rect(r.shrink(24.0)), |ui| {
            let alto = ui.available_height();
            ui.vertical_centered(|ui| {
                ui.add_space((alto / 2.0 - 90.0).max(0.0));
                ui.heading("Suelta aquí un archivo comprimido");
                ui.add_space(4.0);
                ui.label("ZIP, 7z, RAR, TAR, GZ, XZ y ZST");
                ui.add_space(14.0);
                if principal(ui, "Abrir comprimido…", self.tarea.is_none()).clicked() {
                    self.elegir(true, Elegir::Comprimido);
                }
                ui.add_space(18.0);
                parrafo(
                    ui,
                    "Podrás ver lo que hay dentro sin sacarlo a tu equipo. Cada archivo se abre aislado: no puede ejecutar nada, usar Internet ni leer tus carpetas.",
                    p.tenue,
                );
            });
        });
    }

    fn izquierda(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let n = self.guardados.len();
            for (cual, t) in [
                (Pestana::Comprimido, "Comprimido".to_owned()),
                (Pestana::Segura, format!("Carpeta segura ({n})")),
            ] {
                let r = ui.selectable_label(self.pestana == cual, t);
                if r.clicked() {
                    self.pestana = cual;
                    self.enfocar = true;
                }
            }
        });
        match self.pestana {
            Pestana::Comprimido => self.lista_comprimido(ui),
            Pestana::Segura => self.lista_segura(ui),
        }
    }

    fn lista_comprimido(&mut self, ui: &mut Ui) {
        const NOMBRE: &str = "Contenido del comprimido";
        let enfocar = self.toca_enfocar();
        let libre = self.tarea.is_none();
        let segura = self.boveda.is_ok();
        let viendo = self.visor.as_ref().map(|v| v.id.clone());
        let Some(a) = self.pila.last_mut() else {
            centrado(
                ui,
                "No hay ningún comprimido abierto",
                "Suéltalo en la ventana o pulsa Ctrl+O.",
            );
            return;
        };
        let marcados = a.arbol.cuantos_marcados();
        let (mut guardar, mut extraer) = (false, false);
        egui::Panel::bottom("acciones")
            .frame(Frame::NONE.inner_margin(Margin {
                top: 8,
                ..Margin::ZERO
            }))
            .show_separator_line(false)
            .show(ui, |ui| {
                detalle(
                    ui,
                    a.arbol.actual().map(|i| {
                        let e = &a.c.elementos[i];
                        let (s, t) = estado(a, i, viendo.as_deref());
                        (e.nombre.as_str(), s, t)
                    }),
                );
                let (g, x) = match marcados {
                    0 => (
                        "Abrir todo en la carpeta segura".to_owned(),
                        "Extraer todo…".to_owned(),
                    ),
                    n => (
                        format!("Abrir {n} en la carpeta segura"),
                        format!("Extraer {n}…"),
                    ),
                };
                ui.horizontal_wrapped(|ui| {
                    guardar = principal(ui, g, libre && segura)
                        .on_hover_text("Ctrl+G. Quedan guardados en la app y solo se ven aquí.")
                        .clicked();
                    extraer = ui
                        .add_enabled(libre, Button::new(x))
                        .on_hover_text("Ctrl+E. Salen a una carpeta normal, sin protección.")
                        .clicked();
                });
            });
        let mut resumen = cuantos(a.c.elementos.len(), "elemento");
        if a.bloqueados > 0 {
            resumen += &format!(", {}", cuantos(a.bloqueados, "bloqueado"));
        }
        ui.label(RichText::new(resumen).small().color(paleta(ui).tenue));
        if enfocar {
            ui.memory_mut(|m| m.request_focus(Id::unique(NOMBRE)));
        }
        // La lista se saca un momento para poder consultar lo demás.
        let mut arbol = std::mem::take(&mut a.arbol);
        let accion = arbol.mostrar(ui, NOMBRE, |i| estado(a, i, viendo.as_deref()).0);
        a.arbol = arbol;
        match accion {
            Some(Accion::Abrir(i)) => self.abrir_elemento(i),
            Some(Accion::Fuera(v)) => self.soltado_fuera(v),
            Some(Accion::Ordenar(o)) => self.ordenar(o),
            _ => {}
        }
        if guardar {
            self.guardar_marcados();
        }
        if extraer {
            self.pedir_extraer(None, None);
        }
    }

    fn lista_segura(&mut self, ui: &mut Ui) {
        const NOMBRE: &str = "Contenido de la carpeta segura";
        let enfocar = self.toca_enfocar();
        let libre = self.tarea.is_none();
        let viendo = self.visor.as_ref().map(|v| v.id.clone());
        let hay = !self.arbol_segura.vacio();
        let (mut exportar, mut vaciar) = (false, false);
        egui::Panel::bottom("acciones-segura")
            .frame(Frame::NONE.inner_margin(Margin {
                top: 8,
                ..Margin::ZERO
            }))
            .show_separator_line(false)
            .show(ui, |ui| {
                let g = self
                    .arbol_segura
                    .actual()
                    .and_then(|i| self.guardados.get(i));
                detalle(
                    ui,
                    g.map(|g| {
                        let s = if viendo.as_deref() == Some(g.id()) {
                            Estado::Aislado
                        } else {
                            Estado::Guardado
                        };
                        (
                            g.partes.last().map_or("", String::as_str),
                            s,
                            format!("Tipo: {}. Viene de {}.", g.tipo, visible(&g.origen)),
                        )
                    }),
                );
                ui.horizontal_wrapped(|ui| {
                    let n = self.arbol_segura.cuantos_marcados();
                    let t = if n > 0 {
                        format!("Exportar {n}…")
                    } else {
                        "Exportar…".into()
                    };
                    exportar = ui
                        .add_enabled(libre && (n > 0 || g.is_some()), Button::new(t))
                        .on_hover_text("Ctrl+E. Saca una copia a una carpeta normal.")
                        .clicked();
                    vaciar = ui
                        .add_enabled(libre && hay, Button::new("Vaciar carpeta segura…"))
                        .clicked();
                });
                let r = ui.checkbox(
                    &mut self.ajustes.vaciar_al_cerrar,
                    "Vaciarla al cerrar la app",
                );
                if r.changed() {
                    self.guardar_ajustes();
                }
            });
        if enfocar {
            ui.memory_mut(|m| m.request_focus(Id::unique(NOMBRE)));
        }
        if !hay {
            let e = self.boveda.as_ref().err().cloned().unwrap_or_else(|| {
                "Aquí queda lo que abras en la carpeta segura, hasta que la vacíes.".into()
            });
            centrado(ui, "La carpeta segura está vacía", &e);
            return;
        }
        let g = &self.guardados;
        let accion = self.arbol_segura.mostrar(ui, NOMBRE, |i| {
            if viendo.as_deref() == Some(g[i].id()) {
                Estado::Aislado
            } else {
                Estado::Guardado
            }
        });
        match accion {
            Some(Accion::Abrir(i)) => {
                let id = self.guardados[i].id().to_owned();
                self.ver(&id);
            }
            Some(Accion::Fuera(v)) => self.soltado_fuera(v),
            Some(Accion::Ordenar(o)) => self.ordenar(o),
            _ => {}
        }
        if exportar {
            self.pedir_exportar(None, None);
        }
        if vaciar {
            self.dialogo = Some(Dialogo::Vaciar);
        }
    }

    fn ordenar(&mut self, orden: Orden) {
        self.ajustes.orden = orden;
        self.arbol_segura.ordenar(orden);
        for a in &mut self.pila {
            a.arbol.ordenar(orden);
        }
        self.guardar_ajustes();
    }

    fn soltado_fuera(&mut self, v: Vec<usize>) {
        if v.is_empty() || self.tarea.is_some() {
            return;
        }
        match escritorio::carpeta_bajo_el_raton() {
            Some(c) => self.soltar_en(v, c),
            None => {
                self.nota = Some((
                    false,
                    "Para sacar archivos, suéltalos en una carpeta del Explorador o en el escritorio.".into(),
                ));
            }
        }
    }
    /// Soltar en una carpeta equivale a pedir la extracción allí: siempre se confirma.
    fn soltar_en(&mut self, v: Vec<usize>, carpeta: PathBuf) {
        match self.pestana {
            Pestana::Comprimido => self.pedir_extraer(Some(v), Some(carpeta)),
            Pestana::Segura => self.pedir_exportar(Some(v), Some(carpeta)),
        }
    }

    fn pintar_visor(&mut self, ui: &mut Ui) {
        let Some(v) = &mut self.visor else {
            centrado(
                ui,
                "Elige un archivo para verlo aquí",
                "Doble clic o Intro. Se abrirá aislado, sin salir de la app.",
            );
            return;
        };
        let pedido = v.mostrar(ui, self.completa, self.ajustes.volumen);
        if let Some(mal) = v.sin_clave {
            let id = v.id.clone();
            self.cerrar_visor();
            self.dialogo = Some(Dialogo::clave(ConClave::Ver(id), mal));
            return;
        }
        match pedido {
            Some(Pedido::Cerrar) => self.cerrar_visor(),
            Some(Pedido::PantallaCompleta) => self.poner_completa(!self.completa),
            Some(Pedido::Volumen(n)) => {
                self.ajustes.volumen = n;
                self.guardar_ajustes();
            }
            None => {}
        }
    }

    fn zona_de_soltar(&self, ui: &Ui) {
        if ui.input(|i| i.raw.hovered_files.is_empty()) || self.dialogo.is_some() {
            return;
        }
        let p = paleta(ui);
        let r = ui.ctx().content_rect();
        let d = ui
            .ctx()
            .layer_painter(LayerId::new(Order::Foreground, Id::unique("soltar")));
        d.rect_filled(r, 0.0, p.fondo.gamma_multiply(0.9));
        d.rect_stroke(
            r.shrink(12.0),
            0.0,
            Stroke::new(4.0, p.acento),
            StrokeKind::Inside,
        );
        d.text(
            r.center(),
            Align2::CENTER_CENTER,
            "Suelta para ver lo que hay dentro",
            TextStyle::Heading.resolve(ui.style()),
            p.tinta,
        );
    }

    // ---- Consultas para las pruebas ----

    pub fn ocupada(&self) -> bool {
        self.tarea.is_some() || self.eligiendo.is_some()
    }
    pub fn visor(&self) -> Option<&Visor> {
        self.visor.as_ref()
    }
    pub fn a_pantalla_completa(&self) -> bool {
        self.completa
    }
    pub fn simular_soltar(&mut self, v: Vec<usize>, carpeta: PathBuf) {
        self.soltar_en(v, carpeta);
    }
}

fn motivo(b: &Bloqueo) -> String {
    match b {
        Bloqueo::Ruta(m) => format!("No se extrae nunca: {m}."),
        b => format!("No se abre aquí: {b}."),
    }
}

fn estado(a: &Abierto, i: usize, viendo: Option<&str>) -> (Estado, String) {
    match (&a.estados[i], a.guardado.get(&i)) {
        (Err(m), _) => (Estado::Bloqueado, m.clone()),
        (Ok(t), Some(id)) if Some(id.as_str()) == viendo => {
            (Estado::Aislado, format!("Tipo: {t}."))
        }
        (Ok(t), Some(_)) => (Estado::Guardado, format!("Tipo: {t}.")),
        (Ok(t), None) => {
            let c = if a.c.elementos[i].cifrado {
                " Pide contraseña."
            } else {
                ""
            };
            (Estado::Permitido, format!("Tipo: {t}.{c}"))
        }
    }
}

/// Explica el archivo bajo el cursor. Ocupa siempre lo mismo para que la lista no salte.
fn detalle(ui: &mut Ui, d: Option<(&str, Estado, String)>) {
    let p = paleta(ui);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 74.0),
        Layout::top_down(Align::Min),
        |ui| {
            ui.set_min_height(74.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            let Some((nombre, e, texto)) = d else {
                ui.label(
                    RichText::new("Las flechas recorren la lista, Espacio marca e Intro abre.")
                        .color(p.tenue),
                );
                return;
            };
            ui.add(Label::new(RichText::new(corto(nombre)).strong()).truncate());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 20.0), Sense::hover());
                e.dibujar(ui, r.center());
                ui.colored_label(e.color(&p), e.nombre());
            });
            ui.add(Label::new(RichText::new(texto).small()).wrap());
        },
    );
}

fn avance(g: &Progreso) -> String {
    let mut s = match g.total {
        Some(t) => format!("{} de {}", tamano(g.bytes), tamano(t)),
        None => tamano(g.bytes),
    };
    if g.transcurrido.as_millis() > 500 {
        s += &format!(", {}/s", tamano(g.por_segundo() as u64));
        if let Some(r) = g.restante() {
            s += &format!(", quedan {}", duracion(r.as_secs() + 1));
        }
    }
    s
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.pintar(ui);
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.salir();
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ajustes_de_la_version_anterior() {
        let r = std::env::temp_dir().join(format!("ajustes-{}", std::process::id()));
        let mut f = File::create(&r).unwrap();
        protocolo::escribir(&mut f, &(Tema::Oscuro, true, 33u8), 1024).unwrap();
        drop(f);
        let a = leer_ajustes(&r).unwrap();
        assert!(a.tema == Tema::Oscuro && a.vaciar_al_cerrar && a.volumen == 33);
        assert_eq!(a.orden, Orden::Nombre);
        fs::write(&r, b"basura").unwrap();
        assert!(leer_ajustes(&r).is_none());
        fs::remove_file(r).unwrap();
    }
}
