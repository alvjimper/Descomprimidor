//! Texto plano partido en renglones, sin repetirlo en memoria.
pub const MAXIMO: usize = 64 << 20;

#[derive(Default)]
pub struct Texto {
    pub todo: String,
    cortes: Vec<(u32, u32)>,
    columnas: usize,
    pub mas: bool,
    pub pedido: bool,
}

fn ancho(c: char) -> usize {
    match c as u32 {
        9 => 4,
        0x1100..=0x11FF | 0x2E80..=0xD7FF | 0xF900..=0xFAFF | 0xFF00..=0xFF60 | 0x1F000.. => 2,
        _ => 1,
    }
}

impl Texto {
    pub fn anadir(&mut self, t: &str, mas: bool) {
        self.todo.push_str(t);
        self.mas = mas;
        self.pedido = false;
        // El último renglón pudo quedar a medias.
        let desde = self.cortes.pop().map_or(0, |c| c.0 as usize);
        self.cortar(desde);
    }
    pub fn lleno(&self) -> bool {
        self.todo.len() >= MAXIMO
    }
    pub fn ajustar(&mut self, columnas: usize) {
        if columnas != self.columnas {
            self.columnas = columnas;
            self.cortes.clear();
            self.cortar(0);
        }
    }
    fn cortar(&mut self, desde: usize) {
        if self.columnas == 0 {
            return;
        }
        let (mut inicio, mut n, mut espacio) = (desde, 0, None);
        for (i, c) in self.todo[desde..].char_indices() {
            let i = desde + i;
            if c == '\n' {
                self.cortes.push((inicio as u32, i as u32));
                (inicio, n, espacio) = (i + 1, 0, None);
                continue;
            }
            n += ancho(c);
            // Un carácter más ancho que el renglón ocupa uno él solo, sin dejar otro vacío.
            if n > self.columnas && i > inicio {
                let corte = espacio.take().unwrap_or(i);
                self.cortes.push((inicio as u32, corte as u32));
                inicio = corte;
                n = self.todo[inicio..i].chars().map(ancho).sum::<usize>() + ancho(c);
            }
            if c == ' ' {
                espacio = Some(i + 1);
            }
        }
        self.cortes.push((inicio as u32, self.todo.len() as u32));
    }
    pub fn renglones(&self) -> usize {
        self.cortes.len()
    }
    pub fn renglon(&self, n: usize) -> &str {
        self.cortes.get(n).map_or("", |c| {
            self.todo[c.0 as usize..c.1 as usize].trim_end_matches('\r')
        })
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn renglones_sin_perder_nada() {
        let texto = "uno dos tres\r\n\npalabralarguísima 中文字 fin\ta";
        for col in [2, 4, 7, 80] {
            // Entregado de una vez o letra a letra da lo mismo.
            let (mut a, mut b) = (Texto::default(), Texto::default());
            a.ajustar(col);
            b.ajustar(col);
            a.anadir(texto, false);
            for c in texto.chars() {
                b.anadir(&c.to_string(), true);
            }
            assert_eq!(a.cortes, b.cortes);
            let junto: String = (0..a.renglones()).map(|n| a.renglon(n)).collect();
            assert_eq!(junto, texto.replace(['\r', '\n'], ""));
        }
        let mut t = Texto::default();
        t.anadir("uno dos tres", false);
        t.ajustar(8);
        assert_eq!((t.renglon(0), t.renglon(1)), ("uno dos ", "tres"));
    }
}
