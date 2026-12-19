//! Input reactivo + menú "/" + vistas modales (/context, /model, /effort).
//!
//!   ────────────────────────────
//!   > /co
//!   ────────────────────────────
//!     /context (tokens)   Mostrar el uso de contexto y tokens
//!   > /compact            Compactar el historial para liberar contexto
//!
//!     ↑/↓ Navigate · enter Select · tab Complete
//!   esc to cancel                      modelo · effort
//!
//! Sin pantalla alternativa: cada tecla redibuja con movimientos de cursor
//! *relativos*, en un único `write` envuelto en "synchronized update" (sin
//! parpadeo), así que funciona aunque la terminal haga scroll.
//!
//! REDIMENSIONAR: al cambiar el ancho, Windows Terminal reajusta ("reflow") las
//! líneas ya dibujadas: cada línea de ancho W pasa a ocupar ceil(W / nuevo_ancho)
//! filas. Guardamos el ancho de cada línea dibujada y, tras un `Event::Resize`,
//! recalculamos cuántas filas FÍSICAS hay entre la parte alta de la caja y el
//! cursor antes de borrar y repintar. (KZ_NO_REFLOW=1 desactiva este cálculo en
//! terminales que recortan en vez de reajustar.)
//!
//! Teclas: Enter envía · Alt+Enter / Shift+Enter / Ctrl+J / "\"+Enter = nueva línea
//! ←→ ↑↓ · Ctrl+←→ palabra · Home/End · Ctrl+A/E/U/K/W · Ctrl+C limpia o sale
//! Menú "/": ↑↓ elegir · Enter ejecutar · Tab completar · Esc cerrar

use crate::commands::{self, Cmd, CmdInfo};
use crate::models::ModelInfo;
use crate::settings::Effort;
use crate::ui::{p, term_width, ACCENT, DIM, MUTED, RULE, TEXT};
use crossterm::{
    cursor,
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind,
        KeyModifiers,
    },
    execute, queue,
    style::{Color, Stylize},
    terminal::{self, BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate},
};
use std::io::{self, stdout, Write};
use std::time::{Duration, Instant};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Máximo de comandos visibles a la vez en el menú
const MENU_MAX: usize = 6;
/// Máximo de modelos visibles a la vez en /model
const MODELS_MAX: usize = 8;
/// Verde oliva del slider de Effort
const OLIVE: Color = Color::Rgb { r: 170, g: 180, b: 20 };

/// Lo que devuelve la caja de entrada
#[derive(Debug)]
pub enum Input {
    /// Mensaje normal para el modelo
    Text(String),
    /// Comando con barra (y los argumentos que lo siguen)
    Command(Cmd, String),
    /// Empieza por "/" pero no existe (p. ej. "/foo")
    Unknown(String),
}

/// Activa el modo raw y lo restaura siempre (también si hay un pánico)
struct RawGuard;

impl RawGuard {
    fn new() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let _ = execute!(stdout(), EnableBracketedPaste);
        Ok(RawGuard)
    }
}

impl Drop for RawGuard {
    fn drop(&mut self) {
        let _ = execute!(stdout(), DisableBracketedPaste, cursor::Show);
        let _ = terminal::disable_raw_mode();
    }
}

// ───────────────────────── Utilidades ─────────────────────────
fn cw(c: char) -> usize {
    c.width().unwrap_or(0)
}

fn term_height() -> usize {
    terminal::size().map(|(_, h)| h as usize).unwrap_or(24)
}

fn truncate_w(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for ch in s.chars() {
        let c = cw(ch);
        if w + c + 1 > max {
            break;
        }
        out.push(ch);
        w += c;
    }
    out.push('…');
    out
}

/// Ancho visible de una línea (ignora las secuencias ANSI de color)
fn vis_width(s: &str) -> usize {
    let mut w = 0;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            if it.peek() == Some(&'[') {
                it.next();
                while let Some(&n) = it.peek() {
                    it.next();
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            continue;
        }
        w += cw(c);
    }
    w
}

/// Filas físicas que ocupa una línea de `width` columnas en una terminal de `term_w`
fn rows_for(width: usize, term_w: usize) -> usize {
    width.max(1).div_ceil(term_w.max(1))
}

fn reflow_enabled() -> bool {
    std::env::var_os("KZ_NO_REFLOW").is_none()
}

/// Envía un cuadro completo de una sola vez, envuelto en "synchronized update"
/// (DECSET 2026): la terminal lo pinta atómicamente, sin parpadeo. Las que no
/// lo conocen lo ignoran.
fn flush_frame(body: Vec<u8>) {
    let mut out: Vec<u8> = Vec::with_capacity(body.len() + 24);
    let _ = queue!(out, BeginSynchronizedUpdate);
    out.extend_from_slice(&body);
    let _ = queue!(out, EndSynchronizedUpdate);
    let mut so = stdout();
    let _ = so.write_all(&out);
    let _ = so.flush();
}

/// Durante un arrastre llegan decenas de `Resize`: se agrupan (máx. ~120 ms) y se
/// devuelve el primer evento NO-resize que aparezca, para no perderlo.
fn coalesce_resize() -> Option<Event> {
    let deadline = Instant::now() + Duration::from_millis(120);
    while Instant::now() < deadline && event::poll(Duration::from_millis(25)).unwrap_or(false) {
        match event::read() {
            Ok(Event::Resize(..)) => continue,
            Ok(other) => return Some(other),
            Err(_) => return None,
        }
    }
    None
}

/// Línea de ayuda "prefijo k1 l1 · k2 l2 …"; si no cabe, quita segmentos
/// (conserva el primero y el último)
fn hint_line(prefix: &str, mut parts: Vec<(&str, &str)>, width: usize) -> String {
    let plain_w = |ps: &[(&str, &str)]| {
        vis_width(prefix)
            + ps.iter().map(|(k, l)| k.width() + 1 + l.width()).sum::<usize>()
            + 3 * ps.len().saturating_sub(1)
    };
    while parts.len() > 1 && plain_w(&parts) > width {
        if parts.len() > 2 {
            let at = parts.len() - 2;
            parts.remove(at);
        } else {
            parts.remove(0); // con dos segmentos se conserva el último (esc …)
        }
    }
    let body = parts
        .iter()
        .map(|(k, l)| format!("{} {}", p(*k, ACCENT).bold(), p(*l, DIM)))
        .collect::<Vec<_>>()
        .join(&p(" · ", DIM).to_string());
    format!("{}{}", prefix, body)
}

/// Reparte el texto en filas visuales `[inicio, fin)` (en índices de char).
/// Corta por palabras cuando puede y por carácter cuando no. Respeta '\n'.
fn layout(buf: &[char], cap: usize) -> Vec<(usize, usize)> {
    let mut rows = Vec::new();
    let (mut start, mut i, mut w) = (0usize, 0usize, 0usize);
    let mut last_space: Option<usize> = None;
    while i < buf.len() {
        let c = buf[i];
        if c == '\n' {
            rows.push((start, i));
            i += 1;
            start = i;
            w = 0;
            last_space = None;
            continue;
        }
        if w + cw(c) > cap && i > start {
            let brk = match last_space {
                Some(s) if s + 1 > start => s + 1,
                _ => i,
            };
            rows.push((start, brk));
            start = brk;
            i = brk;
            w = 0;
            last_space = None;
            continue;
        }
        if c == ' ' {
            last_space = Some(i);
        }
        w += cw(c);
        i += 1;
    }
    rows.push((start, buf.len()));
    rows
}

