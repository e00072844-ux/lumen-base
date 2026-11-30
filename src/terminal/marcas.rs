//! Marcas del shell (OSC 133): dónde empieza cada prompt, dónde se escribe la
//! orden, dónde empieza su salida y con qué código termina. Con ellas se
//! sabe qué es cada orden y su salida (la base de los bloques).
//!
//! El hilo de lectura del motor pasa los bytes por `Escaner` antes que por
//! el intérprete; cuando aparece una marca, se apunta la posición del cursor
//! justo en ese momento.
//!
//! Las posiciones son «absolutas»: historial + línea. No cambian cuando el
//! texto sube al historial; al cambiar el tamaño (las líneas largas se
//! reparten distinto) se recolocan por líneas lógicas (`reanclar`).

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode};
use std::time::{Duration, Instant};

/// Lo que dice el shell.
#[derive(Debug, Clone, PartialEq)]
pub enum Marca {
    /// Empieza el prompt.
    Prompt,
    /// Acaba el prompt: empieza lo que escribe la persona.
    Entrada,
    /// Se pulsó Intro: empieza la salida de la orden.
    Salida,
    /// La orden terminó, con su código.
    Fin(Option<i32>),
}

/// Busca secuencias OSC en lo que llega del programa, aunque vengan partidas
/// entre dos lecturas.
#[derive(Default)]
pub struct Escaner {
    estado: u8,
    buf: Vec<u8>,
}

const MAX_OSC: usize = 256;

impl Escaner {
    /// Las marcas de `datos`, con el índice justo detrás de cada una.
    pub fn pasar(&mut self, datos: &[u8]) -> Vec<(usize, Marca)> {
        let mut halladas = Vec::new();
        for (i, &b) in datos.iter().enumerate() {
            match self.estado {
                // Texto normal
                0 => {
                    if b == 0x1b {
                        self.estado = 1;
                    }
                }
                // ESC
                1 => {
                    if b == b']' {
                        self.estado = 2;
                        self.buf.clear();
                    } else if b != 0x1b {
                        self.estado = 0;
                    }
                }
                // Dentro de un OSC
                2 => match b {
                    0x07 => {
                        self.estado = 0;
                        if let Some(m) = interpretar(&self.buf) {
                            halladas.push((i + 1, m));
                        }
                    }
                    0x1b => self.estado = 3,
                    _ if self.buf.len() < MAX_OSC => self.buf.push(b),
                    // Demasiado largo (OSC 52 y compañía): no es de los nuestros.
                    _ => self.estado = 0,
                },
                // ESC dentro de un OSC: «ESC \» lo cierra.
                _ => {
                    if b == b'\\' {
                        self.estado = 0;
                        if let Some(m) = interpretar(&self.buf) {
                            halladas.push((i + 1, m));
                        }
                    } else if b == b']' {
                        self.estado = 2;
                        self.buf.clear();
                    } else {
                        self.estado = if b == 0x1b { 1 } else { 0 };
                    }
                }
            }
        }
        halladas
    }
}

fn interpretar(osc: &[u8]) -> Option<Marca> {
    let resto = osc.strip_prefix(b"133;")?;
    let (letra, args) = match resto.iter().position(|&b| b == b';') {
        Some(p) => (&resto[..p], &resto[p + 1..]),
        None => (resto, &b""[..]),
    };
    match letra {
        b"A" => Some(Marca::Prompt),
        b"B" => Some(Marca::Entrada),
        b"C" => Some(Marca::Salida),
        b"D" => {
            let codigo = std::str::from_utf8(args)
                .ok()
                .and_then(|a| a.split(';').next())
                .and_then(|c| c.trim().parse().ok());
            Some(Marca::Fin(codigo))
        }
        _ => None,
    }
}

/// Un sitio en la rejilla que no se mueve cuando el texto sube.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Punto {
    pub abs: i64,
    pub col: usize,
}

impl Punto {
    pub fn de<T>(t: &Term<T>, p: Point) -> Punto {
        Punto { abs: t.history_size() as i64 + p.line.0 as i64, col: p.column.0 }
    }

    /// La línea de la rejilla (puede caer fuera si ya se perdió del historial).
    pub fn linea<T>(&self, t: &Term<T>) -> i64 {
        self.abs - t.history_size() as i64
    }
}

