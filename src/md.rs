//! Markdown -> líneas ANSI (truecolor), usando la paleta de `ui.rs`.
//!
//! Parser: pulldown-cmark. Resaltado de código: syntect (regex-fancy, sin
//! dependencias en C, compila limpio en Windows) con un tema propio.
//! Uso: `md::render(texto, ancho) -> Vec<String>` (cada String es una línea).

use crate::ui::{ACCENT, DIM, ERR, MUTED, OK, RULE, TEXT};
use crossterm::style::Color;
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};
use std::str::FromStr;
use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::{
    Color as SynColor, FontStyle, ScopeSelectors, StyleModifier, Theme, ThemeItem, ThemeSettings,
};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

// ───────────────────────── Ajustes visuales ─────────────────────────
const PILL_BG: Color = Color::Rgb { r: 30, g: 41, b: 59 }; // fondo de `inline code`
const PILL_FG: Color = Color::Rgb { r: 125, g: 211, b: 252 };
const VIOLET: Color = Color::Rgb { r: 167, g: 139, b: 250 };
const AMBER: Color = Color::Rgb { r: 251, g: 191, b: 36 };
/// Mostrar el nombre del lenguaje sobre cada bloque de código
const SHOW_LANG_LABEL: bool = false;

// ───────────────────────── Estilos y ANSI ─────────────────────────
fn rgb(c: Color) -> (u8, u8, u8) {
    match c {
        Color::Rgb { r, g, b } => (r, g, b),
        _ => (200, 200, 200),
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Style {
    fg: Color,
    bg: Option<Color>,
    bold: bool,
    italic: bool,
    strike: bool,
    underline: bool,
}

impl Style {
    fn new(fg: Color) -> Self {
        Style { fg, bg: None, bold: false, italic: false, strike: false, underline: false }
    }
}

fn paint(text: &str, st: &Style) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut s = String::from("\x1b[0");
    if st.bold {
        s.push_str(";1");
    }
    if st.italic {
        s.push_str(";3");
    }
    if st.underline {
        s.push_str(";4");
    }
    if st.strike {
        s.push_str(";9");
    }
    let (r, g, b) = rgb(st.fg);
    s.push_str(&format!(";38;2;{r};{g};{b}"));
    if let Some(bg) = st.bg {
        let (r, g, b) = rgb(bg);
        s.push_str(&format!(";48;2;{r};{g};{b}"));
    }
    s.push('m');
    s.push_str(text);
    s.push_str("\x1b[0m");
    s
}

// ───────────────────────── Syntect ─────────────────────────
fn syntaxes() -> &'static SyntaxSet {
    static S: OnceLock<SyntaxSet> = OnceLock::new();
    S.get_or_init(SyntaxSet::load_defaults_newlines)
}

/// Tema propio: mismos colores que la paleta de la CLI
fn theme() -> &'static Theme {
    static T: OnceLock<Theme> = OnceLock::new();
    T.get_or_init(|| {
        let c = |r: u8, g: u8, b: u8| SynColor { r, g, b, a: 255 };
        let rule = |sel: &str, col: SynColor, fs: Option<FontStyle>| ThemeItem {
            scope: ScopeSelectors::from_str(sel).expect("selector válido"),
            style: StyleModifier { foreground: Some(col), background: None, font_style: fs },
        };
        Theme {
            settings: ThemeSettings { foreground: Some(c(209, 213, 219)), ..Default::default() },
            scopes: vec![
                rule("punctuation, keyword.operator", c(148, 163, 184), None),
                rule("keyword, storage", c(74, 222, 128), None),
                rule("storage.type.primitive, support.type.primitive, entity.name.type.primitive", c(251, 146, 60), None),
                rule("entity.name.type, entity.name.struct, entity.name.enum, entity.name.trait, support.type, support.class", c(56, 189, 248), None),
                rule("entity.name.function, support.function, variable.function", c(96, 165, 250), None),
                rule("meta.annotation, variable.annotation, punctuation.definition.annotation", c(74, 222, 128), None),
                rule("constant.numeric, constant.language, constant.character, storage.modifier.lifetime", c(251, 146, 60), None),
                rule("string", c(45, 212, 191), None),
                rule("comment", c(100, 116, 139), Some(FontStyle::ITALIC)),
            ],
            ..Default::default()
        }
    })
}

