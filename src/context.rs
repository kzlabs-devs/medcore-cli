//! Medición del contexto y panel visual de `/context`.
//!
//! Los tokens se ESTIMAN a partir del texto del historial (no hace falta
//! tokenizador). Si `ollama.rs` guarda `prompt_eval_count` de la última
//! respuesta, se puede mostrar ese valor exacto en lugar de la estimación.

use crate::ui::{p, ACCENT, DIM, MUTED, TEXT};
use crossterm::style::{Color, Stylize};
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

/// Caracteres por token (aprox. para texto en español con algo de código)
const CHARS_PER_TOKEN: f32 = 3.5;
/// Coste fijo por mensaje (rol, delimitadores)
const MSG_OVERHEAD: usize = 4;
/// Ventana por defecto si no se define KZ_NUM_CTX (debe coincidir con `num_ctx` de Ollama)
const DEFAULT_WINDOW: usize = 16_384;

const C_USER: Color = Color::Rgb { r: 56, g: 189, b: 248 };
const C_AGENT: Color = Color::Rgb { r: 250, g: 204, b: 21 };
const C_TOOL: Color = Color::Rgb { r: 217, g: 119, b: 6 };
const C_SYSTEM: Color = Color::Rgb { r: 148, g: 163, b: 184 };

#[derive(Default, Debug)]
pub struct Usage {
    pub system: usize,
    pub user: usize,
    pub agent: usize,
    pub tool: usize,
}

impl Usage {
    pub fn total(&self) -> usize {
        self.system + self.user + self.agent + self.tool
    }
}

pub fn estimate_tokens(s: &str) -> usize {
    (s.chars().count() as f32 / CHARS_PER_TOKEN).ceil() as usize
}

/// Ventana de contexto: variable de entorno KZ_NUM_CTX o 16 384
pub fn window() -> usize {
    std::env::var("KZ_NUM_CTX")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_WINDOW)
}

/// Reparte el historial (mensajes estilo Ollama) por categoría
pub fn measure(history: &[Value]) -> Usage {
    let mut u = Usage::default();
    for m in history {
        let role = m.get("role").and_then(Value::as_str).unwrap_or("");
        let content = m.get("content").and_then(Value::as_str).unwrap_or("");
        let base = estimate_tokens(content) + MSG_OVERHEAD;
        match role {
            "system" => u.system += base,
            "user" => u.user += base,
            "tool" => u.tool += base,
            _ => {
                u.agent += base;
                if let Some(tc) = m.get("tool_calls") {
                    u.tool += estimate_tokens(&tc.to_string());
                }
            }
        }
    }
    u
}

pub fn fmt_tokens(n: usize) -> String {
    if n < 1_000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

/// La ventana suele ser potencia de 2 (16 384 -> "16k"); el resto como tokens normales
fn fmt_window(n: usize) -> String {
    if n >= 1024 && n % 1024 == 0 {
        format!("{}k", n / 1024)
    } else {
        fmt_tokens(n)
    }
}

fn pct(n: usize, cap: usize) -> String {
    format!("{:.1}%", n as f64 * 100.0 / cap as f64)
}

fn clip(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for ch in s.chars() {
        let c = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + c + 1 > max {
            break;
        }
        out.push(ch);
        w += c;
    }
    out.push('…');
    out
}

/// Ancho reservado para la columna derecha (desglose)
const RIGHT_W: usize = 46;
const GAP: usize = 4;
const GRID_ROWS: usize = 10;

/// Líneas ya pintadas del panel `/context`, ajustadas a `width` columnas
pub fn panel(model: &str, u: &Usage, window: usize, width: usize) -> Vec<String> {
    let used = u.total();
    let cap = window.max(used).max(1);
    let free = window.saturating_sub(used);

    // ── cuadrícula ──
    let side = width >= 19 + GAP + RIGHT_W;
    let cols = if side {
        ((width - GAP - RIGHT_W + 1) / 2).clamp(10, 20)
    } else {
        ((width + 1) / 2).clamp(5, 20)
    };
    let total = GRID_ROWS * cols;

    let cats = [
        (u.system, '▣', C_SYSTEM),
        (u.user, '◎', C_USER),
        (u.agent, '◎', C_AGENT),
        (u.tool, '◎', C_TOOL),
    ];
    let mut cells: Vec<(char, Color)> = Vec::with_capacity(total);
    for (tokens, glyph, color) in cats {
        let mut n = (tokens as f64 / cap as f64 * total as f64).round() as usize;
        if tokens > 0 && n == 0 {
            n = 1; // todo lo que existe se ve, aunque sea 1 celda
        }
        n = n.min(total - cells.len());
        cells.extend(std::iter::repeat((glyph, color)).take(n));
    }
    while cells.len() < total {
        cells.push(('□', DIM));
    }
    let grid_w = cols * 2 - 1;
    let grid: Vec<String> = cells
        .chunks(cols)
        .map(|row| {
            row.iter()
                .map(|(g, c)| p(g.to_string(), *c).to_string())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();

    // ── desglose ──
    let right_room = if side { RIGHT_W } else { width.saturating_sub(2) };
    let head = clip(
        &format!("{} · {} / {} tokens ({})", model, fmt_tokens(used), fmt_window(window), pct(used, cap)),
        right_room,
    );
    let mut right: Vec<String> = vec![
        p(head, TEXT).bold().to_string(),
        p("Estimated · updates next turn", DIM).to_string(),
    ];
    let legend = [
        ("User messages", u.user, '◎', C_USER),
        ("Agent responses", u.agent, '◎', C_AGENT),
        ("Tool calls", u.tool, '◎', C_TOOL),
        ("System prompt", u.system, '▣', C_SYSTEM),
    ];
    for (label, tokens, glyph, color) in legend {
        let text = clip(
            &format!("{}: {} tokens ({})", label, fmt_tokens(tokens), pct(tokens, cap)),
            right_room.saturating_sub(2),
        );
        right.push(format!("{} {}", p(glyph.to_string(), color), p(text, MUTED)));
    }
    let text = clip(
        &format!("Free space: {} ({})", fmt_tokens(free), pct(free, cap)),
        right_room.saturating_sub(2),
    );
    right.push(format!("{} {}", p("□", DIM), p(text, MUTED)));

    // ── composición ──
    let mut lines = vec![format!("{} {}", p("└", DIM), p("Context Usage", MUTED).bold())];
    if side {
        for i in 0..GRID_ROWS.max(right.len()) {
            let g = grid.get(i).cloned().unwrap_or_else(|| " ".repeat(grid_w));
            match right.get(i) {
                Some(r) => lines.push(format!("{}{}{}", g, " ".repeat(GAP), r)),
                None => lines.push(g),
            }
        }
    } else {
        lines.extend(grid);
        lines.push(String::new());
        lines.extend(right);
    }
    lines.push(String::new());
    lines.push(format!(
        "{} {}",
        p("Related:", DIM),
        p("/clear · /compact · /model", ACCENT)
    ));
    lines
}
