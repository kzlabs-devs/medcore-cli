use crossterm::{
    cursor, execute, queue,
    style::{Color, ResetColor, StyledContent, Stylize},
    terminal,
};
use serde_json::Value;
use std::io::{stdout, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::sleep;

// ─────────────── Stealth Black & ENIG Gold Palette (truecolor) ───────────────
pub const ACCENT: Color = Color::Rgb { r: 212, g: 160, b: 52 };   // ENIG Gold
pub const GOLD_HI: Color = Color::Rgb { r: 247, g: 220, b: 136 };  // Bright ENIG Gold
pub const GOLD_DIM: Color = Color::Rgb { r: 108, g: 82, b: 28 };   // Trailing LED Gold
pub const LED_OFF: Color = Color::Rgb { r: 39, g: 39, b: 42 };     // Graphite Cell
pub const OK: Color = Color::Rgb { r: 74, g: 222, b: 128 };
pub const ERR: Color = Color::Rgb { r: 248, g: 113, b: 113 };
pub const TEXT: Color = Color::Rgb { r: 244, g: 244, b: 245 };
pub const MUTED: Color = Color::Rgb { r: 161, g: 161, b: 170 };
pub const DIM: Color = Color::Rgb { r: 113, g: 113, b: 122 };
pub const RULE: Color = Color::Rgb { r: 63, g: 52, b: 26 };      // Subtle Bronze Hairline

/// Helper: styled text (chainable with .bold())
pub fn p(s: impl Into<String>, color: Color) -> StyledContent<String> {
    s.into().with(color)
}

pub fn term_width() -> usize {
    terminal::size().map(|(w, _)| w as usize).unwrap_or(80).max(20)
}

fn truncate(s: &str, max: usize) -> String {
    let flat = s.replace('\r', "").replace('\t', "  ").replace('\n', " ↵ ");
    if flat.chars().count() <= max {
        flat
    } else {
        let mut t: String = flat.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

/// Enable ANSI/VT rendering cleanly
pub fn init() {
    let _ = execute!(stdout(), ResetColor);
}

// ─────────────── Kaze Labs Emblem (truecolor Unicode half-blocks) ─────────────
// 8x10 bitmap packed into 4 terminal rows with ▀ ▄ █:
//   'W' = matte white structural block (#F4F4F5)
//   'G' = ENIG gold precision via ring (#F7DC88 -> #D4A034)
const LOGO_GRID: [&str; 8] = [
    "WW...GGG",
    "WW...G.G",
    "WW...GGG",
    "WW.WW...",
    "WW.WW...",
    "WW...WWW",
    "WW...WWW",
    "WW...WWW",
];

fn pixel_color(cell: char, x: usize) -> Color {
    match cell {
        'G' => {
            if x <= 6 {
                GOLD_HI
            } else {
                ACCENT
            }
        }
        _ => TEXT,
    }
}

fn logo_lines() -> (Vec<String>, usize) {
    let w = LOGO_GRID[0].len();
    let lines = (0..4)
        .map(|row_pair| {
            let top: Vec<char> = LOGO_GRID[row_pair * 2].chars().collect();
            let bot: Vec<char> = LOGO_GRID[row_pair * 2 + 1].chars().collect();
            (0..w)
                .map(|x| {
                    let t = top[x] != '.';
                    let b = bot[x] != '.';
                    match (t, b) {
                        (true, true) => {
                            let c = pixel_color(top[x], x);
                            p("█", c).to_string()
                        }
                        (true, false) => p("▀", pixel_color(top[x], x)).to_string(),
                        (false, true) => p("▄", pixel_color(bot[x], x)).to_string(),
                        (false, false) => " ".to_string(),
                    }
                })
                .collect::<String>()
        })
        .collect();
    (lines, w)
}

/// Header: Kaze Labs half-block emblem on the left, MedCore-CLI metadata on the right
pub fn render_header(version: &str, model: &str) {
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let cwd = cwd.trim_start_matches(r"\\?\").to_string();

    let (logo, logo_w) = logo_lines();
    let room = term_width().saturating_sub(logo_w + 6);
    let info = [
        format!(
            "{} {}",
            p("MedCore-CLI", GOLD_HI).bold(),
            p(format!("v{}", version), DIM)
        ),
        p(truncate("Kaze Labs · Offline Biomedical AI", room), ACCENT).to_string(),
        p(truncate(&format!("Ollama local · {}", model), room), MUTED).to_string(),
        p(truncate(&cwd, room), DIM).to_string(),
    ];

    println!();
    for i in 0..4 {
        println!("  {}   {}", logo[i], info[i]);
    }
    println!();
}

// ─────────────── Epic-Inspired ENIG Gold Segmented LED Spinner ───────────────
pub struct Spinner {
    active: Arc<AtomicBool>,
    started: Instant,
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl Spinner {
    const SEGMENTS: usize = 16;

    pub fn start(message: &str) -> Self {
        let active = Arc::new(AtomicBool::new(true));
        let active_clone = active.clone();
        let msg = message.to_string();
        let started = Instant::now();

        let handle = tokio::spawn(async move {
            let mut head = 0usize;
            let mut writer = stdout();
            let _ = queue!(writer, cursor::Hide);
            let _ = writer.flush();

            while active_clone.load(Ordering::Relaxed) {
                let mut bar = String::new();
                for i in 0..Self::SEGMENTS {
                    let dist = head as isize - i as isize;
                    let color = if dist == 0 || dist == 1 {
                        GOLD_HI
                    } else if dist == 2 || dist == 3 {
                        ACCENT
                    } else if dist == 4 || dist == 5 {
                        GOLD_DIM
                    } else {
                        LED_OFF
                    };
                    bar.push_str(&p("▪", color).to_string());
                }

                let line = format!(
                    "  {}  {} {}",
                    bar,
                    p(msg.as_str(), MUTED),
                    p(format!("({}s)", started.elapsed().as_secs()), DIM)
                );
                let _ = queue!(
                    writer,
                    cursor::MoveToColumn(0),
                    terminal::Clear(terminal::ClearType::CurrentLine)
                );
                let _ = write!(writer, "{}", line);
                let _ = writer.flush();

                head = (head + 1) % (Self::SEGMENTS + 6);
                sleep(Duration::from_millis(65)).await;
            }

            let _ = queue!(
                writer,
                cursor::MoveToColumn(0),
                terminal::Clear(terminal::ClearType::CurrentLine),
                cursor::Show
            );
            let _ = writer.flush();
        });

        Self {
            active,
            started,
            handle: Some(handle),
        }
    }

    pub async fn stop(mut self) -> Duration {
        self.active.store(false, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.await;
        }
        self.started.elapsed()
    }
}

// ───────────────────────── Status & Messages ─────────────────────────
pub fn render_thought(elapsed: Duration) {
    if elapsed.as_secs() >= 1 {
        println!(
            "{}",
            p(format!("▸ Thought for {}s", elapsed.as_secs()), DIM)
        );
    }
}

pub fn clear_screen() {
    let _ = execute!(
        stdout(),
        terminal::Clear(terminal::ClearType::All),
        terminal::Clear(terminal::ClearType::Purge),
        cursor::MoveTo(0, 0)
    );
}

pub fn render_soon(name: &str) {
    println!(
        "{} {} {}",
        p("●", ACCENT),
        p(name, TEXT).bold(),
        p("· Coming soon", MUTED)
    );
}

pub fn render_info(msg: &str) {
    println!("{} {}", p("●", OK), p(msg, MUTED));
}

pub fn render_identity(name: &str) {
    println!("{} Profile: {}", p("◆", ACCENT), p(name, TEXT).bold());
}

pub fn render_connection(is_connected: bool, name: &str, host: &str) {
    if is_connected {
        println!("{} Connected to {}", p("●", OK), p(name, TEXT).bold());
    } else {
        println!(
            "{} Offline · {} unavailable at {} (start Ollama)",
            p("●", ERR),
            p(name, ERR).bold(),
            p(host, DIM)
        );
    }
}

pub fn render_error(msg: &str) {
    println!("{} {}", p("●", ERR), p(msg, ERR));
}

pub fn render_assistant(text: &str) {
    let lines = crate::md::render(text.trim(), term_width().saturating_sub(3));
    println!();
    let mut first = true;
    for l in lines {
        let bullet = if first && !l.is_empty() {
            first = false;
            p("●", GOLD_HI).to_string()
        } else {
            " ".to_string()
        };
        println!("{} {}", bullet, l);
    }
    println!();
}

// ───────────────────────── Tool Output ─────────────────────────
fn summarize_args(params: &Value, max: usize) -> String {
    let s = match params.as_object() {
        Some(o) => o
            .iter()
            .map(|(k, v)| {
                let val = v
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| v.to_string());
                format!("{}: {}", k, truncate(&val, 50))
            })
            .collect::<Vec<_>>()
            .join(", "),
        None => params.to_string(),
    };
    truncate(&s, max)
}

pub fn render_tool_call(name: &str, params: &Value) {
    let max = term_width().saturating_sub(name.chars().count() + 8);
    println!(
        "\n{} {}{}",
        p("●", ACCENT),
        p(name, TEXT).bold(),
        p(format!("({})", summarize_args(params, max)), MUTED)
    );
}

pub fn render_tool_result(success: bool, output: &str) {
    let width = term_width().saturating_sub(8);
    let lines: Vec<&str> = output.trim().lines().collect();
    let first = lines
        .first()
        .copied()
        .unwrap_or(if success { "OK" } else { "Failed" });

    if success {
        println!("  {} {}", p("└", DIM), p(truncate(first, width), TEXT));
    } else {
        println!(
            "  {} {} {}",
            p("└", ERR),
            p("✖", ERR).bold(),
            p(truncate(first, width), ERR)
        );
    }

    let (color, max_extra) = if success { (DIM, 5) } else { (ERR, 4) };
    for l in lines.iter().skip(1).take(max_extra) {
        println!("    {}", p(truncate(l, width), color));
    }
    if lines.len() > 1 + max_extra {
        println!(
            "    {}",
            p(format!("… +{} lines", lines.len() - 1 - max_extra), DIM)
        );
    }
    println!();
}

// ───────────────────────── History Replay ─────────────────────────
pub fn render_user(text: &str) {
    let width = term_width();
    let rule = p("─".repeat(width), RULE).to_string();
    println!("{}", rule);
    for (i, line) in text.lines().enumerate() {
        let prefix = if i == 0 {
            format!("{} ", p(">", ACCENT).bold())
        } else {
            "  ".to_string()
        };
        println!("{}{}", prefix, p(line, TEXT));
    }
}

pub fn replay_history(history: &[Value]) {
    for msg in history {
        let role = msg.get("role").and_then(|r| r.as_str()).unwrap_or("");
        match role {
            "user" => {
                if let Some(content) = msg.get("content").and_then(|c| c.as_str()) {
                    render_user(content);
                }
            }
            "assistant" => {
                if let Some(tool_calls) = msg.get("tool_calls").and_then(|tc| tc.as_array()) {
                    for tc in tool_calls {
                        if let Some(func) = tc.get("function") {
                            let name = func.get("name").and_then(|n| n.as_str()).unwrap_or("tool");
                            let args = if let Some(args_str) = func.get("arguments").and_then(|a| a.as_str()) {
                                serde_json::from_str::<Value>(args_str).unwrap_or(Value::String(args_str.to_string()))
                            } else {
                                func.get("arguments").cloned().unwrap_or(Value::Null)
                            };
                            render_tool_call(name, &args);
                        }
                    }
                }
                if let Some(content) = msg.get("content").and_then(|c| c.as_str()) {
                    if !content.trim().is_empty() {
                        render_assistant(content);
                    }
                }
            }
            "tool" => {
                if let Some(content) = msg.get("content").and_then(|c| c.as_str()) {
                    let success = !content.starts_with("Error") && !content.starts_with("Failed");
                    render_tool_result(success, content);
                }
            }
            _ => {}
        }
    }
}