// El grammar de syntect no etiqueta los nombres de tipo dentro de genéricos
// (HashMap<u32, String>) y `usize` comparte scope con `let`. Se corrige con una
// pasada ligera sobre el texto que quedó con el color por defecto.
const DEFAULT_FG: (u8, u8, u8) = (209, 213, 219);
const ORANGE: Color = Color::Rgb { r: 251, g: 146, b: 60 };
const TYPE_FG: Color = Color::Rgb { r: 56, g: 189, b: 248 };
const PRIMITIVES: [&str; 17] = [
    "usize", "isize", "u8", "u16", "u32", "u64", "u128", "i8", "i16", "i32", "i64", "i128", "f32",
    "f64", "bool", "char", "str",
];

/// Pinta en color de tipo los identificadores CamelCase (HashMap, String, WorkerPool)
fn paint_types(txt: &str, base: &Style) -> String {
    let mut out = String::new();
    let mut seg = String::new();
    let flush = |seg: &mut String, out: &mut String| {
        if seg.is_empty() {
            return;
        }
        let is_type = seg.starts_with(|c: char| c.is_ascii_uppercase())
            && seg.chars().any(|c| c.is_ascii_lowercase());
        if is_type {
            let mut t = *base;
            t.fg = TYPE_FG;
            out.push_str(&paint(seg, &t));
        } else {
            out.push_str(&paint(seg, base));
        }
        seg.clear();
    };
    let mut in_ident = false;
    for ch in txt.chars() {
        let id = ch.is_alphanumeric() || ch == '_';
        if id != in_ident {
            flush(&mut seg, &mut out);
            in_ident = id;
        }
        seg.push(ch);
    }
    flush(&mut seg, &mut out);
    out
}

fn highlight(code: &str, lang: &str) -> Vec<String> {
    let ss = syntaxes();
    let found = (!lang.is_empty()).then(|| ss.find_syntax_by_token(lang)).flatten();
    let typed = found.is_some(); // false => texto plano, sin retoques
    let syntax = found.unwrap_or_else(|| ss.find_syntax_plain_text());
    let mut h = HighlightLines::new(syntax, theme());
    let mut out = Vec::new();
    for raw in LinesWithEndings::from(code) {
        let line = raw.replace('\t', "    ");
        let ranges = match h.highlight_line(&line, ss) {
            Ok(r) => r,
            Err(_) => {
                out.push(line.trim_end().to_string());
                continue;
            }
        };
        let mut s = String::new();
        for (st, txt) in ranges {
            let txt = txt.trim_end_matches(['\n', '\r']);
            if txt.is_empty() {
                continue;
            }
            let fg = (st.foreground.r, st.foreground.g, st.foreground.b);
            let mut x = Style::new(Color::Rgb { r: fg.0, g: fg.1, b: fg.2 });
            x.bold = st.font_style.contains(FontStyle::BOLD);
            x.italic = st.font_style.contains(FontStyle::ITALIC);
            if typed && PRIMITIVES.contains(&txt) {
                x.fg = ORANGE;
                s.push_str(&paint(txt, &x));
            } else if typed && fg == DEFAULT_FG {
                s.push_str(&paint_types(txt, &x));
            } else {
                s.push_str(&paint(txt, &x));
            }
        }
        out.push(s);
    }
    out
}

// ───────────────────────── Renderizador ─────────────────────────
struct Tok {
    text: String,
    style: Style,
    space_before: bool,
    hard_break: bool,
}

enum Cont {
    Quote(Color),
    Item { marker: String, mw: usize, used: bool },
}

struct TableState {
    aligns: Vec<Alignment>,
    head: Vec<Vec<Tok>>,
    rows: Vec<Vec<Vec<Tok>>>,
    cur: Vec<Vec<Tok>>,
}