/// Una orden del shell, con su salida.
#[derive(Debug, Clone)]
pub struct Orden {
    pub prompt: Punto,
    pub entrada: Option<Punto>,
    pub salida: Option<Punto>,
    pub fin: Option<Punto>,
    pub codigo: Option<i32>,
    pub inicio: Option<Instant>,
    pub duracion: Option<Duration>,
    /// Lo que se escribió (sacado de la pantalla entre `entrada` y `salida`).
    pub texto: Option<String>,
    /// La salida está plegada (solo se ve la orden).
    pub plegada: bool,
    /// Carpeta del shell mientras esperaba esta orden (para las rutas relativas).
    /// `None` si no se sabe o si la orden es de otro shell (dentro de ssh).
    pub carpeta: Option<String>,
}

impl Orden {
    pub fn en_marcha(&self) -> bool {
        self.salida.is_some() && self.fin.is_none()
    }

    /// Cada orden se reconoce por la fila de su prompt.
    pub fn id(&self) -> i64 {
        self.prompt.abs
    }

    /// Última fila (absoluta) del bloque: la de antes del siguiente prompt,
    /// o la del cursor si aún corre.
    pub fn ultima_fila(&self, cursor_abs: i64) -> i64 {
        match self.fin {
            Some(f) if f.col == 0 && f.abs > self.prompt.abs => f.abs - 1,
            Some(f) => f.abs,
            None => cursor_abs,
        }
    }

    /// Filas (absolutas) de la salida, si tiene alguna.
    pub fn filas_salida(&self, cursor_abs: i64) -> Option<(i64, i64)> {
        let s = self.salida?;
        let ultima = self.ultima_fila(cursor_abs);
        (ultima >= s.abs).then_some((s.abs, ultima))
    }

    pub fn fallo(&self) -> bool {
        self.fin.is_some() && self.codigo.is_some_and(|c| c != 0)
    }
}

/// Lo que pasó, para la interfaz.
#[derive(Debug, Clone)]
pub enum Evento {
    /// El shell espera una orden (acaba de escribir el prompt).
    Listo,
    Empieza,
    Termina { codigo: Option<i32>, duracion: Duration, texto: Option<String> },
}

const MAX_ORDENES: usize = 5000;

#[derive(Default)]
pub struct Ordenes {
    pub lista: Vec<Orden>,
    /// El shell está integrado (ha mandado alguna marca).
    pub integrado: bool,
}

/// El texto entre dos puntos de la pantalla (lo escrito tras el prompt).
fn texto_entre<T>(t: &Term<T>, desde: Punto, hasta: Point) -> Option<String> {
    let inicio = Point::new(Line(desde.linea(t) as i32), Column(desde.col));
    if inicio.line < t.topmost_line() {
        return None;
    }
    // Hasta la celda anterior a `hasta` (normalmente, el final de la línea de antes).
    let fin = if hasta.column.0 > 0 {
        Point::new(hasta.line, Column(hasta.column.0 - 1))
    } else if hasta.line > inicio.line {
        Point::new(Line(hasta.line.0 - 1), t.last_column())
    } else {
        return None;
    };
    if fin < inicio {
        return None;
    }
    let texto: String = t.bounds_to_string(inicio, fin).lines().map(str::trim_end).collect::<Vec<_>>().join("\n");
    let texto = texto.trim().to_string();
    (!texto.is_empty()).then(|| texto.chars().take(500).collect())
}