fn max_visible_rows() -> usize {
    term_height().saturating_sub(5).clamp(1, 10)
}

/// Pie: texto a la izquierda (el primero de `candidates` que quepa) y estado a la derecha
fn footer(status: &str, width: usize, candidates: &[&str]) -> String {
    let right = format!("{} ", status);
    let rw = right.chars().count();
    for left in candidates {
        let lw = left.chars().count();
        if lw + rw < width {
            let gap = width - lw - rw;
            return format!("{}{}{}", p(*left, DIM), " ".repeat(gap), p(&right, DIM));
        }
    }
    String::new()
}

// ───────────────────────── Vista modal en línea ─────────────────────────
/// Bloque de líneas dibujado bajo el historial. El cursor queda al final de la
/// última línea. Se redibuja entero, sin pantalla alternativa.
struct InlineView {
    /// Filas físicas desde la parte alta del bloque hasta el cursor
    up: usize,
    /// Ancho visible de cada línea dibujada (para simular el reflow)
    widths: Vec<usize>,
}

impl InlineView {
    fn new() -> Self {
        InlineView { up: 0, widths: Vec::new() }
    }

    fn draw(&mut self, lines: &[String]) {
        let mut out: Vec<u8> = Vec::new();
        let _ = queue!(out, cursor::Hide);
        if self.up > 0 {
            let _ = queue!(out, cursor::MoveUp(self.up as u16));
        }
        let _ = queue!(out, cursor::MoveToColumn(0));
        for (i, l) in lines.iter().enumerate() {
            let _ = queue!(out, Clear(ClearType::CurrentLine));
            out.extend_from_slice(l.as_bytes());
            if i + 1 < lines.len() {
                out.extend_from_slice(b"\r\n");
            }
        }
        let _ = queue!(out, Clear(ClearType::FromCursorDown));
        flush_frame(out);
        self.widths = lines.iter().map(|l| vis_width(l)).collect();
        // Una línea más ancha que la terminal ocupa varias filas físicas: hay que contarlas
        // para que el siguiente redibujado suba hasta la parte alta del bloque
        self.up = self.physical_rows_above_cursor();
    }

    /// Filas físicas entre la parte alta del bloque y el cursor (que queda al final)
    fn physical_rows_above_cursor(&self) -> usize {
        let w = term_width();
        let n = self.widths.len();
        if n == 0 {
            return 0;
        }
        self.widths[..n - 1].iter().map(|&x| rows_for(x, w)).sum::<usize>() + rows_for(self.widths[n - 1], w) - 1
    }

    /// Tras un Resize: filas físicas reales entre la parte alta y el cursor
    fn on_resize(&mut self) {
        if !reflow_enabled() || self.widths.is_empty() {
            return;
        }
        self.up = self.physical_rows_above_cursor();
    }

    /// Borra el bloque y deja el cursor donde empezaba
    fn erase(&mut self) {
        let mut out: Vec<u8> = Vec::new();
        if self.up > 0 {
            let _ = queue!(out, cursor::MoveUp(self.up as u16));
        }
        let _ = queue!(out, cursor::MoveToColumn(0), Clear(ClearType::FromCursorDown), cursor::Show);
        flush_frame(out);
        self.up = 0;
        self.widths.clear();
    }
}

// ───────────────────────── Menú de comandos ─────────────────────────
/// Línea de ayuda: ↑/↓ Navigate · enter Select · tab Complete
fn menu_hints() -> String {
    let key = |s: &str| p(s, ACCENT).bold().to_string();
    let txt = |s: &str| p(s, DIM).to_string();
    format!(
        "  {} {} {} {} {} {} {} {}",
        key("↑/↓"),
        txt("Navigate"),
        txt("·"),
        key("enter"),
        txt("Select"),
        txt("·"),
        key("tab"),
        txt("Complete")
    )
}

fn menu_row(c: &CmdInfo, selected: bool, name_col: usize, width: usize) -> String {
    let label = c.label();
    let pad = name_col.saturating_sub(label.width());
    let mark = if selected { format!("{} ", p(">", ACCENT).bold()) } else { "  ".to_string() };
    let name = if selected {
        p(label, ACCENT).bold().to_string()
    } else {
        p(label, TEXT).to_string()
    };
    let desc = p(truncate_w(c.desc, width.saturating_sub(2 + name_col)), MUTED);
    format!("{}{}{}{}", mark, name, " ".repeat(pad), desc)
}

/// Estado del menú calculado a partir de lo escrito
fn compute_menu(
    ed: &Editor,
    dismissed: &mut bool,
    last_q: &mut Option<String>,
    sel: &mut usize,
    scroll: &mut usize,
) -> Vec<&'static CmdInfo> {
    let q = ed.slash_query();
    if q.is_none() {
        *dismissed = false; // al salir del modo "/" se rearma el menú
    }
    if q != *last_q {
        *sel = 0;
        *scroll = 0;
        *last_q = q.clone();
    }
    if *dismissed {
        return Vec::new();
    }
    let items = q.map(|q| commands::filter(&q)).unwrap_or_default();
    if *sel >= items.len() {
        *sel = 0;
    }
    items
}

// ───────────────────────── Editor ─────────────────────────
struct Editor {
    buf: Vec<char>,
    cur: usize,
    want_col: Option<usize>,
    view_top: usize,
    /// Fila (física) donde está el cursor, contada desde la regla superior de la caja
    cur_line: usize,
    /// Columna del cursor en pantalla
    cur_col: usize,
    /// Ancho visible de cada línea de la caja tal como se dibujó (para el reflow)
    widths: Vec<usize>,
}

type MenuArg<'a> = Option<(&'a [&'static CmdInfo], usize, &'a mut usize)>;

impl Editor {
    fn new() -> Self {
        Editor {
            buf: Vec::new(),
            cur: 0,
            want_col: None,
            view_top: 0,
            cur_line: 0,
            cur_col: 0,
            widths: Vec::new(),
        }
    }

    fn text(&self) -> String {
        self.buf.iter().collect()
    }

    fn set_text(&mut self, s: &str) {
        self.buf = s.chars().collect();
        self.cur = self.buf.len();
        self.view_top = 0;
        self.want_col = None;
    }

    /// Texto tras la "/" si la caja es un único token que empieza por "/"
    fn slash_query(&self) -> Option<String> {
        if self.buf.first() != Some(&'/') || self.buf.iter().any(|c| c.is_whitespace()) {
            return None;
        }
        Some(self.buf[1..].iter().collect())
    }

    fn insert(&mut self, c: char) {
        self.buf.insert(self.cur, c);
        self.cur += 1;
    }

    fn insert_str(&mut self, s: &str) {
        for c in s.replace("\r\n", "\n").replace('\r', "\n").chars() {
            match c {
                '\t' => {
                    self.insert(' ');
                    self.insert(' ');
                }
                '\n' => self.insert('\n'),
                c if c.is_control() => {}
                c => self.insert(c),
            }
        }
    }