struct R {
    width: usize,
    out: Vec<String>,
    last_blank: bool,
    no_gap: bool,
    toks: Vec<Tok>,
    pending_space: bool,
    styles: Vec<Style>,
    containers: Vec<Cont>,
    quote_styled: Vec<bool>,
    lists: Vec<Option<u64>>,
    links: Vec<(String, String)>,
    code: Option<(String, String)>,
    table: Option<TableState>,
}

/// Une los tokens de una celda en una sola cadena con color y la recorta a `max`
fn inline(toks: &[Tok], max: usize, bold: bool) -> (String, usize) {
    let mut s = String::new();
    let mut w = 0usize;
    for (i, t) in toks.iter().enumerate() {
        if t.hard_break {
            continue;
        }
        let sp = usize::from(i > 0 && t.space_before);
        let tw = t.text.width();
        let mut st = t.style;
        st.bold |= bold;
        if w + sp + tw > max {
            let room = max.saturating_sub(w + sp);
            if room == 0 {
                break;
            }
            let mut cut = String::new();
            let mut cwid = 0usize;
            for ch in t.text.chars() {
                let cc = ch.width().unwrap_or(0);
                if cwid + cc > room.saturating_sub(1) {
                    break;
                }
                cut.push(ch);
                cwid += cc;
            }
            cut.push('…');
            if sp == 1 {
                s.push(' ');
            }
            s.push_str(&paint(&cut, &st));
            w += sp + cwid + 1;
            break;
        }
        if sp == 1 {
            s.push(' ');
        }
        s.push_str(&paint(&t.text, &st));
        w += sp + tw;
    }
    (s, w)
}

impl R {
    fn new(width: usize) -> Self {
        R {
            width,
            out: Vec::new(),
            last_blank: false,
            no_gap: false,
            toks: Vec::new(),
            pending_space: false,
            styles: vec![Style::new(TEXT)],
            containers: Vec::new(),
            quote_styled: Vec::new(),
            lists: Vec::new(),
            links: Vec::new(),
            code: None,
            table: None,
        }
    }

    fn cur(&self) -> Style {
        *self.styles.last().expect("pila de estilos nunca vacía")
    }

    /// Prefijo de la línea según los contenedores abiertos (barra de cita, viñetas, sangría)
    fn prefix(&mut self, consume: bool) -> (String, usize) {
        let mut s = String::new();
        let mut w = 0usize;
        for c in self.containers.iter_mut() {
            match c {
                Cont::Quote(col) => {
                    s.push_str(&paint("▌ ", &Style::new(*col)));
                    w += 2;
                }
                Cont::Item { marker, mw, used } => {
                    if consume && !*used {
                        s.push_str(marker);
                        *used = true;
                    } else {
                        s.push_str(&" ".repeat(*mw));
                    }
                    w += *mw;
                }
            }
        }
        (s, w)
    }

    fn emit_line(&mut self, content: String) {
        let (p, _) = self.prefix(true);
        self.out.push(format!("{p}{content}"));
        self.last_blank = false;
    }

    /// Línea en blanco entre bloques (nunca dos seguidas, nunca al inicio)
    fn gap(&mut self) {
        if self.no_gap {
            self.no_gap = false;
            return;
        }
        if self.out.is_empty() || self.last_blank {
            return;
        }
        let (p, _) = self.prefix(false);
        self.out.push(p);
        self.last_blank = true;
    }

    fn flush_block(&mut self) {
        if self.toks.is_empty() {
            return;
        }
        let toks = std::mem::take(&mut self.toks);
        self.pending_space = false;
        self.emit_wrapped(toks);
    }

