//! Respaldo para modelos pequeños que NO emiten tool calls nativos y escriben
//! la llamada como JSON dentro de `content`:
//!
//!   {"name": "run_python", "arguments": {"script_path": "benchmark.py"}}
//!
//! Acepta: JSON crudo, bloques ```json, etiquetas <tool_call>…</tool_call>,
//! varias llamadas seguidas, `parameters`/`args`/`input` en vez de `arguments`,
//! `arguments` como string JSON, el envoltorio {"tool_calls":[…]} / {"function":{…}},
//! y JSON "sucio" típico (rutas de Windows sin escapar, saltos de línea reales
//! dentro de strings).
//!
//! Para no ejecutar por error un JSON de ejemplo dentro de una explicación,
//! solo se acepta si el texto que queda fuera de los JSON es corto.

use serde_json::{json, Map, Value};

pub struct Extracted {
    /// (nombre, argumentos) en el orden en que aparecen
    pub calls: Vec<(String, Value)>,
    /// Texto restante (sin fences ni etiquetas); suele estar vacío
    pub prose: String,
}

/// Máximo de prosa fuera del JSON para considerar que el mensaje ES una llamada
const MAX_PROSE: usize = 300;
const MAX_SCAN: usize = 200_000;
/// Claves permitidas en un objeto de llamada (cualquier otra => no es una llamada)
const CALL_KEYS: [&str; 7] = ["name", "arguments", "parameters", "args", "input", "id", "type"];

pub fn extract(content: &str) -> Option<Extracted> {
    if !content.contains('{') || content.len() > MAX_SCAN {
        return None;
    }
    let mut calls = Vec::new();
    let mut used: Vec<(usize, usize)> = Vec::new();
    for (s, e) in json_spans(content) {
        let Some(v) = parse_lenient(&content[s..e]) else { continue };
        let before = calls.len();
        collect_calls(&v, &mut calls);
        if calls.len() > before {
            used.push((s, e));
        }
    }
    if calls.is_empty() {
        return None;
    }

    let mut rest = String::new();
    let mut last = 0;
    for (s, e) in &used {
        rest.push_str(&content[last..*s]);
        rest.push('\n');
        last = *e;
    }
    rest.push_str(&content[last..]);
    let prose = clean_prose(&rest);
    if prose.chars().count() > MAX_PROSE {
        return None;
    }
    Some(Extracted { calls, prose })
}

/// Rangos [inicio, fin) de los valores `{…}` / `[…]` balanceados de primer nivel
fn json_spans(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'{' || b[i] == b'[' {
            if let Some(end) = balanced_end(b, i) {
                spans.push((i, end));
                i = end;
                continue;
            }
        }
        i += 1;
    }
    spans
}