    /// Ancho útil de una fila: terminal − 2 (prefijo) − 1 (celda del cursor)
    fn cap() -> usize {
        term_width().saturating_sub(3).max(4)
    }

    fn rows(&self) -> Vec<(usize, usize)> {
        layout(&self.buf, Self::cap())
    }

    /// (fila, columna) del cursor
    fn locate(&self, rows: &[(usize, usize)]) -> (usize, usize) {
        let r = rows.iter().rposition(|&(s, _)| s <= self.cur).unwrap_or(0);
        let col = self.buf[rows[r].0..self.cur].iter().map(|&c| cw(c)).sum();
        (r, col)
    }

    /// Último índice donde puede estar el cursor dentro de la fila `r`
    fn max_idx(rows: &[(usize, usize)], r: usize) -> usize {
        let (s, e) = rows[r];
        let wrapped = r + 1 < rows.len() && rows[r + 1].0 == e;
        if wrapped && e > s { e - 1 } else { e }
    }

    fn move_vertical(&mut self, delta: isize) -> bool {
        let rows = self.rows();
        let (r, col) = self.locate(&rows);
        let t = r as isize + delta;
        if t < 0 || t >= rows.len() as isize {
            return false;
        }
        let want = *self.want_col.get_or_insert(col);
        let t = t as usize;
        let max_idx = Self::max_idx(&rows, t);
        let (mut idx, mut w) = (rows[t].0, 0usize);
        while idx < max_idx && w + cw(self.buf[idx]) <= want {
            w += cw(self.buf[idx]);
            idx += 1;
        }
        self.cur = idx;
        true
    }

    fn home(&mut self) {
        let rows = self.rows();
        let (r, _) = self.locate(&rows);
        self.cur = rows[r].0;
    }

    fn end(&mut self) {
        let rows = self.rows();
        let (r, _) = self.locate(&rows);
        self.cur = Self::max_idx(&rows, r);
    }