    fn emit_wrapped(&mut self, toks: Vec<Tok>) {
        let (_, pw) = self.prefix(false);
        let avail = self.width.saturating_sub(pw).max(10);
        // Los tokens pegados (sin espacio entre ellos, p. ej. "`code`)." ) forman
        // un grupo que nunca se parte al envolver la línea.
        struct Group {
            text: String,
            w: usize,
            space_before: bool,
            hard_break: bool,
        }
        let mut groups: Vec<Group> = Vec::new();
        for t in toks {
            if t.hard_break {
                groups.push(Group { text: String::new(), w: 0, space_before: false, hard_break: true });
                continue;
            }
            let painted = paint(&t.text, &t.style);
            let w = t.text.width();
            match groups.last_mut() {
                Some(g) if !t.space_before && !g.hard_break => {
                    g.text.push_str(&painted);
                    g.w += w;
                }
                _ => groups.push(Group { text: painted, w, space_before: t.space_before, hard_break: false }),
            }
        }

        let mut line = String::new();
        let mut lw = 0usize;
        for g in groups {
            if g.hard_break {
                let l = std::mem::take(&mut line);
                self.emit_line(l);
                lw = 0;
                continue;
            }
            let mut sp = usize::from(lw > 0 && g.space_before);
            if lw > 0 && lw + sp + g.w > avail {
                let l = std::mem::take(&mut line);
                self.emit_line(l);
                lw = 0;
                sp = 0;
            }
            if sp == 1 {
                line.push(' ');
            }
            line.push_str(&g.text);
            lw += sp + g.w;
        }
        if lw > 0 {
            self.emit_line(line);
        }
    }

    // ── texto en línea ──
    fn text(&mut self, t: &str) {
        let st = self.cur();
        let starts = t.starts_with(char::is_whitespace);
        let ends = t.ends_with(char::is_whitespace);
        let mut any = false;
        for (i, w) in t.split_whitespace().enumerate() {
            if i > 0 || starts {
                self.pending_space = true;
            }
            self.toks.push(Tok {
                text: w.to_string(),
                style: st,
                space_before: self.pending_space,
                hard_break: false,
            });
            self.pending_space = false;
            any = true;
        }
        if any {
            self.pending_space = ends;
        } else if !t.is_empty() {
            self.pending_space = true;
        }
    }

    fn inline_code(&mut self, c: &str) {
        let mut s = Style::new(PILL_FG);
        s.bg = Some(PILL_BG);
        self.toks.push(Tok {
            text: format!(" {c} "),
            style: s,
            space_before: self.pending_space,
            hard_break: false,
        });
        self.pending_space = false;
    }