fn balanced_end(b: &[u8], start: usize) -> Option<usize> {
    let (mut depth, mut in_str, mut esc) = (0i32, false, false);
    for (k, &c) in b.iter().enumerate().skip(start) {
        if in_str {
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == b'"' {
                in_str = false;
            }
            continue;
        }
        match c {
            b'"' => in_str = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(k + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_lenient(raw: &str) -> Option<Value> {
    serde_json::from_str(raw)
        .ok()
        .or_else(|| serde_json::from_str(&repair(raw)).ok())
}

/// Arregla lo más común: barras sueltas (C:\ruta\x), saltos de línea y tabs reales dentro de strings
fn repair(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    let mut in_str = false;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if !in_str {
            out.push(c);
            if c == '"' {
                in_str = true;
            }
            continue;
        }
        match c {
            '"' => {
                in_str = false;
                out.push(c);
            }
            '\\' => match chars.peek().copied() {
                Some(n) if matches!(n, '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') => {
                    out.push('\\');
                    out.push(n);
                    chars.next();
                }
                Some('u') => {
                    let mut look = chars.clone();
                    look.next();
                    let ok = (0..4).all(|_| look.next().map_or(false, |h| h.is_ascii_hexdigit()));
                    if ok {
                        out.push('\\');
                    } else {
                        out.push_str("\\\\");
                    }
                }
                _ => out.push_str("\\\\"),
            },
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

fn collect_calls(v: &Value, out: &mut Vec<(String, Value)>) {
    match v {
        Value::Array(a) => {
            for x in a {
                collect_calls(x, out);
            }
        }
        Value::Object(o) => {
            if let Some(tc) = o.get("tool_calls").and_then(Value::as_array) {
                for x in tc {
                    collect_calls(x, out);
                }
                return;
            }
            // {"type":"function","function":{"name":…,"arguments":…}}
            if let Some(f) = o.get("function").filter(|f| f.is_object()) {
                if o.keys().all(|k| matches!(k.as_str(), "type" | "function" | "id" | "index")) {
                    collect_calls(f, out);
                    return;
                }
            }
            if let Some(c) = as_call(o) {
                out.push(c);
            }
        }
        _ => {}
    }
}

fn as_call(o: &Map<String, Value>) -> Option<(String, Value)> {
    if o.keys().any(|k| !CALL_KEYS.contains(&k.as_str())) {
        return None;
    }
    let name = o.get("name")?.as_str()?.trim();
    if !valid_name(name) {
        return None;
    }
    let raw = ["arguments", "parameters", "args", "input"].iter().find_map(|k| o.get(*k))?;
    let args = match raw {
        Value::Object(_) => raw.clone(),
        Value::Null => json!({}),
        Value::String(s) if s.trim().is_empty() => json!({}),
        Value::String(s) => {
            let v = parse_lenient(s)?;
            if !v.is_object() {
                return None;
            }
            v
        }
        _ => return None,
    };
    Some((name.to_string(), args))
}

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.chars().next().map_or(false, |c| c.is_ascii_alphabetic() || c == '_')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
}

fn clean_prose(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && !l.starts_with("```")
                && !matches!(*l, "<tool_call>" | "</tool_call>" | "<|python_tag|>")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(s: &str) -> (String, Value) {
        let x = extract(s).expect("debería detectar una llamada");
        assert_eq!(x.calls.len(), 1, "{s}");
        x.calls.into_iter().next().unwrap()
    }

    #[test]
    fn json_crudo_del_caso_real() {
        let (n, a) = one(r#"{"name": "run_python", "arguments": {"script_path": "benchmark_hardware.py"}}"#);
        assert_eq!(n, "run_python");
        assert_eq!(a["script_path"], "benchmark_hardware.py");
    }

    #[test]
    fn bloque_markdown_json() {
        let (n, a) = one("```json\n{\"name\":\"read_file\",\"arguments\":{\"path\":\"a.txt\"}}\n```");
        assert_eq!((n.as_str(), a["path"].as_str()), ("read_file", Some("a.txt")));
    }

    #[test]
    fn prosa_corta_antes_y_despues() {
        let x = extract("Voy a leerlo:\n```json\n{\"name\":\"read_file\",\"arguments\":{\"path\":\"a\"}}\n```\nUn momento.").unwrap();
        assert_eq!(x.calls.len(), 1);
        assert_eq!(x.prose, "Voy a leerlo:\nUn momento.");
    }

    #[test]
    fn varias_llamadas_seguidas() {
        let x = extract("{\"name\":\"a\",\"arguments\":{}}\n{\"name\":\"b\",\"arguments\":{\"x\":1}}").unwrap();
        let names: Vec<_> = x.calls.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
    }

    #[test]
    fn parameters_en_vez_de_arguments_y_etiquetas() {
        let (n, a) = one("<tool_call>\n{\"name\":\"grep_search\",\"parameters\":{\"query\":\"fn main\"}}\n</tool_call>");
        assert_eq!((n.as_str(), a["query"].as_str()), ("grep_search", Some("fn main")));
    }

    #[test]
    fn arguments_como_string_json() {
        let (_, a) = one(r#"{"name":"run_command","arguments":"{\"command\":\"dir\"}"}"#);
        assert_eq!(a["command"], "dir");
    }

    #[test]
    fn envoltorios_tool_calls_y_function() {
        let (n, _) = one(r#"{"tool_calls":[{"type":"function","function":{"name":"x","arguments":{}}}]}"#);
        assert_eq!(n, "x");
        let (n, _) = one(r#"[{"name":"y","arguments":{"a":1}}]"#);
        assert_eq!(n, "y");
    }

    #[test]
    fn ruta_windows_sin_escapar() {
        let (_, a) = one(r#"{"name":"read_file","arguments":{"path":"H:\_IA\proyecto\main.rs"}}"#);
        assert_eq!(a["path"], r"H:\_IA\proyecto\main.rs");
    }

    #[test]
    fn salto_de_linea_real_dentro_de_un_string() {
        let (_, a) = one("{\"name\":\"write_file\",\"arguments\":{\"path\":\"a.py\",\"content\":\"print(1)\nprint(2)\"}}");
        assert_eq!(a["content"], "print(1)\nprint(2)");
    }

    #[test]
    fn llaves_dentro_de_strings_no_rompen_el_balanceo() {
        let (_, a) = one(r#"{"name":"write_file","arguments":{"content":"fn main() { println!(\"}\"); }"}}"#);
        assert_eq!(a["content"], "fn main() { println!(\"}\"); }");
    }

    #[test]
    fn rechaza_json_que_no_es_una_llamada() {
        assert!(extract(r#"{"name": "Juan", "age": 30}"#).is_none());
        assert!(extract(r#"{"name": "Juan"}"#).is_none());
        assert!(extract(r#"{"usuario": {"name": "x", "arguments": 5}}"#).is_none());
        assert!(extract("hola, no hay json").is_none());
    }

    #[test]
    fn rechaza_un_ejemplo_dentro_de_una_explicacion_larga() {
        let largo = "Para llamar a una herramienta se escribe un JSON así. ".repeat(10);
        let msg = format!("{largo}\n```json\n{{\"name\":\"run_command\",\"arguments\":{{\"command\":\"dir\"}}}}\n```");
        assert!(extract(&msg).is_none());
    }
}