    fn word_left_idx(&self) -> usize {
        let mut i = self.cur;
        while i > 0 && self.buf[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !self.buf[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    fn word_right_idx(&self) -> usize {
        let mut i = self.cur;
        while i < self.buf.len() && self.buf[i].is_whitespace() {
            i += 1;
        }
        while i < self.buf.len() && !self.buf[i].is_whitespace() {
            i += 1;
        }
        i
    }

    fn delete_range(&mut self, a: usize, b: usize) {
        self.buf.drain(a..b);
        self.cur = a;
    }

    fn line_start(&self) -> usize {
        self.buf[..self.cur].iter().rposition(|&c| c == '\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self) -> usize {
        self.buf[self.cur..].iter().position(|&c| c == '\n').map_or(self.buf.len(), |i| self.cur + i)
    }

    /// Tras un Resize la terminal ya reajustó (reflow) lo dibujado: recalcula en
    /// qué fila física está el cursor respecto a la parte alta de la caja, para
    /// que el siguiente `draw` borre desde el sitio correcto.
    fn on_resize(&mut self) {
        if !reflow_enabled() || self.widths.is_empty() {
            return;
        }
        let w = term_width();
        let above: usize = self.widths.iter().take(self.cur_line).map(|&x| rows_for(x, w)).sum();
        self.cur_line = above + self.cur_col / w.max(1);
    }

    /// Redibuja la caja. `final_` = versión para el historial (sin regla inferior, menú ni footer).
    fn draw(&mut self, status: &str, final_: bool, menu: MenuArg) {
        let width = term_width().saturating_sub(1);
        let rows = self.rows();
        let (crow, ccol) = self.locate(&rows);

        let (top, visible) = if final_ {
            (0, rows.len())
        } else {
            let visible = rows.len().min(max_visible_rows());
            if crow < self.view_top {
                self.view_top = crow;
            }
            if crow >= self.view_top + visible {
                self.view_top = crow + 1 - visible;
            }
            self.view_top = self.view_top.min(rows.len() - visible);
            (self.view_top, visible)
        };

        let rule = p("─".repeat(width), RULE).to_string();
        let mut lines = vec![rule.clone()];
        for r in top..top + visible {
            let (s, e) = rows[r];
            let text: String = self.buf[s..e].iter().collect();
            let prefix = if r == 0 {
                format!("{} ", p(">", ACCENT).bold())
            } else {
                "  ".to_string()
            };
            lines.push(format!("{}{}", prefix, p(text, TEXT)));
        }
        let cursor_line = 1 + crow.saturating_sub(top);

        if !final_ {
            lines.push(rule);
            if let Some((items, sel, scroll)) = menu {
                // Filas disponibles: lo que deja la terminal bajo la caja
                let reserved = lines.len() + 2 /* ↑↓ more */ + 3 /* blanco, ayuda, pie */;
                let vis = items
                    .len()
                    .min(MENU_MAX)
                    .min(term_height().saturating_sub(reserved + 1))
                    .max(1);
                if sel < *scroll {
                    *scroll = sel;
                } else if sel >= *scroll + vis {
                    *scroll = sel + 1 - vis;
                }
                *scroll = (*scroll).min(items.len() - vis);

                let name_col = commands::COMMANDS.iter().map(|c| c.label().width()).max().unwrap_or(0) + 2;
                let up = *scroll;
                let down = items.len() - *scroll - vis;
                if up > 0 {
                    lines.push(p(format!("  ↑ {} more", up), DIM).to_string());
                }
                for i in *scroll..*scroll + vis {
                    lines.push(menu_row(items[i], i == sel, name_col, width));
                }
                if down > 0 {
                    lines.push(p(format!("  ↓ {} more", down), DIM).to_string());
                }
                lines.push(String::new());
                lines.push(menu_hints());
                lines.push(footer(status, width, &["esc to cancel", ""]));
            } else {
                lines.push(footer(
                    status,
                    width,
                    &[
                        "  Enter sends · Alt+Enter newline · / commands",
                        "  / commands · Alt+Enter newline",
                        "  / commands",
                        "",
                    ],
                ));
            }
        }

        let mut out: Vec<u8> = Vec::new();
        let _ = queue!(out, cursor::Hide);
        if self.cur_line > 0 {
            let _ = queue!(out, cursor::MoveUp(self.cur_line as u16));
        }
        let _ = queue!(out, cursor::MoveToColumn(0));
        for (i, l) in lines.iter().enumerate() {
            let _ = queue!(out, Clear(ClearType::CurrentLine));
            out.extend_from_slice(l.as_bytes());
            if i + 1 < lines.len() {
                out.extend_from_slice(b"\r\n");
            }
        }
        // Borra lo que sobre de la caja anterior (cuando encoge o se cierra el menú)
        let _ = queue!(out, Clear(ClearType::FromCursorDown));
        if final_ {
            out.extend_from_slice(b"\r\n");
            self.cur_line = 0;
            self.cur_col = 0;
            self.widths.clear();
        } else {
            let up = lines.len() - 1 - cursor_line;
            if up > 0 {
                let _ = queue!(out, cursor::MoveUp(up as u16));
            }
            let _ = queue!(out, cursor::MoveToColumn((2 + ccol) as u16));
            self.cur_line = cursor_line;
            self.cur_col = 2 + ccol;
            self.widths = lines.iter().map(|l| vis_width(l)).collect();
        }
        let _ = queue!(out, cursor::Show);
        flush_frame(out);
    }

    /// Borra la caja de la pantalla (al salir con Ctrl+C / Ctrl+D)
    fn erase(&mut self) {
        let mut out: Vec<u8> = Vec::new();
        if self.cur_line > 0 {
            let _ = queue!(out, cursor::MoveUp(self.cur_line as u16));
        }
        let _ = queue!(out, cursor::MoveToColumn(0), Clear(ClearType::FromCursorDown), cursor::Show);
        flush_frame(out);
        self.cur_line = 0;
        self.widths.clear();
    }
}

/// "/context" -> Command · "/foo" -> Unknown · cualquier otra cosa -> Text
fn classify(text: &str) -> Input {
    if text.starts_with('/') {
        let mut parts = text.splitn(2, char::is_whitespace);
        let token = parts.next().unwrap_or("");
        let args = parts.next().unwrap_or("").trim().to_string();
        if let Some(info) = commands::resolve(token) {
            return Input::Command(info.cmd, args);
        }
        // Un solo token sin más barras ("/foo") es un comando mal escrito;
        // "/home/usuario" o una frase que empieza por "/" se envían como texto.
        if !text.contains(char::is_whitespace) && !text[1..].contains('/') {
            return Input::Unknown(text.to_string());
        }
    }
    Input::Text(text.to_string())
}

pub struct InputBox {
    history: Vec<String>,
}

impl InputBox {
    pub fn new() -> Self {
        InputBox { history: Vec::new() }
    }

    fn push_history(&mut self, t: &str) {
        if !t.is_empty() && self.history.last().map(String::as_str) != Some(t) {
            self.history.push(t.to_string());
        }
    }

    /// Lee un mensaje o comando. `status` = texto del pie derecho ("modelo · effort").
    /// `None` = el usuario quiere salir (Ctrl+C / Ctrl+D con la caja vacía)
    pub fn read(&mut self, status: &str) -> Option<Input> {
        let Ok(_guard) = RawGuard::new() else {
            return Self::read_plain();
        };
        let mut ed = Editor::new();
        let mut pos: Option<usize> = None; // posición en el historial
        let mut draft = String::new(); // lo que había escrito antes de navegar
        let mut pending: Option<Event> = None; // evento leído de más al agrupar resizes

        // Estado del menú "/"
        let (mut sel, mut scroll) = (0usize, 0usize);
        let mut last_q: Option<String> = None;
        let mut dismissed = false;
        let mut items = compute_menu(&ed, &mut dismissed, &mut last_q, &mut sel, &mut scroll);
        ed.draw(status, false, None);

        loop {
            let ev = match pending.take() {
                Some(e) => e,
                None => event::read().ok()?,
            };
            match ev {
                Event::Key(k) if k.kind == KeyEventKind::Release => continue,
                Event::Key(k) => {
                    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                    let alt = k.modifiers.contains(KeyModifiers::ALT);
                    let shift = k.modifiers.contains(KeyModifiers::SHIFT);
                    if !matches!(k.code, KeyCode::Up | KeyCode::Down) {
                        ed.want_col = None;
                    }

                    // ── Menú abierto: estas teclas son del menú ──
                    let handled = if !items.is_empty() && !ctrl && !alt {
                        match k.code {
                            KeyCode::Up => {
                                sel = (sel + items.len() - 1) % items.len();
                                true
                            }
                            KeyCode::Down => {
                                sel = (sel + 1) % items.len();
                                true
                            }
                            KeyCode::Tab => {
                                // Completa y cierra el menú (el espacio final lo cierra)
                                ed.set_text(&format!("/{} ", items[sel].name));
                                true
                            }
                            KeyCode::Esc => {
                                dismissed = true;
                                true
                            }
                            KeyCode::Enter if !shift => {
                                let c = items[sel];
                                let text = format!("/{}", c.name);
                                ed.set_text(&text);
                                ed.draw(status, true, None);
                                self.push_history(&text);
                                return Some(Input::Command(c.cmd, String::new()));
                            }
                            _ => false,
                        }
                    } else {
                        false
                    };

                    if !handled {
                        match k.code {
                            KeyCode::Enter => {
                                if shift || alt || ctrl {
                                    ed.insert('\n');
                                } else if ed.cur == ed.buf.len() && ed.buf.last() == Some(&'\\') {
                                    // "\" + Enter = nueva línea (funciona en cualquier terminal)
                                    ed.buf.pop();
                                    ed.cur -= 1;
                                    ed.insert('\n');
                                } else if event::poll(Duration::from_millis(8)).unwrap_or(false) {
                                    // Hay más teclas ya en cola: es un pegado sin bracketed paste
                                    ed.insert('\n');
                                } else if ed.buf.iter().all(|c| c.is_whitespace()) {
                                    continue; // caja vacía: ignorar
                                } else {
                                    let text = ed.text().trim().to_string();
                                    ed.draw(status, true, None);
                                    self.push_history(&text);
                                    return Some(classify(&text));
                                }
                            }
                            KeyCode::Char(c) if ctrl && !alt => match c.to_ascii_lowercase() {
                                'c' => {
                                    if ed.buf.is_empty() {
                                        ed.erase();
                                        return None;
                                    }
                                    ed.set_text("");
                                    pos = None;
                                }
                                'd' => {
                                    if ed.buf.is_empty() {
                                        ed.erase();
                                        return None;
                                    }
                                }
                                'j' => ed.insert('\n'),
                                'a' => ed.home(),
                                'e' => ed.end(),
                                'u' => {
                                    let s = ed.line_start();
                                    ed.delete_range(s, ed.cur);
                                }
                                'k' => {
                                    let e = ed.line_end();
                                    ed.delete_range(ed.cur, e);
                                }
                                'w' => {
                                    let s = ed.word_left_idx();
                                    ed.delete_range(s, ed.cur);
                                }
                                _ => {}
                            },
                            KeyCode::Char(c) if alt && !ctrl => match c {
                                'b' => ed.cur = ed.word_left_idx(),
                                'f' => ed.cur = ed.word_right_idx(),
                                _ => {}
                            },
                            // Incluye AltGr (Windows lo reporta como Ctrl+Alt): @ € ñ en teclado español
                            KeyCode::Char(c) => ed.insert(c),
                            KeyCode::Tab => ed.insert_str("  "),
                            KeyCode::Backspace => {
                                if ctrl || alt {
                                    let s = ed.word_left_idx();
                                    ed.delete_range(s, ed.cur);
                                } else if ed.cur > 0 {
                                    ed.cur -= 1;
                                    ed.buf.remove(ed.cur);
                                }
                            }
                            KeyCode::Delete => {
                                if ed.cur < ed.buf.len() {
                                    ed.buf.remove(ed.cur);
                                }
                            }
                            KeyCode::Left => {
                                if ctrl || alt {
                                    ed.cur = ed.word_left_idx();
                                } else if ed.cur > 0 {
                                    ed.cur -= 1;
                                }
                            }
                            KeyCode::Right => {
                                if ctrl || alt {
                                    ed.cur = ed.word_right_idx();
                                } else if ed.cur < ed.buf.len() {
                                    ed.cur += 1;
                                }
                            }
                            KeyCode::Home => ed.home(),
                            KeyCode::End => ed.end(),
                            KeyCode::Up => {
                                if !ed.move_vertical(-1) && !self.history.is_empty() {
                                    let np = match pos {
                                        None => {
                                            draft = ed.text();
                                            self.history.len() - 1
                                        }
                                        Some(i) => i.saturating_sub(1),
                                    };
                                    pos = Some(np);
                                    let h = self.history[np].clone();
                                    ed.set_text(&h);
                                }
                            }
                            KeyCode::Down => {
                                if !ed.move_vertical(1) {
                                    if let Some(i) = pos {
                                        if i + 1 < self.history.len() {
                                            pos = Some(i + 1);
                                            let h = self.history[i + 1].clone();
                                            ed.set_text(&h);
                                        } else {
                                            pos = None;
                                            let d = std::mem::take(&mut draft);
                                            ed.set_text(&d);
                                        }
                                    }
                                }
                            }
                            _ => continue,
                        }
                    }
                }
                Event::Paste(s) => {
                    ed.want_col = None;
                    ed.insert_str(&s);
                }
                Event::Resize(..) => {
                    pending = coalesce_resize();
                    ed.on_resize();
                }
                _ => continue,
            }
            items = compute_menu(&ed, &mut dismissed, &mut last_q, &mut sel, &mut scroll);
            let view = if items.is_empty() { None } else { Some((items.as_slice(), sel, &mut scroll)) };
            ed.draw(status, false, view);
        }
    }

    /// Respaldo cuando stdin no es una terminal (entrada por tubería)
    fn read_plain() -> Option<Input> {
        print!("> ");
        let _ = stdout().flush();
        let mut s = String::new();
        match io::stdin().read_line(&mut s) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(classify(s.trim())),
        }
    }
}

// ───────────────────────── Visor modal (/context) ─────────────────────────
/// Muestra `lines` en línea, bajo el historial, y espera Esc/Enter.
/// Al cerrar borra el panel y deja el cursor donde estaba: el historial y el
/// scroll quedan intactos. Si no caben: ↑↓ / PgUp / PgDn / Ctrl+Home / Ctrl+End.
pub fn show_panel(lines: &[String]) {
    let Ok(_guard) = RawGuard::new() else {
        for l in lines {
            println!("{l}");
        }
        return;
    };

    let mut view = InlineView::new();
    let mut top = 0usize;
    let mut pending: Option<Event> = None;
    loop {
        let width = term_width().saturating_sub(1);
        let maxv = term_height().saturating_sub(3).max(3);
        let max_top = lines.len().saturating_sub(maxv);
        top = top.min(max_top);
        let end = (top + maxv).min(lines.len());

        let parts: Vec<(&str, &str)> = if lines.len() > maxv {
            vec![("↑/↓", "Scroll"), ("pgup/pgdn", "Page"), ("ctrl+end", "Bottom"), ("ctrl+home", "Top"), ("esc", "Close")]
        } else {
            vec![("esc/enter", "Close")]
        };
        let mut frame: Vec<String> = lines[top..end].to_vec();
        frame.push(hint_line("  ", parts, width));
        view.draw(&frame);

        let ev = match pending.take() {
            Some(e) => e,
            None => match event::read() {
                Ok(e) => e,
                Err(_) => break,
            },
        };
        match ev {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => break,
                    KeyCode::Char('c') if ctrl => break,
                    KeyCode::Up => top = top.saturating_sub(1),
                    KeyCode::Down => top = (top + 1).min(max_top),
                    KeyCode::PageUp => top = top.saturating_sub(maxv),
                    KeyCode::PageDown => top = (top + maxv).min(max_top),
                    KeyCode::Home if ctrl => top = 0,
                    KeyCode::End if ctrl => top = max_top,
                    _ => {}
                }
            }
            Event::Resize(..) => {
                pending = coalesce_resize();
                view.on_resize();
            }
            _ => {}
        }
    }
    view.erase();
}

// ───────────────────────── Selector de modelo (/model, /effort) ─────────────────────────
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickFocus {
    /// /model: buscador + lista + slider
    Models,
    /// /effort: solo el slider
    EffortOnly,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModelTab {
    Local,
    Gemini,
}

pub struct Picked {
    pub model: String,
    pub effort: Effort,
    pub provider: crate::models::ProviderKind,
    pub account_id: Option<String>,
}

fn fmt_size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1.0 { format!("{:.1} GB", gb) } else { format!("{:.0} MB", bytes as f64 / 1e6) }
}

/// ◂ ───◎───────○───────○─── ▸  (la pista se acorta en terminales estrechas)
fn effort_track(sel: Effort, t: usize) -> String {
    let stops = [0, t / 2, t];
    let mut s = String::new();
    for i in 0..=t {
        match stops.iter().position(|&x| x == i) {
            Some(k) if Effort::ALL[k] == sel => s.push_str(&p("◎", OLIVE).bold().to_string()),
            Some(_) => s.push_str(&p("○", DIM).to_string()),
            None => s.push_str(&p("─", DIM).to_string()),
        }
    }
    s
}

fn effort_labels(sel: Effort, t: usize) -> String {
    let stops = [0, t / 2, t];
    let (mut s, mut col) = (String::new(), 0usize);
    for (k, e) in Effort::ALL.iter().enumerate() {
        let l = e.label();
        let start = stops[k].saturating_sub(l.len() / 2).max(col);
        s.push_str(&" ".repeat(start - col));
        let styled = if *e == sel { p(l, OLIVE) } else { p(l, MUTED) };
        s.push_str(&styled.to_string());
        col = start + l.len();
    }
    s
}

#[allow(clippy::too_many_arguments)]
fn picker_lines(
    items: &[&ModelInfo],
    sel: usize,
    scroll: &mut usize,
    name_col: usize,
    current: &str,
    current_account_id: Option<&str>,
    query: &str,
    eff: Effort,
    focus: PickFocus,
    tab: ModelTab,
) -> Vec<String> {
    let width = term_width().saturating_sub(1);
    let mut lines = Vec::new();
    let title = if focus == PickFocus::Models { "Switch Model" } else { "Effort" };
    lines.push(p(title, TEXT).to_string());
    lines.push(String::new());

    if focus == PickFocus::Models {
        // Pestañas de Proveedor (Tab to cycle)
        let tab_local = if tab == ModelTab::Local {
            p("Local (Ollama)", ACCENT).bold().underlined().to_string()
        } else {
            p("Local (Ollama)", MUTED).to_string()
        };
        let tab_gemini = if tab == ModelTab::Gemini {
            p("Google Cloud (Gemini)", ACCENT).bold().underlined().to_string()
        } else {
            p("Google Cloud (Gemini)", MUTED).to_string()
        };
        lines.push(format!("  {} (tab to cycle)", p("Provider", DIM)));
        lines.push(format!("  {}    {}", tab_local, tab_gemini));
        lines.push(String::new());

        // Buscador con "cursor" de bloque propio
        lines.push(format!("  {} {}\x1b[7m \x1b[0m", p("Search:", MUTED), p(query, TEXT)));
        lines.push(format!("{}{}", " ".repeat(10), p("─".repeat(19), RULE)));
        lines.push(String::new());

        if items.is_empty() {
            let msg = if tab == ModelTab::Local {
                "  No matching local models"
            } else {
                "  No active Gemini accounts found"
            };
            lines.push(p(msg, DIM).to_string());
        } else {
            let fixed = 18; // líneas fijas de la pantalla + pestañas + indicadores ↑↓
            let vis = items
                .len()
                .min(MODELS_MAX)
                .min(term_height().saturating_sub(fixed + 1))
                .max(1);
            if sel < *scroll {
                *scroll = sel;
            } else if sel >= *scroll + vis {
                *scroll = sel + 1 - vis;
            }
            *scroll = (*scroll).min(items.len() - vis);
            if *scroll > 0 {
                lines.push(p(format!("  ↑ {} more", *scroll), DIM).to_string());
            }
            for i in *scroll..*scroll + vis {
                let m = items[i];
                let shown = truncate_w(&m.name, width.saturating_sub(25).max(10));
                let pad = name_col.saturating_sub(shown.width());
                let extra = match m.provider {
                    crate::models::ProviderKind::Local => {
                        if m.name == current && current_account_id.is_none() {
                            p("(current)", DIM).to_string()
                        } else if let Some(sz) = m.size {
                            p(fmt_size(sz), DIM).to_string()
                        } else {
                            String::new()
                        }
                    }
                    crate::models::ProviderKind::Gemini => {
                        let email = m.account_email.as_deref().unwrap_or("");
                        let name = m.account_name.as_deref().unwrap_or("");
                        let is_cur = m.name == current && m.account_id.as_deref() == current_account_id;
                        let cur_badge = if is_cur { " (current)" } else { "" };
                        p(format!("{} ({}){}", email, name, cur_badge), DIM).to_string()
                    }
                };
                let row = if i == sel {
                    format!("{} {}{}{}", p(">", ACCENT).bold(), p(shown, ACCENT).bold(), " ".repeat(pad), extra)
                } else {
                    format!("  {}{}{}", p(shown, TEXT), " ".repeat(pad), extra)
                };
                lines.push(row);
            }
            let below = items.len() - *scroll - vis;
            if below > 0 {
                lines.push(p(format!("  ↓ {} more", below), DIM).to_string());
            }
        }
        lines.push(String::new());
    }

    // Slider de Effort
    let t = (width.saturating_sub(20).clamp(8, 30) / 2) * 2;
    let left = if eff == Effort::Low { p("◂", DIM) } else { p("◂", ACCENT) };
    let right = if eff == Effort::High { p("▸", DIM) } else { p("▸", ACCENT) };
    lines.push(format!("  {}  {}  {}  {}", p("Effort", TEXT), left, effort_track(eff, t), right));
    lines.push(format!("{}{}", " ".repeat(13), effort_labels(eff, t)));
    let desc = truncate_w(eff.desc(), width.saturating_sub(12));
    lines.push(format!("{}{}", " ".repeat(12), p(desc, MUTED).italic()));
    lines.push(String::new());

    // Ayuda y estado
    let parts: Vec<(&str, &str)> = if focus == PickFocus::Models {
        vec![("tab", "Provider"), ("↑/↓", "Navigate"), ("←/→", "Effort"), ("enter", "Select"), ("esc", "Go Back")]
    } else {
        vec![("←/→", "Effort"), ("enter", "Select"), ("esc", "Go Back")]
    };
    lines.push(hint_line(&format!("{} ", p("Keyboard:", TEXT)), parts, width));
    lines.push(String::new());
    let model_now = match (focus, items.get(sel)) {
        (PickFocus::Models, Some(m)) => {
            if let Some(acc) = &m.account_email {
                format!("{} ({})", m.name, acc)
            } else {
                m.name.clone()
            }
        }
        _ => current.to_string(),
    };
    let status = truncate_w(&format!("{} · {}", model_now, eff.label()), width.saturating_sub(2));
    let pad = width.saturating_sub(status.width() + 1);
    lines.push(format!("{}{}", " ".repeat(pad), p(status, DIM)));
    lines
}

/// Pantalla "Switch Model": buscador, lista navegable y slider de Effort.
/// Enter aplica (devuelve modelo, esfuerzo, proveedor y cuenta) · Esc cancela (None).
pub fn pick_model(
    local_models: &[ModelInfo],
    gemini_models: &[ModelInfo],
    current: &str,
    current_account_id: Option<&str>,
    effort: Effort,
    focus: PickFocus,
) -> Option<Picked> {
    let _guard = RawGuard::new().ok()?;
    let mut view = InlineView::new();
    let (mut query, mut sel, mut scroll) = (String::new(), 0usize, 0usize);
    let mut eff = effort;
    let mut tab = if current_account_id.is_some() {
        ModelTab::Gemini
    } else {
        ModelTab::Local
    };
    let mut pending: Option<Event> = None;

    loop {
        let q = query.to_lowercase();
        let active_list = match tab {
            ModelTab::Local => local_models,
            ModelTab::Gemini => gemini_models,
        };
        let items: Vec<&ModelInfo> = active_list
            .iter()
            .filter(|m| {
                m.name.to_lowercase().contains(&q)
                    || m.account_email.as_ref().map_or(false, |e| e.to_lowercase().contains(&q))
                    || m.account_name.as_ref().map_or(false, |n| n.to_lowercase().contains(&q))
            })
            .collect();

        if sel >= items.len() {
            sel = items.len().saturating_sub(1);
        }

        let name_col = active_list
            .iter()
            .map(|m| m.name.width())
            .max()
            .unwrap_or(10)
            .clamp(10, 30)
            + 3;

        let lines = picker_lines(
            &items,
            sel,
            &mut scroll,
            name_col,
            current,
            current_account_id,
            &query,
            eff,
            focus,
            tab,
        );
        view.draw(&lines);

        let ev = match pending.take() {
            Some(e) => e,
            None => match event::read() {
                Ok(e) => e,
                Err(_) => {
                    view.erase();
                    return None;
                }
            },
        };
        match ev {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                let alt = k.modifiers.contains(KeyModifiers::ALT);
                match k.code {
                    KeyCode::Esc => {
                        view.erase();
                        return None;
                    }
                    KeyCode::Char('c') if ctrl && !alt => {
                        view.erase();
                        return None;
                    }
                    KeyCode::Tab if focus == PickFocus::Models => {
                        tab = match tab {
                            ModelTab::Local => ModelTab::Gemini,
                            ModelTab::Gemini => ModelTab::Local,
                        };
                        sel = 0;
                        scroll = 0;
                        query.clear();
                    }
                    KeyCode::Enter => {
                        let picked_item = match focus {
                            PickFocus::EffortOnly => None,
                            PickFocus::Models => items.get(sel).copied(),
                        };
                        view.erase();
                        if let Some(m) = picked_item {
                            return Some(Picked {
                                model: m.name.clone(),
                                effort: eff,
                                provider: m.provider,
                                account_id: m.account_id.clone(),
                            });
                        } else {
                            return Some(Picked {
                                model: current.to_string(),
                                effort: eff,
                                provider: if current_account_id.is_some() {
                                    crate::models::ProviderKind::Gemini
                                } else {
                                    crate::models::ProviderKind::Local
                                },
                                account_id: current_account_id.map(str::to_string),
                            });
                        }
                    }
                    KeyCode::Up if focus == PickFocus::Models && !items.is_empty() => {
                        sel = (sel + items.len() - 1) % items.len();
                    }
                    KeyCode::Down if focus == PickFocus::Models && !items.is_empty() => {
                        sel = (sel + 1) % items.len();
                    }
                    KeyCode::Left => eff = eff.prev(),
                    KeyCode::Right => eff = eff.next(),
                    KeyCode::Backspace if focus == PickFocus::Models => {
                        query.pop();
                        sel = 0;
                        scroll = 0;
                    }
                    KeyCode::Char('u') if ctrl && !alt && focus == PickFocus::Models => {
                        query.clear();
                        sel = 0;
                        scroll = 0;
                    }
                    KeyCode::Char(c)
                        if focus == PickFocus::Models && ((!ctrl && !alt) || (ctrl && alt)) =>
                    {
                        query.push(c);
                        sel = 0;
                        scroll = 0;
                    }
                    _ => {}
                }
            }
            Event::Resize(..) => {
                pending = coalesce_resize();
                view.on_resize();
            }
            _ => {}
        }
    }
}