impl Ordenes {
    /// Apunta una marca en la posición actual del cursor.
    pub fn registrar<T>(&mut self, t: &Term<T>, m: Marca) -> Option<Evento> {
        // En vim, htop… (pantalla alterna) no hay prompts que marcar.
        if t.mode().contains(TermMode::ALT_SCREEN) {
            return None;
        }
        self.integrado = true;
        let cursor = t.grid().cursor.point;
        let aqui = Punto::de(t, cursor);
        match m {
            Marca::Prompt => {
                // Un prompt que no llegó a ejecutar nada (Intro vacío, Ctrl+C) se sustituye.
                if self.lista.last().is_some_and(|o| o.salida.is_none()) {
                    self.lista.pop();
                }
                // Lo que quedaba en o por debajo de este prompt ya no existe
                // (`clear`, `reset`): la lista sigue ordenada.
                self.lista.retain(|o| o.prompt.abs < aqui.abs);
                // Las que ya se perdieron del historial sobran.
                let tope = t.history_size() as i64 + t.topmost_line().0 as i64;
                self.lista.retain(|o| o.prompt.abs >= tope);
                if self.lista.len() >= MAX_ORDENES {
                    self.lista.drain(..self.lista.len() - MAX_ORDENES + 1);
                }
                self.lista.push(Orden {
                    prompt: aqui,
                    entrada: None,
                    salida: None,
                    fin: None,
                    codigo: None,
                    inicio: None,
                    duracion: None,
                    texto: None,
                    plegada: false,
                    carpeta: None,
                });
                None
            }
            Marca::Entrada => {
                let o = self.lista.last_mut().filter(|o| o.salida.is_none())?;
                o.entrada = Some(aqui);
                Some(Evento::Listo)
            }
            Marca::Salida => {
                let o = self.lista.last_mut().filter(|o| o.salida.is_none())?;
                o.salida = Some(aqui);
                o.inicio = Some(Instant::now());
                o.texto = texto_entre(t, o.entrada.unwrap_or(o.prompt), cursor);
                Some(Evento::Empieza)
            }
            Marca::Fin(codigo) => {
                let o = self.lista.last_mut().filter(|o| o.en_marcha())?;
                o.fin = Some(aqui);
                o.codigo = codigo;
                let duracion = o.inicio.map(|i| i.elapsed()).unwrap_or_default();
                o.duracion = Some(duracion);
                Some(Evento::Termina { codigo, duracion, texto: o.texto.clone() })
            }
        }
    }

    /// Apunta la carpeta de la orden cuyo prompt espera (ver `Orden::carpeta`).
    pub fn apuntar_carpeta(&mut self, carpeta: Option<String>) {
        if let Some(o) = self.lista.last_mut().filter(|o| o.salida.is_none()) {
            o.carpeta = carpeta;
        }
    }

    pub fn buscar(&self, id: i64) -> Option<&Orden> {
        let i = self.lista.partition_point(|o| o.id() < id);
        self.lista.get(i).filter(|o| o.id() == id)
    }

    pub fn buscar_mut(&mut self, id: i64) -> Option<&mut Orden> {
        let i = self.lista.partition_point(|o| o.id() < id);
        self.lista.get_mut(i).filter(|o| o.id() == id)
    }

    /// La orden (con salida empezada) a la que pertenece una fila absoluta.
    pub fn de_fila(&self, abs: i64, cursor_abs: i64) -> Option<&Orden> {
        let i = self.lista.partition_point(|o| o.prompt.abs <= abs);
        let o = self.lista.get(i.checked_sub(1)?)?;
        (o.salida.is_some() && abs <= o.ultima_fila(cursor_abs)).then_some(o)
    }

    pub fn ultima_terminada(&self) -> Option<&Orden> {
        self.lista.iter().rev().find(|o| o.fin.is_some())
    }

    /// El shell escribió el prompt y espera una orden.
    pub fn esperando(&self) -> bool {
        self.integrado && self.lista.last().is_some_and(|o| o.entrada.is_some() && o.salida.is_none())
    }

    pub fn en_marcha(&self) -> Option<&Orden> {
        self.lista.last().filter(|o| o.en_marcha())
    }

    /// Antes de cambiar de tamaño: cada punto como (línea lógica contando
    /// hacia arriba desde la del cursor, letra dentro de ella).
    pub fn anclar<T>(&self, t: &Term<T>) -> Option<Anclas> {
        if t.mode().contains(TermMode::ALT_SCREEN) || self.lista.is_empty() {
            return None;
        }
        let logicas = Logicas::de(t);
        let mut anclas = Vec::with_capacity(self.lista.len() * 4);
        for o in &self.lista {
            for p in [Some(o.prompt), o.entrada, o.salida, o.fin] {
                anclas.push(p.and_then(|p| logicas.ancla(t, p)));
            }
        }
        Some(Anclas(anclas))
    }

