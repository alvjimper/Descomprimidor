//! Trabajos en segundo plano. Cada uno devuelve qué hacer con el resultado, y eso
//! se ejecuta ya en el hilo de la ventana.
use crate::dialogos::{ConClave, Dialogo};
use crate::estilo::{asegurar_letras, cuantos, tamano};
use crate::{App, Pestana, Visor, corto, motivo};
use eframe::egui::ViewportCommand;
use operaciones::{
    Apertura, Conflicto, ErrorOp, Informe, InformeSeguro, Opciones, Progreso, Resultado, Secreto,
};
use politica::{Limites, Tipo};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};

type Despues = Box<dyn FnOnce(&mut App) + Send>;

pub struct Tarea {
    pub que: String,
    control: Control,
    fin: Receiver<Despues>,
}
#[derive(Clone, Default)]
pub struct Control {
    parar: Arc<AtomicBool>,
    progreso: Arc<Mutex<Option<Progreso>>>,
}
impl Control {
    fn apuntar(&self) -> impl FnMut(Progreso) + use<> {
        let p = self.progreso.clone();
        move |v| *p.lock().unwrap_or_else(PoisonError::into_inner) = Some(v)
    }
}
impl Tarea {
    pub fn cancelar(&self) {
        self.control.parar.store(true, Ordering::Relaxed);
    }
    pub fn cancelada(&self) -> bool {
        self.control.parar.load(Ordering::Relaxed)
    }
    pub fn progreso(&self) -> Option<Progreso> {
        *self
            .control
            .progreso
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
    pub fn esperar(self) {
        let _ = self.fin.recv();
    }
}

#[derive(Clone)]
pub struct Extraccion {
    /// `None` es todo.
    pub cuales: Option<HashSet<usize>>,
    pub destino: PathBuf,
    pub conflicto: Conflicto,
    pub aceptar: bool,
}

/// «viaje.tar.gz» pasa a «viaje».
pub fn sin_extension(n: &str) -> String {
    let quitar = |n: &str| {
        n.rsplit_once('.')
            .map_or(n.to_owned(), |(b, _)| b.to_owned())
    };
    let mut b = quitar(n);
    if b.to_lowercase().ends_with(".tar") {
        b = quitar(&b);
    }
    let b = b.trim_end_matches(['.', ' ']);
    if b.is_empty() {
        "extraído".into()
    } else {
        b.into()
    }
}

impl App {
    fn lanzar<F>(&mut self, que: String, f: F)
    where
        F: FnOnce(&Control) -> Despues + Send + 'static,
    {
        if self.tarea.is_some() {
            return;
        }
        self.nota = None;
        let (tx, fin) = channel();
        let control = Control::default();
        let (k, ctx) = (control.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(f(&k));
            ctx.request_repaint();
        });
        self.tarea = Some(Tarea { que, control, fin });
    }