    // ── eventos ──
    fn event(&mut self, ev: Event) {
        match ev {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => {
                if let Some((_, buf)) = self.code.as_mut() {
                    buf.push_str(&t);
                } else {
                    if let Some(l) = self.links.last_mut() {
                        l.1.push_str(&t);
                    }
                    self.text(&t);
                }
            }
            Event::Code(c) => self.inline_code(&c),
            Event::SoftBreak => self.pending_space = true,
            Event::HardBreak => self.toks.push(Tok {
                text: String::new(),
                style: self.cur(),
                space_before: false,
                hard_break: true,
            }),
            Event::Html(h) | Event::InlineHtml(h) => self.text(&h),
            Event::Rule => {
                self.flush_block();
                self.gap();
                let (_, pw) = self.prefix(false);
                let w = self.width.saturating_sub(pw).min(40);
                self.emit_line(paint(&"─".repeat(w), &Style::new(RULE)));
            }
            Event::TaskListMarker(done) => {
                if let Some(Cont::Item { marker, mw, .. }) = self.containers.last_mut() {
                    let (g, col) = if done { ("[x] ", OK) } else { ("[ ] ", MUTED) };
                    *marker = paint(g, &Style::new(col));
                    *mw = 4;
                }
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => {
                self.flush_block();
                let first_in_item =
                    matches!(self.containers.last(), Some(Cont::Item { used: false, .. }));
                if !first_in_item {
                    self.gap();
                }
            }
            Tag::Heading { level, .. } => {
                self.flush_block();
                self.gap();
                let col = match level {
                    HeadingLevel::H1 | HeadingLevel::H2 => ACCENT,
                    HeadingLevel::H3 => TEXT,
                    _ => MUTED,
                };
                let mut s = Style::new(col);
                s.bold = true;
                self.styles.push(s);
            }
            Tag::BlockQuote(kind) => {
                self.flush_block();
                self.gap();
                let (col, label) = match kind {
                    Some(BlockQuoteKind::Note) => (ACCENT, Some("Note")),
                    Some(BlockQuoteKind::Tip) => (OK, Some("Tip")),
                    Some(BlockQuoteKind::Important) => (VIOLET, Some("Important")),
                    Some(BlockQuoteKind::Warning) => (AMBER, Some("Warning")),
                    Some(BlockQuoteKind::Caution) => (ERR, Some("Caution")),
                    None => (DIM, None),
                };
                self.containers.push(Cont::Quote(col));
                if let Some(l) = label {
                    let mut s = Style::new(col);
                    s.bold = true;
                    self.emit_line(paint(l, &s));
                    self.no_gap = true;
                    self.quote_styled.push(false);
                } else {
                    let mut s = Style::new(MUTED);
                    s.italic = true;
                    self.styles.push(s);
                    self.quote_styled.push(true);
                }
            }
            Tag::CodeBlock(kind) => {
                self.flush_block();
                self.gap();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split(|c: char| c == ' ' || c == ',' || c == '{')
                        .next()
                        .unwrap_or("")
                        .to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((lang, String::new()));
            }
            Tag::List(start) => {
                self.flush_block();
                if self.lists.is_empty() {
                    self.gap();
                }
                self.lists.push(start);
            }
            Tag::Item => {
                let depth = self.lists.len();
                let muted = Style::new(MUTED);
                let (marker, mw) = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{n}. ");
                        *n += 1;
                        let w = m.width();
                        (paint(&m, &muted), w)
                    }
                    _ => {
                        let b = match depth {
                            0 | 1 => "• ",
                            2 => "◦ ",
                            _ => "▪ ",
                        };
                        (paint(b, &muted), 2)
                    }
                };
                self.containers.push(Cont::Item { marker, mw, used: false });
            }
            Tag::Emphasis => {
                let mut s = self.cur();
                s.italic = true;
                self.styles.push(s);
            }
            Tag::Strong => {
                let mut s = self.cur();
                s.bold = true;
                self.styles.push(s);
            }
            Tag::Strikethrough => {
                let mut s = self.cur();
                s.strike = true;
                self.styles.push(s);
            }
            Tag::Link { dest_url, .. } => {
                let mut s = Style::new(ACCENT);
                s.underline = true;
                self.styles.push(s);
                self.links.push((dest_url.to_string(), String::new()));
            }
            Tag::Image { .. } => {
                let mut s = Style::new(MUTED);
                s.italic = true;
                self.styles.push(s);
                self.text("[imagen:");
            }
            Tag::Table(aligns) => {
                self.flush_block();
                self.table = Some(TableState {
                    aligns,
                    head: Vec::new(),
                    rows: Vec::new(),
                    cur: Vec::new(),
                });
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush_block(),
            TagEnd::Heading(level) => {
                self.flush_block();
                self.styles.pop();
                if level == HeadingLevel::H1 {
                    let (_, pw) = self.prefix(false);
                    let w = self.width.saturating_sub(pw).min(60);
                    self.emit_line(paint(&"─".repeat(w), &Style::new(RULE)));
                }
            }
            TagEnd::BlockQuote(_) => {
                self.flush_block();
                self.containers.pop();
                if self.quote_styled.pop() == Some(true) {
                    self.styles.pop();
                }
            }
            TagEnd::CodeBlock => self.finish_code(),
            TagEnd::List(_) => {
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush_block();
                self.containers.pop();
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link => {
                self.styles.pop();
                if let Some((url, text)) = self.links.pop() {
                    if !url.is_empty() && url != text {
                        self.toks.push(Tok {
                            text: format!("({url})"),
                            style: Style::new(DIM),
                            space_before: true,
                            hard_break: false,
                        });
                        self.pending_space = false;
                    }
                }
            }
            TagEnd::Image => {
                self.text("]");
                self.styles.pop();
            }
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.toks);
                self.pending_space = false;
                if let Some(t) = self.table.as_mut() {
                    t.cur.push(cell);
                }
            }
            TagEnd::TableHead => {
                if let Some(t) = self.table.as_mut() {
                    t.head = std::mem::take(&mut t.cur);
                }
            }
            TagEnd::TableRow => {
                if let Some(t) = self.table.as_mut() {
                    let row = std::mem::take(&mut t.cur);
                    t.rows.push(row);
                }
            }
            TagEnd::Table => self.finish_table(),
            _ => {}
        }
    }

    fn finish_code(&mut self) {
        if let Some((lang, code)) = self.code.take() {
            if SHOW_LANG_LABEL && !lang.is_empty() {
                let mut s = Style::new(DIM);
                s.italic = true;
                self.emit_line(format!("  {}", paint(&lang, &s)));
            }
            for l in highlight(&code, &lang) {
                self.emit_line(format!("  {l}"));
            }
        }
    }

    fn finish_table(&mut self) {
        let Some(t) = self.table.take() else { return };
        let has_head = !t.head.is_empty();
        let mut all: Vec<&Vec<Vec<Tok>>> = Vec::new();
        if has_head {
            all.push(&t.head);
        }
        for r in &t.rows {
            all.push(r);
        }
        let ncols = all.iter().map(|r| r.len()).max().unwrap_or(0).max(t.aligns.len());
        if ncols == 0 {
            return;
        }
        let (_, pw) = self.prefix(false);
        let avail = self.width.saturating_sub(pw);

        let mut cw = vec![3usize; ncols];
        for (ri, row) in all.iter().enumerate() {
            for (i, c) in row.iter().enumerate() {
                cw[i] = cw[i].max(inline(c, usize::MAX, has_head && ri == 0).1);
            }
        }
        // Si no cabe, se acortan las columnas más anchas
        while cw.iter().sum::<usize>() + 3 * (ncols - 1) > avail {
            let (i, w) = cw.iter().copied().enumerate().max_by_key(|(_, w)| *w).unwrap();
            if w <= 6 {
                break;
            }
            cw[i] -= 1;
        }

        self.gap();
        let bar = paint(" │ ", &Style::new(DIM));
        for (ri, row) in all.iter().enumerate() {
            let head = has_head && ri == 0;
            let mut cells = Vec::with_capacity(ncols);
            for i in 0..ncols {
                let (s, w) = match row.get(i) {
                    Some(c) => inline(c, cw[i], head),
                    None => (String::new(), 0),
                };
                let pad = cw[i].saturating_sub(w);
                let al = t.aligns.get(i).copied().unwrap_or(Alignment::None);
                let (l, r) = match al {
                    Alignment::Right => (pad, 0),
                    Alignment::Center => (pad / 2, pad - pad / 2),
                    _ => (0, pad),
                };
                cells.push(format!("{}{}{}", " ".repeat(l), s, " ".repeat(r)));
            }
            self.emit_line(cells.join(&bar));
            if head {
                let line = cw.iter().map(|w| "─".repeat(*w)).collect::<Vec<_>>().join("─┼─");
                self.emit_line(paint(&line, &Style::new(DIM)));
            }
        }
    }
}

/// Carga gramáticas y tema en un hilo aparte. Llamar una vez al arrancar:
/// así el primer bloque de código no paga el coste de carga (~0,3 s en debug).
pub fn warmup() {
    std::thread::spawn(|| {
        let _ = syntaxes();
        let _ = theme();
    });
}

/// Convierte Markdown en líneas con códigos ANSI, ajustadas a `width` columnas.
pub fn render(md: &str, width: usize) -> Vec<String> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_GFM); // > [!NOTE], > [!WARNING], ...

    let mut r = R::new(width.max(20));
    for ev in Parser::new_ext(md, opts) {
        r.event(ev);
    }
    r.flush_block();
    if r.last_blank {
        r.out.pop();
    }
    r.out
}
