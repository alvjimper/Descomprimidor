//! Árbol de archivos con casillas, manejable entero con el teclado.
use crate::estilo::{Estado, paleta, tamano};
use eframe::egui::*;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Orden {
    #[default]
    Nombre,
    NombreAlReves,
    Mayor,
    Menor,
}

struct Nodo {
    nombre: String,
    nivel: usize,
    padre: Option<usize>,
    /// Posición en la lista original. `None` en carpetas que solo aparecen en rutas.
    dato: Option<usize>,
    hijos: Vec<usize>,
    carpeta: bool,
    abierto: bool,
    marcado: bool,
    /// Archivos que cuelgan de aquí, y cuántos están marcados.
    hojas: usize,
    marcadas: usize,
    /// Lo que ocupa, con todo su contenido. `None` si el comprimido no lo dice.
    bytes: Option<u64>,
}

#[derive(Default)]
pub struct Arbol {
    nodos: Vec<Nodo>,
    raices: Vec<usize>,
    visibles: Vec<usize>,
    /// Fila con el cursor, como posición en `visibles`.
    pub cursor: usize,
    seguir: bool,
    offset: f32,
    pub orden: Orden,
}

pub struct Entrada {
    pub partes: Vec<String>,
    pub carpeta: bool,
    pub bytes: Option<u64>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Accion {
    /// El cursor está en otra fila.
    Mirar,
    Abrir(usize),
    /// Se ha soltado fuera de la ventana.
    Fuera(Vec<usize>),
    Ordenar(Orden),
}

const ALTO: f32 = 27.0;
const CABECERA: f32 = 26.0;

impl Arbol {
    /// La posición de cada entrada es su «dato».
    pub fn nuevo(entradas: Vec<Entrada>, orden: Orden) -> Self {
        let mut a = Self::default();
        let mut carpetas: HashMap<(Option<usize>, String), usize> = HashMap::new();
        let pocos = entradas.len() <= 300;
        for (dato, e) in entradas.into_iter().enumerate() {
            let (mut padre, ultima) = (None, e.partes.len().saturating_sub(1));
            for (nivel, parte) in e.partes.into_iter().enumerate() {
                let carpeta = nivel < ultima || e.carpeta;
                let dato = (nivel == ultima).then_some(dato);
                let clave = (padre, parte.to_lowercase());
                if carpeta && let Some(&n) = carpetas.get(&clave) {
                    if dato.is_some() {
                        a.nodos[n].dato = dato;
                    }
                    padre = Some(n);
                    continue;
                }
                let n = a.nodos.len();
                a.nodos.push(Nodo {
                    nombre: politica::visible(&parte),
                    nivel,
                    padre,
                    dato,
                    hijos: Vec::new(),
                    carpeta,
                    abierto: pocos,
                    marcado: false,
                    hojas: usize::from(!carpeta),
                    marcadas: 0,
                    bytes: if carpeta { Some(0) } else { e.bytes },
                });
                match padre {
                    Some(p) => a.nodos[p].hijos.push(n),
                    None => a.raices.push(n),
                }
                if carpeta {
                    carpetas.insert(clave, n);
                }
                padre = Some(n);
            }
        }
        // Un padre siempre se crea antes que sus hijos.
        for n in (0..a.nodos.len()).rev() {
            if let Some(p) = a.nodos[n].padre {
                a.nodos[p].hojas += a.nodos[n].hojas;
                // Los tamaños los dice el comprimido: pueden ser disparatados.
                a.nodos[p].bytes = a.nodos[p]
                    .bytes
                    .zip(a.nodos[n].bytes)
                    .map(|(x, y)| x.saturating_add(y));
            }
        }
        if let [unica] = a.raices[..] {
            a.nodos[unica].abierto = true;
        }
        a.ordenar(orden);
        a
    }