    /// Después de cambiar de tamaño: vuelve a poner cada punto en su sitio.
    pub fn reanclar<T>(&mut self, t: &Term<T>, anclas: Anclas) {
        let logicas = Logicas::de(t);
        let mut it = anclas.0.into_iter();
        let mut perdidas = Vec::new();
        for (i, o) in self.lista.iter_mut().enumerate() {
            let sitio = |p: &mut Option<Punto>, a: Option<(usize, usize)>| {
                if let (Some(p), Some(a)) = (p.as_mut(), a)
                    && let Some(nuevo) = logicas.punto(t, a)
                {
                    *p = nuevo;
                }
            };
            let a_prompt = it.next().flatten();
            let mut prompt = Some(o.prompt);
            sitio(&mut prompt, a_prompt);
            if a_prompt.is_none() {
                perdidas.push(i);
            }
            o.prompt = prompt.unwrap_or(o.prompt);
            sitio(&mut o.entrada, it.next().flatten());
            sitio(&mut o.salida, it.next().flatten());
            sitio(&mut o.fin, it.next().flatten());
        }
        // Las que no se pudieron recolocar ya no están en la pantalla ni el historial.
        for i in perdidas.into_iter().rev() {
            self.lista.remove(i);
        }
    }
}

pub struct Anclas(Vec<Option<(usize, usize)>>);

/// Dónde empieza cada línea lógica, de la del cursor hacia arriba.
struct Logicas {
    /// `inicios[n]` = primera fila de la línea lógica `n` (0 = la del cursor).
    inicios: Vec<i32>,
    arriba: i32,
    columnas: usize,
}

impl Logicas {
    fn de<T>(t: &Term<T>) -> Logicas {
        let columnas = t.columns();
        let ultima = Column(columnas - 1);
        let arriba = t.topmost_line().0;
        let partida = |l: i32| t.grid()[Line(l)][ultima].flags.contains(Flags::WRAPLINE);
        let mut inicios = Vec::new();
        let mut l = t.grid().cursor.point.line.0;
        loop {
            // Subir hasta el principio de esta línea lógica.
            while l > arriba && partida(l - 1) {
                l -= 1;
            }
            inicios.push(l);
            if l <= arriba {
                break;
            }
            l -= 1;
        }
        Logicas { inicios, arriba, columnas }
    }

    /// (línea lógica, letra dentro) de un punto que está en o sobre el cursor.
    fn ancla<T>(&self, t: &Term<T>, p: Punto) -> Option<(usize, usize)> {
        let linea = p.linea(t);
        if linea < self.arriba as i64 {
            return None;
        }
        let linea = linea as i32;
        // La línea lógica es la primera (desde el cursor) que empieza en o antes que `linea`.
        let n = self.inicios.iter().position(|&ini| ini <= linea)?;
        let ini = self.inicios[n];
        Some((n, (linea - ini) as usize * self.columnas + p.col))
    }

