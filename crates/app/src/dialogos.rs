//! Preguntas al usuario. Escape siempre cancela y nunca hay una opción peligrosa por defecto.
use crate::estilo::{cuantos, paleta, principal};
use crate::tareas::{Extraccion, ruta};
use crate::{App, Elegir};
use eframe::egui::*;
use operaciones::{AVISO_EXPORTAR, Conflicto, Secreto};
use std::collections::HashSet;
use std::path::PathBuf;
use zeroize::Zeroizing;

pub enum ConClave {
    Abrir(PathBuf),
    Anidado(String),
    Guardar(HashSet<usize>, Option<usize>),
    Extraer(Extraccion),
    /// Un PDF de la carpeta segura.
    Ver(String),
}

pub enum Dialogo {
    Clave {
        para: ConClave,
        texto: Zeroizing<String>,
        mal: bool,
        ver: bool,
        nuevo: bool,
    },
    Extraer {
        cuales: Option<HashSet<usize>>,
        base: PathBuf,
        nombre: String,
        crear: bool,
    },
    Riesgos {
        x: Extraccion,
        v: Vec<usize>,
        detalles: Vec<String>,
    },
    Existen {
        x: Extraccion,
        detalles: Vec<String>,
    },
    Exportar {
        ids: Vec<String>,
        base: PathBuf,
    },
    Vaciar,
    Informe {
        titulo: String,
        lineas: Vec<String>,
        detalles: Vec<String>,
    },
    Teclas,
}
impl Dialogo {
    pub fn clave(para: ConClave, mal: bool) -> Self {
        Self::Clave {
            para,
            // Con sitio de sobra no se copia al crecer, y no deja restos en memoria.
            texto: Zeroizing::new(String::with_capacity(Secreto::LARGO_MAX * 2)),
            mal,
            ver: false,
            nuevo: true,
        }
    }
}

/// Qué ha contestado el usuario en este fotograma.
enum Respuesta {
    Nada,
    Cancelar,
    Seguir,
    Limpios,
    Con(Conflicto),
    Cambiar,
}

fn lista(ui: &mut Ui, v: &[String]) {
    if v.is_empty() {
        return;
    }
    let p = paleta(ui);
    Frame::NONE
        .stroke(Stroke::new(1.0, p.linea))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            let alto = ui.text_style_height(&TextStyle::Small);
            ScrollArea::vertical()
                .max_height(170.0)
                .auto_shrink([false, true])
                .show_rows(ui, alto, v.len(), |ui, filas| {
                    for t in &v[filas] {
                        ui.add(Label::new(RichText::new(t).small()).truncate())
                            .on_hover_text(t);
                    }
                });
        });
}

fn titulo(ui: &mut Ui, t: &str) {
    ui.label(RichText::new(t).size(19.0));
    ui.add_space(2.0);
}

impl App {
    pub(crate) fn pintar_dialogo(&mut self) {
        let Some(mut d) = self.dialogo.take() else {
            return;
        };
        let ctx = self.ctx.clone();
        let m = Modal::new(Id::unique("dialogo"))
            .frame(Frame::popup(&ctx.global_style()).inner_margin(Margin::same(20)))
            .show(&ctx, |ui| {
                ui.set_width(460.0);
                ui.spacing_mut().item_spacing.y = 10.0;
                contenido(ui, &mut d)
            });
        let r = if m.should_close() {
            Respuesta::Cancelar
        } else {
            m.inner
        };
        if matches!(r, Respuesta::Nada) {
            self.dialogo = Some(d);
            return;
        }
        if matches!(r, Respuesta::Cambiar) {
            if let Dialogo::Extraer { base, .. } | Dialogo::Exportar { base, .. } = &d {
                self.elegir(false, Elegir::Carpeta(base.clone()));
            }
            self.dialogo = Some(d);
            return;
        }
        self.enfocar = true;
        if matches!(r, Respuesta::Cancelar) {
            return;
        }
        match d {
            Dialogo::Clave { para, texto, .. } => {
                if let Some(s) = Secreto::nuevo(texto) {
                    self.con_clave(para, s);
                }
            }
            Dialogo::Extraer {
                cuales,
                base,
                nombre,
                crear,
            } => self.extraer(Extraccion {
                cuales,
                destino: if crear { base.join(nombre) } else { base },
                conflicto: Conflicto::Preguntar,
                aceptar: false,
            }),
            Dialogo::Riesgos { mut x, v, .. } => {
                if matches!(r, Respuesta::Limpios) {
                    let total = self.pila.last().map_or(0, |a| a.c.elementos.len());
                    let mut c = x.cuales.unwrap_or_else(|| (0..total).collect());
                    for i in v {
                        c.remove(&i);
                    }
                    x.cuales = Some(c);
                } else {
                    x.aceptar = true;
                }
                self.extraer(x);
            }
            Dialogo::Existen { mut x, .. } => {
                if let Respuesta::Con(c) = r {
                    x.conflicto = c;
                    self.extraer(x);
                }
            }
            Dialogo::Exportar { ids, base } => self.exportar(ids, base),
            Dialogo::Vaciar => self.vaciar(),
            Dialogo::Informe { .. } | Dialogo::Teclas => {}
        }
    }
}