    /// Por nombre, las carpetas van delante. Por tamaño se mezclan, para que lo que más ocupa
    /// quede de verdad arriba; lo que no se sabe cuánto ocupa va al final.
    pub fn ordenar(&mut self, orden: Orden) {
        self.orden = orden;
        let actual = self.visibles.get(self.cursor).copied();
        let nombres: Vec<String> = self.nodos.iter().map(|n| n.nombre.to_lowercase()).collect();
        let datos: Vec<(bool, Option<u64>)> =
            self.nodos.iter().map(|n| (!n.carpeta, n.bytes)).collect();
        let compara = |x: &usize, y: &usize| {
            let (x, y) = (*x, *y);
            let nombre = nombres[x].cmp(&nombres[y]);
            let tamano = |i: usize| (datos[i].1.is_none(), datos[i].1);
            match orden {
                Orden::Nombre => datos[x].0.cmp(&datos[y].0).then(nombre),
                Orden::NombreAlReves => datos[x].0.cmp(&datos[y].0).then(nombre.reverse()),
                Orden::Menor => tamano(x).cmp(&tamano(y)).then(nombre),
                Orden::Mayor => {
                    let k = |i| (tamano(i).0, Reverse(tamano(i).1));
                    k(x).cmp(&k(y)).then(nombre)
                }
            }
        };
        for n in &mut self.nodos {
            n.hijos.sort_by(compara);
        }
        self.raices.sort_by(compara);
        self.colocar();
        // El cursor sigue en el mismo archivo aunque cambie de sitio.
        if let Some(f) = actual.and_then(|n| self.visibles.iter().position(|v| *v == n)) {
            self.cursor = f;
            self.seguir = true;
        }
    }

    fn colocar(&mut self) {
        self.visibles.clear();
        let mut pila: Vec<usize> = self.raices.iter().rev().copied().collect();
        while let Some(n) = pila.pop() {
            self.visibles.push(n);
            if self.nodos[n].abierto {
                pila.extend(self.nodos[n].hijos.iter().rev());
            }
        }
        self.cursor = self.cursor.min(self.visibles.len().saturating_sub(1));
    }

    fn plegar(&mut self, n: usize, abierto: bool) {
        if self.nodos[n].carpeta && self.nodos[n].abierto != abierto {
            self.nodos[n].abierto = abierto;
            self.colocar();
        }
    }

    fn marcar(&mut self, n: usize, si: bool) {
        let mut pila = vec![n];
        while let Some(n) = pila.pop() {
            self.nodos[n].marcado = si;
            pila.extend(&self.nodos[n].hijos);
        }
        self.contar();
    }
    pub fn marcar_todo(&mut self, si: bool) {
        for n in &mut self.nodos {
            n.marcado = si;
        }
        self.contar();
    }
    fn contar(&mut self) {
        for n in &mut self.nodos {
            n.marcadas = usize::from(!n.carpeta && n.marcado);
        }
        for n in (0..self.nodos.len()).rev() {
            if let Some(p) = self.nodos[n].padre {
                self.nodos[p].marcadas += self.nodos[n].marcadas;
            }
        }
    }

    /// Archivos marcados.
    pub fn marcados(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self
            .nodos
            .iter()
            .filter(|n| n.marcado && !n.carpeta)
            .filter_map(|n| n.dato)
            .collect();
        v.sort_unstable();
        v
    }
    pub fn cuantos_marcados(&self) -> usize {
        self.raices.iter().map(|r| self.nodos[*r].marcadas).sum()
    }
    /// Archivo bajo el cursor.
    pub fn actual(&self) -> Option<usize> {
        let n = &self.nodos[*self.visibles.get(self.cursor)?];
        if n.carpeta { None } else { n.dato }
    }
    pub fn vacio(&self) -> bool {
        self.nodos.is_empty()
    }

    /// Archivos de una fila, incluidos los de su carpeta.
    fn hojas(&self, n: usize) -> Vec<usize> {
        let (mut pila, mut v) = (vec![n], Vec::new());
        while let Some(n) = pila.pop() {
            let nodo = &self.nodos[n];
            if !nodo.carpeta {
                v.extend(nodo.dato);
            }
            pila.extend(&nodo.hijos);
        }
        v
    }