// ───────────────────────── Selector de sesiones (/resume) ─────────────────────────

/// Resultado del selector de sesiones.
pub enum SessionPick {
    Selected(crate::session::SessionRecord),
    Cancelled,
}

use crate::session::SessionMeta;
use crate::ui::ERR;

const SESSIONS_PAGE: usize = 10;

enum SessMode {
    Browse,
    Rename(String),
    Confirm,
}

fn pad_right(s: &str, w: usize) -> String {
    format!("{}{}", s, " ".repeat(w.saturating_sub(s.width())))
}

fn pad_left(s: &str, w: usize) -> String {
    format!("{}{}", " ".repeat(w.saturating_sub(s.width())), s)
}

fn steps_label(n: usize) -> String {
    if n == 1 { "1 step".to_string() } else { format!("{n} steps") }
}

/// Filas por página: 10, menos si la terminal es baja
fn sessions_page_size() -> usize {
    term_height().saturating_sub(12).clamp(3, SESSIONS_PAGE)
}

struct SessFrame<'a> {
    all: &'a [SessionMeta],
    items: &'a [usize],
    sel: usize,
    tab: usize,
    query: &'a str,
    mode: &'a SessMode,
    note: Option<&'a str>,
    status: &'a str,
}

fn session_picker_lines(f: &SessFrame) -> Vec<String> {
    let width = term_width().saturating_sub(1);
    let ps = sessions_page_size();
    let mut lines = Vec::new();

    // Pestañas: CLI (este directorio) / All (todas)
    let tab = |label: &str, active: bool| {
        if active { p(label, ACCENT).bold().underlined().to_string() } else { p(label, DIM).to_string() }
    };
    lines.push(format!("   {}    {}    {}", tab("CLI", f.tab == 0), tab("All", f.tab == 1), p("(tab to cycle)", DIM)));
    lines.push(String::new());
    lines.push(format!("  {}", p("Conversations", TEXT).bold()));

    // Buscador / renombrar / confirmar borrado
    const BLOCK: &str = "\x1b[7m \x1b[0m";
    match f.mode {
        SessMode::Rename(text) => lines.push(format!("  {} {}{}", p("Rename:", ACCENT), p(text, TEXT), BLOCK)),
        SessMode::Confirm => {
            let t = f.items.get(f.sel).map(|&i| f.all[i].title.as_str()).unwrap_or("");
            let t = truncate_w(t, width.saturating_sub(24));
            lines.push(format!("  {} {}", p(format!("Delete “{t}”?"), ERR), p("(y/n)", DIM)));
        }
        SessMode::Browse if f.query.is_empty() => {
            lines.push(format!("  {}{}", BLOCK, p("Type to search conversations...", DIM)));
        }
        SessMode::Browse => lines.push(format!("  {}{}", p(f.query, TEXT), BLOCK)),
    }

    // Filas
    let n = f.items.len();
    let page = f.sel / ps;
    let (start, end) = (page * ps, ((page + 1) * ps).min(n));
    if n == 0 {
        let msg = if f.query.is_empty() { "No conversations yet" } else { "No matching conversations" };
        lines.push(format!("  {}", p(msg, DIM)));
    } else {
        let now = crate::session::now_unix();
        let metas: Vec<&SessionMeta> = f.items.iter().map(|&i| &f.all[i]).collect();
        let steps: Vec<String> = metas.iter().map(|m| steps_label(m.step_count)).collect();
        let times: Vec<String> = metas.iter().map(|m| crate::session::relative_time(m.updated_at)).collect();
        let _ = now;
        let steps_w = steps.iter().map(|s| s.width()).max().unwrap_or(0);
        let time_w = times.iter().map(|s| s.width()).max().unwrap_or(0);
        let ws_w = metas.iter().map(|m| m.workspace_name.width()).max().unwrap_or(0).min(24);

        // Si no cabe todo se sacrifican columnas: workspace, pasos, tiempo
        let inner = width.saturating_sub(2);
        let (mut show_ws, mut show_steps, mut show_time) = (true, true, true);
        let right = |ws: bool, st: bool, tm: bool| {
            (if ws { ws_w + 3 } else { 0 }) + (if st { steps_w + 3 } else { 0 }) + (if tm { time_w + 3 } else { 0 })
        };
        while inner < right(show_ws, show_steps, show_time) + 14 {
            if show_ws {
                show_ws = false;
            } else if show_steps {
                show_steps = false;
            } else if show_time {
                show_time = false;
            } else {
                break;
            }
        }
        let title_w = inner.saturating_sub(right(show_ws, show_steps, show_time)).max(4);

        for k in start..end {
            let m = metas[k];
            let selected = k == f.sel;
            let title = truncate_w(&m.title.replace(['\n', '\r'], " "), title_w);
            let mark = if selected { format!("{} ", p("❯", ACCENT).bold()) } else { "  ".to_string() };
            let title_s = pad_right(&title, title_w);
            let mut row = format!(
                "{}{}",
                mark,
                if selected { p(title_s, ACCENT).to_string() } else { p(title_s, TEXT).to_string() }
            );
            if show_ws {
                let ws = pad_left(&truncate_w(&m.workspace_name, ws_w), ws_w);
                row.push_str(&format!("   {}", p(ws, if selected { MUTED } else { TEXT })));
            }
            let num = |s: &str, w: usize| {
                let s = pad_left(s, w);
                if selected { p(s, ACCENT).italic().to_string() } else { p(s, TEXT).to_string() }
            };
            if show_steps {
                row.push_str(&format!("   {}", num(&steps[k], steps_w)));
            }
            if show_time {
                row.push_str(&format!("   {}", num(&times[k], time_w)));
            }
            lines.push(row);
        }
    }

    // Paginador (+ aviso de error si lo hay)
    let pager = if n == 0 { "[0 items]".to_string() } else { format!("[{}-{} of {} items]", start + 1, end, n) };
    lines.push(format!("  {}", p(pager, DIM)));
    if let Some(note) = f.note {
        lines.push(format!("  {}", p(truncate_w(note, width.saturating_sub(2)), ERR)));
    }
    lines.push(String::new());

    // Atajos
    let parts: Vec<(&str, &str)> = match f.mode {
        SessMode::Browse => vec![
            ("↑/↓", "Navigate"),
            ("←/→", "Page"),
            ("enter", "Select"),
            ("f2", "Rename"),
            ("f4", "Delete"),
            ("esc", "Go back / Clear search"),
        ],
        SessMode::Rename(_) => vec![("enter", "Save"), ("esc", "Cancel")],
        SessMode::Confirm => vec![("y", "Delete"), ("n/esc", "Cancel")],
    };
    lines.push(hint_line(&format!("{} ", p("Keyboard:", TEXT)), parts, width));
    lines.push(String::new());
    let status = truncate_w(f.status, width.saturating_sub(2));
    let pad = width.saturating_sub(status.width() + 1);
    lines.push(format!("{}{}", " ".repeat(pad), p(status, DIM)));
    lines
}