fn contenido(ui: &mut Ui, d: &mut Dialogo) -> Respuesta {
    let p = paleta(ui);
    let mut r = Respuesta::Nada;
    let cancelar = |ui: &mut Ui, r: &mut Respuesta| {
        if ui.button("Cancelar").clicked() {
            *r = Respuesta::Cancelar;
        }
    };
    match d {
        Dialogo::Clave {
            texto,
            mal,
            ver,
            nuevo,
            ..
        } => {
            titulo(ui, "Contraseña");
            if *mal {
                ui.colored_label(
                    p.bloqueado,
                    "No es correcta, o el archivo está dañado. Prueba otra vez.",
                );
            } else {
                ui.label("Este archivo está protegido. La contraseña no se guarda en el disco.");
            }
            let id = Id::unique("clave");
            let caja = ui.add(
                TextEdit::singleline(&mut **texto)
                    .id(id)
                    .password(!*ver)
                    .char_limit(Secreto::LARGO_MAX / 4)
                    .desired_width(f32::INFINITY),
            );
            caja.widget_info(|| {
                WidgetInfo::labeled(Role::TextInput, true, "Escribe la contraseña")
            });
            // La casilla recuerda lo escrito para «deshacer»: aquí no debe.
            if let Some(mut e) = TextEdit::load_state(ui.ctx(), id) {
                e.clear_undoer();
                e.store(ui.ctx(), id);
            }
            if std::mem::take(nuevo) {
                caja.request_focus();
            }
            ui.checkbox(ver, "Mostrar lo que escribo");
            let listo = !texto.is_empty();
            let intro = caja.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.horizontal(|ui| {
                if principal(ui, "Aceptar", listo).clicked() || (intro && listo) {
                    r = Respuesta::Seguir;
                }
                cancelar(ui, &mut r);
            });
        }
        Dialogo::Extraer {
            cuales,
            base,
            nombre,
            crear,
        } => {
            titulo(
                ui,
                &match cuales {
                    Some(c) => format!("Extraer {} a una carpeta normal", c.len()),
                    None => "Extraer todo a una carpeta normal".into(),
                },
            );
            ui.label("Fuera de la carpeta segura los archivos se abren con tus programas, sin aislamiento.");
            ui.horizontal(|ui| {
                if ui.button("Cambiar carpeta…").clicked() {
                    r = Respuesta::Cambiar;
                }
                ui.add(Label::new(ruta(base)).truncate());
            });
            ui.checkbox(crear, format!("Crear dentro la carpeta «{nombre}»"));
            ui.horizontal(|ui| {
                if principal(ui, "Extraer", true).clicked() {
                    r = Respuesta::Seguir;
                }
                cancelar(ui, &mut r);
            });
        }
        Dialogo::Riesgos { v, detalles, .. } => {
            titulo(ui, "Hay archivos que pueden ser peligrosos");
            ui.label(format!(
                "{}: puede ejecutar algo en tu equipo o esconder su verdadero tipo. Extrae solo lo que esperabas recibir de alguien de confianza.",
                cuantos(v.len(), "archivo")
            ));
            lista(ui, detalles);
            ui.horizontal_wrapped(|ui| {
                if principal(ui, "Extraer sin ellos", true).clicked() {
                    r = Respuesta::Limpios;
                }
                if ui.button("Extraer también los peligrosos").clicked() {
                    r = Respuesta::Seguir;
                }
                cancelar(ui, &mut r);
            });
        }
        Dialogo::Existen { detalles, .. } => {
            titulo(ui, "Ya hay archivos con esos nombres");
            ui.label("Todavía no se ha tocado nada. ¿Qué hago con los que ya existen?");
            lista(ui, detalles);
            ui.horizontal_wrapped(|ui| {
                for (t, c) in [
                    ("Conservar ambos", Conflicto::Renombrar),
                    ("Omitir", Conflicto::Omitir),
                    ("Reemplazar", Conflicto::Reemplazar),
                ] {
                    if ui.button(t).clicked() {
                        r = Respuesta::Con(c);
                    }
                }
                cancelar(ui, &mut r);
            });
        }
        Dialogo::Exportar { ids, base } => {
            titulo(
                ui,
                &if ids.len() == 1 {
                    "Exportar un archivo".to_owned()
                } else {
                    format!("Exportar {}", cuantos(ids.len(), "archivo"))
                },
            );
            ui.colored_label(p.bloqueado, AVISO_EXPORTAR);
            ui.horizontal(|ui| {
                if ui.button("Cambiar carpeta…").clicked() {
                    r = Respuesta::Cambiar;
                }
                ui.add(Label::new(ruta(base)).truncate());
            });
            ui.horizontal(|ui| {
                if ui.button("Exportar sin protección").clicked() {
                    r = Respuesta::Seguir;
                }
                cancelar(ui, &mut r);
            });
        }
        Dialogo::Vaciar => {
            titulo(ui, "¿Vaciar la carpeta segura?");
            ui.label("Se borra todo lo guardado en ella y no se puede deshacer. Los comprimidos originales no se tocan.");
            ui.horizontal(|ui| {
                if ui.button("Vaciar").clicked() {
                    r = Respuesta::Seguir;
                }
                cancelar(ui, &mut r);
            });
        }
        Dialogo::Informe {
            titulo: t,
            lineas,
            detalles,
        } => {
            titulo(ui, t);
            for l in lineas {
                ui.label(l.as_str());
            }
            lista(ui, detalles);
            let b = principal(ui, "Entendido", true);
            if ui.memory(|m| m.focused().is_none()) {
                b.request_focus();
            }
            if b.clicked() {
                r = Respuesta::Cancelar;
            }
        }
        Dialogo::Teclas => {
            titulo(ui, "Teclas");
            Grid::new("teclas")
                .num_columns(2)
                .spacing([24.0, 6.0])
                .show(ui, |ui| {
                    for (k, t) in [
                        ("Ctrl+O", "Abrir un comprimido"),
                        (
                            "Flechas, Espacio, Intro",
                            "Recorrer la lista, marcar y abrir",
                        ),
                        ("Ctrl+A, Ctrl+D", "Marcar todo o nada"),
                        ("Ctrl+G", "Abrir en la carpeta segura"),
                        ("Ctrl+E", "Extraer o exportar"),
                        ("Ctrl+1, Ctrl+2", "Ver el comprimido o la carpeta segura"),
                        ("Alt+Izquierda", "Volver al comprimido anterior"),
                        ("Ctrl con + - 0", "Acercar, alejar y ajustar"),
                        ("Ctrl+RePág, Ctrl+AvPág", "Página anterior y siguiente"),
                        ("Ctrl+F", "Buscar en el PDF"),
                        ("Ctrl+Espacio", "Reproducir o pausar"),
                        (
                            "Ctrl+Izquierda, Ctrl+Derecha",
                            "Retroceder o avanzar 5 segundos",
                        ),
                        ("F11, Ctrl+W", "Pantalla completa y cerrar el visor"),
                        ("Tab, Escape", "Ir al siguiente control y cancelar"),
                    ] {
                        ui.strong(k);
                        ui.label(t);
                        ui.end_row();
                    }
                });
            if principal(ui, "Cerrar", true).clicked() {
                r = Respuesta::Cancelar;
            }
        }
    }
    r
}