    pub(crate) fn recibir(&mut self) {
        let Some(t) = &self.tarea else { return };
        match t.fin.try_recv() {
            Ok(f) => {
                self.tarea = None;
                f(self);
            }
            Err(TryRecvError::Disconnected) => {
                self.tarea = None;
                self.mal("La operación falló por un error interno. No se ha completado.");
            }
            Err(TryRecvError::Empty) => return,
        }
        if self.cerrando && self.tarea.is_none() {
            self.ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn mal(&mut self, t: impl Into<String>) {
        self.nota = Some((true, t.into()));
    }
    fn error(&mut self, que: &str, e: &ErrorOp) {
        if matches!(e, ErrorOp::Cancelado) {
            self.nota = Some((false, "Cancelado. No ha quedado nada a medias.".into()));
        } else {
            self.mal(format!("{que}: {e}."));
        }
    }
    /// Si lo que falta es la contraseña, la pide.
    fn clave_o_error(&mut self, que: &str, e: &ErrorOp, para: ConClave) {
        let mal = match e {
            ErrorOp::NecesitaClave => false,
            ErrorOp::ClaveIncorrecta => true,
            _ => return self.error(que, e),
        };
        self.dialogo = Some(Dialogo::clave(para, mal));
    }

    // ---- Abrir ----

    pub fn abrir_ruta(&mut self, ruta: PathBuf) {
        self.abrir_con(ruta, None);
    }
    pub(crate) fn abrir_con(&mut self, ruta: PathBuf, clave: Option<Secreto>) {
        let nombre = corto(&ruta.file_name().unwrap_or_default().to_string_lossy());
        let orden = self.ajustes.orden;
        self.lanzar(format!("Abriendo {nombre}…"), move |k| {
            let ap = Apertura {
                clave,
                cancelar: Some(&k.parar),
                ..Default::default()
            };
            let r = operaciones::Comprimido::abrir(&ruta, ap).map(|c| {
                // Sin el número de fragmento, si está dividido.
                let n = corto(c.nombre());
                Self::abierto(c, n, false, orden)
            });
            Box::new(move |s| match r {
                Ok(a) => {
                    s.cerrar_visor();
                    s.pila.clear();
                    s.poner_abierto(a);
                }
                Err(e) => {
                    s.clave_o_error(
                        &format!("No se puede abrir {nombre}"),
                        &e,
                        ConClave::Abrir(ruta),
                    );
                }
            })
        });
    }
    fn poner_abierto(&mut self, mut a: crate::Abierto) {
        // Pudo cambiarse mientras se abría.
        if a.arbol.orden != self.ajustes.orden {
            a.arbol.ordenar(self.ajustes.orden);
        }
        for e in &a.c.elementos {
            asegurar_letras(&self.ctx, &e.nombre);
        }
        if a.c.elementos.is_empty() {
            self.nota = Some((false, "El comprimido está vacío.".into()));
        }
        self.pila.push(a);
        self.pestana = Pestana::Comprimido;
        self.enfocar = true;
    }

    pub(crate) fn abrir_anidado(&mut self, id: String, clave: Option<Secreto>) {
        let Ok(b) = self.boveda.clone() else { return };
        let nombre = self
            .guardados
            .iter()
            .find(|g| g.id() == id)
            .and_then(|g| g.partes.last())
            .map_or(String::new(), |n| corto(n));
        let orden = self.ajustes.orden;
        self.lanzar(format!("Abriendo {nombre}…"), move |k| {
            let r = b
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .abrir_comprimido(&id, Limites::default(), clave, Some(&k.parar))
                .map(|c| Self::abierto(c, nombre.clone(), true, orden));
            Box::new(move |s| match r {
                Ok(a) => s.poner_abierto(a),
                Err(e) => {
                    s.clave_o_error(
                        &format!("No se puede abrir {nombre}"),
                        &e,
                        ConClave::Anidado(id),
                    );
                }
            })
        });
    }

    // ---- Carpeta segura ----

    pub(crate) fn abrir_elemento(&mut self, i: usize) {
        let Some(a) = self.pila.last() else { return };
        if a.estados[i].is_err() {
            return;
        }
        match a.guardado.get(&i).cloned() {
            Some(id) => self.ver(&id),
            None => self.guardar(HashSet::from([i]), Some(i)),
        }
    }

    pub(crate) fn guardar_marcados(&mut self) {
        let Some(a) = self.pila.last() else { return };
        let marcados = a.arbol.marcados();
        let todos = marcados.is_empty();
        let v: HashSet<usize> = if todos {
            (0..a.estados.len()).collect()
        } else {
            marcados.into_iter().collect()
        };
        let v: HashSet<usize> = v
            .into_iter()
            .filter(|i| !a.guardado.contains_key(i))
            .collect();
        if v.iter().all(|i| a.estados[*i].is_err()) {
            self.nota = Some((
                false,
                "No hay nada nuevo que guardar: ya estaba o está bloqueado.".into(),
            ));
            return;
        }
        self.guardar(v, None);
    }

    pub(crate) fn guardar(&mut self, v: HashSet<usize>, ver: Option<usize>) {
        let b = match &self.boveda {
            Ok(b) => b.clone(),
            Err(e) => {
                let e = e.clone();
                return self.mal(format!("La carpeta segura no está disponible: {e}."));
            }
        };
        let Some(a) = self.pila.last() else { return };
        let c = a.c.clone();
        self.lanzar("Guardando en la carpeta segura…".into(), move |k| {
            let mut b = b.lock().unwrap_or_else(PoisonError::into_inner);
            let r = c.guardar(
                &mut b,
                Opciones {
                    seleccion: Some(v.clone()),
                    cancelar: Some(&k.parar),
                    progreso: Some(&mut k.apuntar()),
                    ..Default::default()
                },
            );
            let ahora = b.elementos().to_vec();
            drop((b, c));
            Box::new(move |s| match r {
                Ok(i) => {
                    s.poner_guardados(ahora);
                    s.guardado(&i, ver);
                }
                Err(e) => s.clave_o_error("No se ha guardado nada", &e, ConClave::Guardar(v, ver)),
            })
        });
    }

    fn guardado(&mut self, r: &InformeSeguro, ver: Option<usize>) {
        self.enfocar = true;
        let Some(a) = self.pila.last_mut() else {
            return;
        };
        let nuevos: std::collections::HashMap<&[String], &str> = self
            .guardados
            .iter()
            .filter(|g| r.guardados.iter().any(|i| i == g.id()))
            .map(|g| (g.partes.as_slice(), g.id()))
            .collect();
        for (i, e) in a.c.elementos.iter().enumerate() {
            if !e.carpeta
                && let Ok(p) = &e.ruta
                && let Some(id) = nuevos.get(p.as_slice())
            {
                a.guardado.insert(i, (*id).to_owned());
            }
        }
        let mut cambios = 0;
        for (i, b) in &r.bloqueados {
            if a.estados[*i].is_ok() {
                a.estados[*i] = Err(motivo(b));
                cambios += 1;
            }
        }
        a.bloqueados += cambios;
        let ver = ver.and_then(|i| a.guardado.get(&i).cloned());
        let mut t = Vec::new();
        if let Some((i, f)) = r.danados.first() {
            t.push(format!(
                "No se pudo sacar {}; el primero es {}: {}.",
                cuantos(r.danados.len(), "archivo"),
                corto(&a.c.elementos[*i].nombre),
                ErrorOp::Rechazado(*f)
            ));
        }
        if r.sin_marca {
            t.push("Este disco no guarda la marca de «descargado de Internet».".into());
        }
        let mal = !t.is_empty() || r.guardados.is_empty();
        if let Some(id) = ver {
            self.ver(&id);
        } else {
            t.insert(
                0,
                match (r.guardados.len(), r.bloqueados.len()) {
                    (0, _) => {
                        "No se ha guardado nada; el motivo aparece junto a cada archivo.".into()
                    }
                    (n, b) => {
                        let mut t = format!("{} en la carpeta segura.", cuantos(n, "archivo"));
                        if b > 0 {
                            t += &format!(
                                " {}: el motivo aparece al elegirlo.",
                                cuantos(b, "bloqueado")
                            );
                        }
                        t
                    }
                },
            );
        }
        if !t.is_empty() {
            self.nota = Some((mal, t.join(" ")));
        }
    }

    pub(crate) fn ver(&mut self, id: &str) {
        self.ver_con(id, None);
    }
    fn ver_con(&mut self, id: &str, clave: Option<Secreto>) {
        let Some(g) = self.guardados.iter().find(|g| g.id() == id) else {
            return self.mal("Ese archivo ya no está en la carpeta segura.");
        };
        if g.tipo == Tipo::Comprimido {
            return self.abrir_anidado(id.to_owned(), None);
        }
        if self
            .visor
            .as_ref()
            .is_some_and(|v| v.id == id && v.error.is_none())
        {
            return;
        }
        let nombre = g.partes.last().map_or(String::new(), |n| corto(n));
        self.cerrar_visor();
        if let Ok(b) = &self.boveda {
            self.visor = Some(Visor::nuevo(
                &self.ctx,
                b.clone(),
                id.to_owned(),
                nombre,
                self.ajustes.volumen,
                clave,
            ));
        }
    }

    pub(crate) fn vaciar(&mut self) {
        let Ok(b) = self.boveda.clone() else { return };
        self.cerrar_visor();
        let esperar = std::mem::take(&mut self.cerrandose);
        // Los comprimidos abiertos desde la carpeta segura también la mantienen ocupada.
        if let Some(n) = self.pila.iter().position(|a| a.anidado) {
            self.pila.truncate(n);
        }
        for a in &mut self.pila {
            a.guardado.clear();
        }
        self.lanzar("Vaciando la carpeta segura…".into(), move |_| {
            for h in esperar {
                let _ = h.join();
            }
            let mut b = b.lock().unwrap_or_else(PoisonError::into_inner);
            let r = b.vaciar();
            let ahora = b.elementos().to_vec();
            Box::new(move |s| {
                s.poner_guardados(ahora);
                match r {
                    Ok(()) => s.nota = Some((false, "La carpeta segura está vacía.".into())),
                    Err(e) => s.error("No se pudo vaciar del todo", &e),
                }
            })
        });
    }

    pub(crate) fn pedir_exportar(&mut self, v: Option<Vec<usize>>, base: Option<PathBuf>) {
        let mut v = v.unwrap_or_else(|| self.arbol_segura.marcados());
        if v.is_empty() {
            v.extend(self.arbol_segura.actual());
        }
        if v.is_empty() || self.tarea.is_some() {
            return;
        }
        let ids = v
            .into_iter()
            .map(|i| self.guardados[i].id().to_owned())
            .collect();
        self.dialogo = Some(Dialogo::Exportar {
            ids,
            base: base.unwrap_or_else(|| self.carpeta_habitual()),
        });
    }
    pub(crate) fn exportar(&mut self, ids: Vec<String>, base: PathBuf) {
        let Ok(b) = self.boveda.clone() else { return };
        let g: Vec<(String, String)> = self
            .guardados
            .iter()
            .filter(|g| ids.iter().any(|i| i == g.id()))
            .filter_map(|g| Some((g.id().to_owned(), g.partes.last()?.clone())))
            .collect();
        self.lanzar("Exportando…".into(), move |k| {
            let b = b.lock().unwrap_or_else(PoisonError::into_inner);
            let (mut bien, mut mal) = (0, Vec::new());
            for (id, nombre) in g {
                if k.parar.load(Ordering::Relaxed) {
                    mal.push("Cancelado: el resto no se ha exportado".into());
                    break;
                }
                match b.exportar(&id, &base.join(&nombre), true) {
                    Ok(()) => bien += 1,
                    Err(ErrorOp::YaExisten(_)) => mal.push(format!(
                        "{}: ya hay un archivo con ese nombre y no se ha tocado",
                        corto(&nombre)
                    )),
                    Err(e) => mal.push(format!("{}: {e}", corto(&nombre))),
                }
            }
            Box::new(move |s| {
                s.dialogo = Some(Dialogo::Informe {
                    titulo: if mal.is_empty() {
                        "Exportado".into()
                    } else {
                        "Exportado en parte".into()
                    },
                    lineas: vec![format!("{} en {}", cuantos(bien, "archivo"), ruta(&base))],
                    detalles: mal,
                });
            })
        });
    }

    // ---- Extraer a una carpeta normal ----

    fn carpeta_habitual(&self) -> PathBuf {
        self.pila
            .first()
            .and_then(|a| a.c.ruta.parent())
            .map(Path::to_owned)
            .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Downloads")))
            .unwrap_or_default()
    }

    pub(crate) fn pedir_extraer(&mut self, v: Option<Vec<usize>>, base: Option<PathBuf>) {
        let Some(a) = self.pila.last() else { return };
        if self.tarea.is_some() {
            return;
        }
        let soltado = base.is_some();
        let v = v.unwrap_or_else(|| a.arbol.marcados());
        self.dialogo = Some(Dialogo::Extraer {
            cuales: (!v.is_empty()).then(|| v.into_iter().collect()),
            base: base.unwrap_or_else(|| self.carpeta_habitual()),
            nombre: sin_extension(&a.nombre),
            // Al soltarlo en un sitio concreto se espera que caiga justo ahí.
            crear: !soltado,
        });
    }

    pub(crate) fn extraer(&mut self, x: Extraccion) {
        let Some(a) = self.pila.last() else { return };
        let c = a.c.clone();
        self.lanzar("Extrayendo…".into(), move |k| {
            let r = c.extraer(
                &x.destino,
                Opciones {
                    seleccion: x.cuales.clone(),
                    conflicto: x.conflicto,
                    aceptar_avisos: x.aceptar,
                    cancelar: Some(&k.parar),
                    progreso: Some(&mut k.apuntar()),
                },
            );
            drop(c);
            Box::new(move |s| s.extraido(x, r))
        });
    }

    fn extraido(&mut self, x: Extraccion, r: Resultado<Informe>) {
        let Some(a) = self.pila.last() else { return };
        let nombre = |i: usize| corto(&a.c.elementos[i].nombre);
        match r {
            Ok(i) => {
                let mut lineas = vec![format!(
                    "{}, {}, en {:.1} s",
                    cuantos(i.archivos, "archivo"),
                    tamano(i.bytes),
                    i.tiempo.as_secs_f32()
                )];
                lineas.push(format!("Están en {}", ruta(&x.destino)));
                if !i.omitidos.is_empty() {
                    lineas.push(format!("{} ya existían y se han omitido", i.omitidos.len()));
                }
                if i.sin_marca {
                    lineas.push("Este disco no guarda la marca de «descargado de Internet», así que Windows no avisará al abrirlos".into());
                }
                let mut detalles: Vec<String> = i
                    .bloqueados
                    .iter()
                    .map(|(n, m)| format!("Bloqueado: {}, {m}", nombre(*n)))
                    .collect();
                detalles.extend(i.danados.iter().map(|(n, f)| {
                    format!(
                        "No se pudo extraer: {}, {}",
                        nombre(*n),
                        ErrorOp::Rechazado(*f)
                    )
                }));
                detalles.extend(i.renombrados.iter().map(|(n, p)| {
                    format!(
                        "Renombrado: {} es ahora {}",
                        nombre(*n),
                        corto(&p.file_name().unwrap_or_default().to_string_lossy())
                    )
                }));
                self.dialogo = Some(Dialogo::Informe {
                    titulo: if i.danados.is_empty() {
                        "Extraído".into()
                    } else {
                        "Extraído en parte".into()
                    },
                    lineas,
                    detalles,
                });
            }
            Err(ErrorOp::NecesitaConfirmacion(v)) => {
                let detalles = v
                    .iter()
                    .map(|i| {
                        let m: Vec<String> = a.c.elementos[*i]
                            .avisos
                            .iter()
                            .map(ToString::to_string)
                            .collect();
                        format!("{}: {}", nombre(*i), m.join("; "))
                    })
                    .collect();
                self.dialogo = Some(Dialogo::Riesgos { x, v, detalles });
            }
            Err(ErrorOp::YaExisten(v)) => {
                let detalles = v.iter().map(|p| ruta(p)).collect();
                self.dialogo = Some(Dialogo::Existen { x, detalles });
            }
            Err(e) => self.clave_o_error("No se ha extraído nada", &e, ConClave::Extraer(x)),
        }
    }

    /// Repite lo que se quedó esperando la contraseña.
    pub(crate) fn con_clave(&mut self, para: ConClave, clave: Secreto) {
        match para {
            ConClave::Abrir(r) => return self.abrir_con(r, Some(clave)),
            ConClave::Ver(id) => return self.ver_con(&id, Some(clave)),
            ConClave::Anidado(id) => return self.abrir_anidado(id, Some(clave)),
            _ => {}
        }
        // Sin tareas en marcha nadie más usa el comprimido.
        let Some(c) = self.pila.last_mut().and_then(|a| Arc::get_mut(&mut a.c)) else {
            return self.mal("El comprimido está ocupado; inténtalo otra vez.");
        };
        c.poner_clave(clave);
        match para {
            ConClave::Guardar(v, ver) => self.guardar(v, ver),
            ConClave::Extraer(x) => self.extraer(x),
            _ => {}
        }
    }
}

/// Sin el prefijo interno de Windows, y con los caracteres ocultos a la vista.
pub fn ruta(p: &Path) -> String {
    let t = p.to_string_lossy();
    corto(t.strip_prefix(r"\\?\").unwrap_or(&t))
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn nombres_de_carpeta() {
        for (n, e) in [
            ("viaje.zip", "viaje"),
            ("viaje.tar.gz", "viaje"),
            ("v1.2.7z", "v1.2"),
            ("sin", "sin"),
            (".zip", "extraído"),
            ("a. .zip", "a"),
        ] {
            assert_eq!(super::sin_extension(n), e);
        }
    }
}