    fn mover(&mut self, a: usize) -> Option<Accion> {
        self.cursor = a.min(self.visibles.len().saturating_sub(1));
        self.seguir = true;
        Some(Accion::Mirar)
    }

    fn teclas(&mut self, ui: &Ui, pagina: usize) -> Option<Accion> {
        let n = *self.visibles.get(self.cursor)?;
        let tecla = |k| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if tecla(Key::ArrowDown) {
            return self.mover(self.cursor + 1);
        }
        if tecla(Key::ArrowUp) {
            return self.mover(self.cursor.saturating_sub(1));
        }
        if tecla(Key::PageDown) {
            return self.mover(self.cursor + pagina);
        }
        if tecla(Key::PageUp) {
            return self.mover(self.cursor.saturating_sub(pagina));
        }
        if tecla(Key::Home) {
            return self.mover(0);
        }
        if tecla(Key::End) {
            return self.mover(usize::MAX);
        }
        if tecla(Key::ArrowRight) {
            self.plegar(n, true);
        }
        if tecla(Key::ArrowLeft) {
            if self.nodos[n].abierto && self.nodos[n].carpeta {
                self.plegar(n, false);
            } else if let Some(p) = self.nodos[n].padre {
                let fila = self.visibles.iter().position(|v| *v == p)?;
                return self.mover(fila);
            }
        }
        if tecla(Key::Space) {
            let todo = self.nodos[n].marcadas == self.nodos[n].hojas && self.nodos[n].hojas > 0;
            self.marcar(n, !todo);
        }
        if tecla(Key::Enter) {
            return self.activar(n);
        }
        None
    }

    fn activar(&mut self, n: usize) -> Option<Accion> {
        if self.nodos[n].carpeta {
            self.plegar(n, !self.nodos[n].abierto);
            return Some(Accion::Mirar);
        }
        self.nodos[n].dato.map(Accion::Abrir)
    }

    fn cabecera(&self, ui: &mut Ui) -> Option<Accion> {
        let p = paleta(ui);
        let (_, r) = ui.allocate_space(vec2(ui.available_width(), CABECERA));
        ui.painter().rect_filled(r, 0.0, p.panel);
        let mut accion = None;
        let (nombre, tamano) = r.split_left_right_at_x(r.right() - 110.0);
        for (zona, titulo, por, primero, segundo, derecha) in [
            (
                nombre,
                "Nombre",
                "nombre",
                (Orden::Nombre, "de la A a la Z"),
                (Orden::NombreAlReves, "de la Z a la A"),
                false,
            ),
            (
                tamano,
                "Tamaño",
                "tamaño",
                (Orden::Mayor, "de mayor a menor"),
                (Orden::Menor, "de menor a mayor"),
                true,
            ),
        ] {
            let ahora = [primero, segundo].into_iter().find(|o| o.0 == self.orden);
            let siguiente = if self.orden == primero.0 {
                segundo
            } else {
                primero
            };
            let resp = ui.interact(zona, ui.scope_id().with(titulo), Sense::click());
            resp.widget_info(|| {
                let t = match ahora {
                    Some(a) => format!("Ordenar por {por}, ahora {}", a.1),
                    None => format!("Ordenar por {por}"),
                };
                WidgetInfo::labeled(Role::Button, true, t)
            });
            let color = if ahora.is_some() || resp.hovered() {
                p.tinta
            } else {
                p.tenue
            };
            let g = ui.painter().layout_no_wrap(
                titulo.to_owned(),
                TextStyle::Small.resolve(ui.style()),
                color,
            );
            let ancho = g.size().x;
            let x = if derecha {
                zona.right() - 14.0 - ancho
            } else {
                zona.left() + 40.0
            };
            let y = zona.center().y;
            ui.painter().galley(pos2(x, y - g.size().y / 2.0), g, color);
            if ahora.is_some() {
                // Hacia abajo, de más a menos, como en el Explorador.
                let s = if matches!(self.orden, Orden::Mayor | Orden::NombreAlReves) {
                    1.0
                } else {
                    -1.0
                };
                let c = pos2(if derecha { x - 11.0 } else { x + ancho + 11.0 }, y);
                let mut puntas = [vec2(-4.0, -2.0), vec2(4.0, -2.0), vec2(0.0, 3.0)]
                    .map(|v| c + vec2(v.x, v.y * s));
                if s < 0.0 {
                    puntas.swap(0, 1);
                }
                ui.painter().add(Shape::convex_polygon(
                    puntas.to_vec(),
                    p.acento,
                    Stroke::NONE,
                ));
            }
            if resp.has_focus() {
                ui.painter().rect_stroke(
                    zona.shrink(1.0),
                    0.0,
                    Stroke::new(2.0, p.acento),
                    StrokeKind::Inside,
                );
            }
            let resp = resp.on_hover_text(format!("Ordenar por {por}, {}", siguiente.1));
            if resp.clicked() {
                accion = Some(Accion::Ordenar(siguiente.0));
            }
        }
        accion
    }