fn session_matches(m: &SessionMeta, q: &str) -> bool {
    q.is_empty()
        || m.title.to_lowercase().contains(q)
        || m.model.to_lowercase().contains(q)
        || m.workspace_name.to_lowercase().contains(q)
}

/// Selector interactivo de sesiones guardadas (inline, como `/model`).
/// Pestaña CLI = conversaciones de este directorio · All = todas.
/// `active_id` = conversación en curso (no se puede borrar). `status` = pie derecho.
pub fn pick_session(active_id: Option<&str>, status: &str) -> SessionPick {
    let Ok(_guard) = RawGuard::new() else { return SessionPick::Cancelled };

    let mut all = crate::session::list_meta();
    let mut tab = if all.is_empty() || all.iter().any(|m| crate::session::is_current_dir(&m.cwd)) { 0 } else { 1 };
    let (mut query, mut sel) = (String::new(), 0usize);
    let mut mode = SessMode::Browse;
    let mut note: Option<String> = None;
    let mut view = InlineView::new();
    let mut pending: Option<Event> = None;

    loop {
        let q = query.to_lowercase();
        let items: Vec<usize> = all
            .iter()
            .enumerate()
            .filter(|(_, m)| (tab == 1 || crate::session::is_current_dir(&m.cwd)) && session_matches(m, &q))
            .map(|(i, _)| i)
            .collect();
        if sel >= items.len() {
            sel = items.len().saturating_sub(1);
        }
        view.draw(&session_picker_lines(&SessFrame {
            all: &all,
            items: &items,
            sel,
            tab,
            query: &query,
            mode: &mode,
            note: note.as_deref(),
            status,
        }));

        let ev = match pending.take() {
            Some(e) => e,
            None => match event::read() {
                Ok(e) => e,
                Err(_) => {
                    view.erase();
                    return SessionPick::Cancelled;
                }
            },
        };
        let key = match ev {
            Event::Key(k) if k.kind != KeyEventKind::Release => k,
            Event::Resize(..) => {
                pending = coalesce_resize();
                view.on_resize();
                continue;
            }
            _ => continue,
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let typed = matches!(key.code, KeyCode::Char(_)) && ((!ctrl && !alt) || (ctrl && alt)); // AltGr
        note = None;

        match &mut mode {
            SessMode::Rename(text) => match key.code {
                KeyCode::Esc => mode = SessMode::Browse,
                KeyCode::Enter => {
                    let new = text.trim().to_string();
                    if let (false, Some(&i)) = (new.is_empty(), items.get(sel)) {
                        match crate::session::rename_session(&all[i].id, &new) {
                            Ok(()) => all[i].title = new,
                            Err(e) => note = Some(format!("No se pudo renombrar: {e}")),
                        }
                    }
                    mode = SessMode::Browse;
                }
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char('u') if ctrl && !alt => text.clear(),
                KeyCode::Char(c) if typed && !c.is_control() && text.chars().count() < 80 => text.push(c),
                _ => {}
            },

            SessMode::Confirm => {
                if matches!(key.code, KeyCode::Char('y') | KeyCode::Char('Y')) && !ctrl {
                    if let Some(&i) = items.get(sel) {
                        if Some(all[i].id.as_str()) == active_id {
                            note = Some("La conversación activa no se puede eliminar".into());
                        } else {
                            match crate::session::delete_by_id(&all[i].id) {
                                Ok(()) => {
                                    all.remove(i);
                                }
                                Err(e) => note = Some(format!("No se pudo eliminar: {e}")),
                            }
                        }
                    }
                }
                mode = SessMode::Browse; // cualquier otra tecla cancela
            }

            SessMode::Browse => {
                let n = items.len();
                let ps = sessions_page_size();
                match key.code {
                    KeyCode::Esc => {
                        if query.is_empty() {
                            view.erase();
                            return SessionPick::Cancelled;
                        }
                        query.clear();
                        sel = 0;
                    }
                    KeyCode::Char('c') if ctrl && !alt => {
                        view.erase();
                        return SessionPick::Cancelled;
                    }
                    KeyCode::Up if n > 0 => sel = (sel + n - 1) % n,
                    KeyCode::Down if n > 0 => sel = (sel + 1) % n,
                    KeyCode::Left | KeyCode::PageUp if n > 0 => {
                        let page = sel / ps;
                        if page > 0 {
                            sel = (page - 1) * ps + sel % ps;
                        }
                    }
                    KeyCode::Right | KeyCode::PageDown if n > 0 => {
                        let page = sel / ps;
                        if (page + 1) * ps < n {
                            sel = ((page + 1) * ps + sel % ps).min(n - 1);
                        }
                    }
                    KeyCode::Tab | KeyCode::BackTab => {
                        tab = 1 - tab;
                        sel = 0;
                    }
                    KeyCode::Enter => {
                        if let Some(&i) = items.get(sel) {
                            match crate::session::load_path(&all[i].path) {
                                Ok(rec) => {
                                    view.erase();
                                    return SessionPick::Selected(rec);
                                }
                                Err(e) => note = Some(format!("No se pudo abrir la conversación: {e}")),
                            }
                        }
                    }
                    KeyCode::F(2) => {
                        if let Some(&i) = items.get(sel) {
                            mode = SessMode::Rename(all[i].title.clone());
                        }
                    }
                    KeyCode::F(4) => {
                        if n > 0 {
                            mode = SessMode::Confirm;
                        }
                    }
                    KeyCode::Backspace => {
                        query.pop();
                        sel = 0;
                    }
                    KeyCode::Char('u') if ctrl && !alt => {
                        query.clear();
                        sel = 0;
                    }
                    KeyCode::Char(c) if typed && !c.is_control() => {
                        query.push(c);
                        sel = 0;
                    }
                    _ => {}
                }
            }
        }
    }
}