    fn punto<T>(&self, t: &Term<T>, (n, letra): (usize, usize)) -> Option<Punto> {
        let ini = *self.inicios.get(n)?;
        let linea = ini as i64 + (letra / self.columnas) as i64;
        Some(Punto { abs: linea + t.history_size() as i64, col: (letra % self.columnas).min(self.columnas - 1) })
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    #[test]
    fn encuentra_las_marcas_aunque_lleguen_partidas() {
        let mut e = Escaner::default();
        let a = e.pasar(b"hola\x1b]133;A\x07$ \x1b]13");
        assert_eq!(a, vec![(12, Marca::Prompt)]);
        let b = e.pasar(b"3;B\x1b\\ls\r\n\x1b]133;C\x07");
        assert_eq!(b, vec![(5, Marca::Entrada), (17, Marca::Salida)]);
        let c = e.pasar(b"\x1b]133;D;127\x07\x1b]133;D\x07\x1b]0;titulo\x07");
        assert_eq!(c, vec![(12, Marca::Fin(Some(127))), (20, Marca::Fin(None))]);
    }

    /// Simula un shell en una terminal de `cols` columnas.
    fn sesion(cols: usize, pasos: &[&[u8]]) -> (Term<VoidListener>, Ordenes) {
        let mut t = Term::new(Config::default(), &TermSize::new(cols, 10), VoidListener);
        let mut p: Processor = Processor::new();
        let mut esc = Escaner::default();
        let mut o = Ordenes::default();
        for datos in pasos {
            let mut ini = 0;
            for (fin, m) in esc.pasar(datos) {
                p.advance(&mut t, &datos[ini..fin]);
                ini = fin;
                o.registrar(&t, m);
            }
            p.advance(&mut t, &datos[ini..]);
        }
        (t, o)
    }

    const ORDEN: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x07echo hola\r\n\x1b]133;C\x07hola\r\n\x1b]133;D;0\x07";
    const FALLA: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x07false\r\n\x1b]133;C\x07\x1b]133;D;1\x07";
    const PROMPT: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x07";

    #[test]
    fn ordenes_con_su_texto_y_su_codigo() {
        let (_, o) = sesion(40, &[ORDEN, FALLA, PROMPT]);
        assert!(o.integrado);
        assert_eq!(o.lista.len(), 3);
        assert_eq!(o.lista[0].texto.as_deref(), Some("echo hola"));
        assert_eq!(o.lista[0].codigo, Some(0));
        assert_eq!(o.lista[0].prompt, Punto { abs: 0, col: 0 });
        assert_eq!(o.lista[0].salida, Some(Punto { abs: 1, col: 0 }));
        assert_eq!(o.lista[0].fin, Some(Punto { abs: 2, col: 0 }));
        assert_eq!(o.lista[1].texto.as_deref(), Some("false"));
        assert_eq!(o.lista[1].codigo, Some(1));
        assert!(o.lista[2].salida.is_none());
        assert_eq!(o.ultima_terminada().unwrap().codigo, Some(1));
    }

    #[test]
    fn clear_borra_las_marcas_viejas() {
        let clear: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x07clear\r\n\x1b]133;C\x07\x1b[H\x1b[2J\x1b[3J\x1b]133;D;0\x07";
        let (_, o) = sesion(40, &[ORDEN, FALLA, clear, ORDEN, PROMPT]);
        let ids: Vec<i64> = o.lista.iter().map(|x| x.id()).collect();
        let mut ordenados = ids.clone();
        ordenados.sort();
        assert_eq!(ids, ordenados);
        assert_eq!(o.lista[0].texto.as_deref(), Some("echo hola"));
        assert_eq!(o.lista[0].prompt.abs, 0);
        assert_eq!(o.lista.len(), 2);
    }

    #[test]
    fn un_intro_vacio_no_deja_orden() {
        let (_, o) = sesion(40, &[PROMPT, b"\r\n", PROMPT, b"\r\n", PROMPT]);
        assert_eq!(o.lista.len(), 1);
    }

    #[test]
    fn las_marcas_siguen_al_texto_al_subir_al_historial() {
        let mut pasos: Vec<&[u8]> = vec![ORDEN];
        // 30 líneas más en una pantalla de 10: la primera orden sube al historial.
        let relleno = b"\x1b]133;A\x07$ \x1b]133;B\x07seq\r\n\x1b]133;C\x071\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\n\x1b]133;D;0\x07";
        pasos.extend([&relleno[..], &relleno[..], &relleno[..], PROMPT]);
        let (t, o) = sesion(40, &pasos);
        let p = o.lista[0].prompt;
        let fila = &t.grid()[Line(p.linea(&t) as i32)];
        let texto: String = (0..9).map(|c| fila[Column(c)].c).collect();
        assert_eq!(texto, "$ echo ho");
    }

    #[test]
    fn al_cambiar_de_tamano_se_recolocan() {
        // Una salida larga que, al estrechar, ocupa más filas.
        let larga = b"\x1b]133;A\x07$ \x1b]133;B\x07x\r\n\x1b]133;C\x07abcdefghijklmnopqrstuvwxyz0123456789\r\n\x1b]133;D;0\x07";
        let (mut t, mut o) = sesion(40, &[larga, ORDEN, PROMPT]);
        let anclas = o.anclar(&t).unwrap();
        t.resize(TermSize::new(10, 10));
        o.reanclar(&t, anclas);
        // La segunda orden («echo hola») debe seguir en la fila de su prompt.
        let p = o.lista[1].prompt;
        let fila = &t.grid()[Line(p.linea(&t) as i32)];
        let texto: String = (0..6).map(|c| fila[Column(c)].c).collect();
        assert_eq!(texto, "$ echo");
        let s = o.lista[1].salida.unwrap();
        let fila = &t.grid()[Line(s.linea(&t) as i32)];
        assert_eq!(fila[Column(0)].c, 'h');
    }
}