    pub fn mostrar(
        &mut self,
        ui: &mut Ui,
        nombre: &str,
        estado: impl Fn(usize) -> Estado,
    ) -> Option<Accion> {
        let p = paleta(ui);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut accion = self.cabecera(ui);
        let zona = ui.available_rect_before_wrap();
        let foco = ui.interact(zona, Id::unique(nombre), Sense::focusable_noninteractive());
        foco.widget_info(|| WidgetInfo::labeled(Role::List, true, nombre));
        if foco.has_focus() {
            // Las flechas mueven la lista en vez de saltar a otro control.
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    foco.id,
                    EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        ..Default::default()
                    },
                );
            });
            // Recién llegado el foco, el bloqueo de arriba aún no actúa y la primera flecha
            // también saltaría a otro control.
            if ui.input(|i| {
                [
                    Key::ArrowUp,
                    Key::ArrowDown,
                    Key::ArrowLeft,
                    Key::ArrowRight,
                ]
                .iter()
                .any(|k| i.key_pressed(*k))
            }) {
                ui.memory_mut(|m| m.move_focus(FocusDirection::None));
            }
            accion = accion.or(self.teclas(ui, (zona.height() / ALTO) as usize));
        }
        ui.painter().rect_filled(zona, 0.0, p.panel);
        let mut area = ScrollArea::vertical().auto_shrink(false).id_salt(nombre);
        if std::mem::take(&mut self.seguir) {
            let y = self.cursor as f32 * ALTO;
            area = area
                .vertical_scroll_offset(self.offset.clamp(y + ALTO - zona.height().max(ALTO), y));
        }
        let salida = area.show_rows(ui, ALTO, self.visibles.len(), |ui, filas| {
            for f in filas {
                let Some(&n) = self.visibles.get(f) else {
                    break;
                };
                if let Some(a) = self.una(ui, f, n, foco.has_focus(), &estado) {
                    foco.request_focus();
                    accion = Some(a);
                }
            }
        });
        self.offset = salida.state.clamped_offset().y;
        if foco.has_focus() {
            ui.painter()
                .rect_stroke(zona, 0.0, Stroke::new(2.0, p.acento), StrokeKind::Inside);
        }
        accion
    }

    fn una(
        &mut self,
        ui: &mut Ui,
        f: usize,
        n: usize,
        foco: bool,
        estado: &impl Fn(usize) -> Estado,
    ) -> Option<Accion> {
        let p = paleta(ui);
        let (_, r) = ui.allocate_space(vec2(ui.available_width(), ALTO));
        let nodo = &self.nodos[n];
        let estado = match nodo.dato {
            Some(d) if !nodo.carpeta => Some(estado(d)),
            _ => None,
        };
        let ocupa = nodo.bytes.filter(|_| nodo.hojas > 0).map(tamano);
        let id = ui.scope_id().with(("fila", n));
        // Sin parada de tabulador en cada fila: se recorre con las flechas.
        let resp = ui.interact(r, id, Sense::CLICK | Sense::DRAG);
        let casilla =
            Rect::from_center_size(pos2(r.left() + 17.0, r.center().y), Vec2::splat(16.0));
        let marca = ui.interact(casilla.expand(5.0), id.with("marca"), Sense::CLICK);
        let todo = nodo.marcadas == nodo.hojas && nodo.hojas > 0;
        let mut leido = format!(
            "{}, {}",
            nodo.nombre,
            estado.map_or("carpeta", Estado::nombre)
        );
        if let Some(t) = &ocupa {
            leido += &format!(", {t}");
        }
        resp.widget_info(|| {
            WidgetInfo::selected(Role::ListItem, true, f == self.cursor, leido.as_str())
        });
        marca.widget_info(|| {
            WidgetInfo::selected(
                Role::CheckBox,
                true,
                todo,
                format!("Marcar {}", nodo.nombre),
            )
        });

        let d = ui.painter();
        if f == self.cursor {
            d.rect_filled(
                r,
                0.0,
                p.acento.gamma_multiply(if foco { 0.26 } else { 0.14 }),
            );
        } else if resp.hovered() {
            d.rect_filled(r, 0.0, p.acento.gamma_multiply(0.07));
        }
        let borde = if marca.hovered() { p.acento } else { p.tenue };
        if todo {
            d.rect_filled(casilla, 3.0, p.acento);
            let (c, s) = (casilla.center(), Stroke::new(2.0, p.sobre_acento));
            d.line_segment([c + vec2(-4.0, 0.0), c + vec2(-1.0, 3.5)], s);
            d.line_segment([c + vec2(-1.0, 3.5), c + vec2(4.5, -3.5)], s);
        } else {
            d.rect_stroke(casilla, 3.0, Stroke::new(1.2, borde), StrokeKind::Inside);
            if nodo.marcadas > 0 {
                d.rect_filled(casilla.shrink(4.0), 1.0, p.acento);
            }
        }
        let x = r.left() + 40.0 + nodo.nivel.min(12) as f32 * 16.0;
        let centro = pos2(x, r.center().y);
        if nodo.carpeta {
            let q = if nodo.abierto {
                [vec2(-4.5, -2.5), vec2(4.5, -2.5), vec2(0.0, 3.5)]
            } else {
                [vec2(-2.5, -4.5), vec2(3.5, 0.0), vec2(-2.5, 4.5)]
            };
            d.add(Shape::convex_polygon(
                q.map(|v| centro + v).to_vec(),
                p.tenue,
                Stroke::NONE,
            ));
        }
        if let Some(e) = estado {
            e.dibujar(ui, centro);
        }
        let g = ui.painter().layout_no_wrap(
            ocupa.unwrap_or_default(),
            TextStyle::Small.resolve(ui.style()),
            p.tenue,
        );
        let fin = r.right() - 14.0 - g.size().x;
        ui.painter()
            .galley(pos2(fin, r.center().y - g.size().y / 2.0), g, p.tenue);
        let color = if estado == Some(Estado::Bloqueado) {
            p.tenue
        } else {
            p.tinta
        };
        let mut t = text::LayoutJob::simple_singleline(
            nodo.nombre.clone(),
            TextStyle::Body.resolve(ui.style()),
            color,
        );
        t.wrap = text::TextWrapping::truncate_at_width((fin - x - 24.0).max(20.0));
        let g = ui.painter().layout_job(t);
        ui.painter()
            .galley(pos2(x + 13.0, r.center().y - g.size().y / 2.0), g, color);

        let arrastre = resp.drag_stopped();
        if resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        let es_carpeta = nodo.carpeta;
        let en_marcados = nodo.marcadas > 0;
        let nombre = nodo.nombre.clone();
        let resp = resp.on_hover_text_at_pointer(nombre);
        if marca.clicked() {
            self.marcar(n, !todo);
            self.cursor = f;
            return Some(Accion::Mirar);
        }
        if arrastre {
            let dentro = ui
                .input(|i| i.pointer.latest_pos())
                .is_none_or(|q| ui.ctx().content_rect().contains(q));
            if dentro {
                return None;
            }
            return Some(Accion::Fuera(if en_marcados {
                self.marcados()
            } else {
                self.hojas(n)
            }));
        }
        if resp.double_clicked() && !es_carpeta {
            return self.activar(n);
        }
        if resp.clicked() {
            self.cursor = f;
            if es_carpeta {
                return self.activar(n);
            }
            return Some(Accion::Mirar);
        }
        None
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn arbol(v: &[&str]) -> Arbol {
        Arbol::nuevo(
            v.iter()
                .map(|r| Entrada {
                    partes: r.trim_end_matches('/').split('/').map(Into::into).collect(),
                    carpeta: r.ends_with('/'),
                    bytes: Some(1),
                })
                .collect(),
            Orden::Nombre,
        )
    }

    #[test]
    fn carpetas_y_casillas() {
        let mut a = arbol(&[
            "b.txt",
            "x/dos.txt",
            "x/",
            "X/uno.txt",
            "x/y/tres.txt",
            "vacia/",
        ]);
        let ver = |a: &Arbol| {
            a.visibles
                .iter()
                .map(|n| a.nodos[*n].nombre.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ver(&a),
            ["vacia", "x", "y", "tres.txt", "dos.txt", "uno.txt", "b.txt"]
        );
        let x = a.visibles[1];
        a.marcar(x, true);
        assert_eq!(a.marcados(), [1, 3, 4]);
        assert_eq!(a.cuantos_marcados(), 3);
        a.marcar(a.visibles[3], false);
        assert_eq!((a.nodos[x].marcadas, a.nodos[x].hojas), (2, 3));
        a.plegar(x, false);
        assert_eq!(ver(&a), ["vacia", "x", "b.txt"]);
        assert_eq!(a.marcados(), [1, 3]);
    }

    #[test]
    fn por_tamano() {
        let e = [
            ("b.txt", Some(50)),
            ("x/poco.txt", Some(1)),
            ("x/mucho.txt", Some(60)),
            ("enorme.txt", Some(u64::MAX)),
            ("nose.gz", None),
            ("y/nose.gz", None),
            ("y/z.txt", Some(u64::MAX)),
            ("a.txt", Some(50)),
        ];
        let e = e.map(|(r, bytes)| Entrada {
            partes: r.split('/').map(Into::into).collect(),
            carpeta: false,
            bytes,
        });
        let mut a = Arbol::nuevo(e.into(), Orden::Mayor);
        let ver = |a: &Arbol| -> Vec<String> {
            a.visibles
                .iter()
                .map(|n| a.nodos[*n].nombre.clone())
                .collect()
        };
        let mayor = [
            "enorme.txt",
            "x",
            "mucho.txt",
            "poco.txt",
            "a.txt",
            "b.txt",
            "nose.gz",
            "y",
            "z.txt",
            "nose.gz",
        ];
        assert_eq!(ver(&a), mayor);
        assert_eq!(a.nodos[a.visibles[1]].bytes, Some(61));
        // El cursor y las marcas siguen en su archivo.
        a.cursor = 2;
        a.marcar(a.visibles[2], true);
        a.ordenar(Orden::Menor);
        let menor = [
            "a.txt",
            "b.txt",
            "x",
            "poco.txt",
            "mucho.txt",
            "enorme.txt",
            "nose.gz",
            "y",
            "z.txt",
            "nose.gz",
        ];
        assert_eq!(ver(&a), menor);
        assert_eq!((a.actual(), a.marcados()), (Some(2), vec![2]));
        a.ordenar(Orden::NombreAlReves);
        assert_eq!(ver(&a)[..4], ["y", "z.txt", "nose.gz", "x"]);
        a.ordenar(Orden::Nombre);
        assert_eq!(ver(&a)[..3], ["x", "mucho.txt", "poco.txt"]);
    }
}
