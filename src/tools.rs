use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ToolResult {
    pub success: bool,
    pub output: String,
}

pub struct ToolRegistry;

impl ToolRegistry {
    /// Lista el contenido de un directorio
    pub fn list_dir(path_str: &str) -> ToolResult {
        let p = Path::new(path_str);
        if !p.exists() {
            return ToolResult {
                success: false,
                output: format!("Error: La ruta '{}' no existe.", path_str),
            };
        }

        match fs::read_dir(p) {
            Ok(entries) => {
                let mut items = Vec::new();
                for entry in entries.flatten() {
                    let file_name = entry.file_name().to_string_lossy().to_string();
                    let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    let prefix = if is_dir { "[DIR]" } else { "[FILE]" };
                    items.push(format!("{} {}", prefix, file_name));
                }
                ToolResult {
                    success: true,
                    output: items.join("\n"),
                }
            }
            Err(e) => ToolResult {
                success: false,
                output: format!("Error al leer directorio: {}", e),
            },
        }
    }

    /// Lee el contenido textual de un archivo, opcionalmente entre start_line y end_line (1-indexed)
    pub fn read_file(path_str: &str, start_line: Option<usize>, end_line: Option<usize>) -> ToolResult {
        let p = Path::new(path_str);
        match fs::read_to_string(p) {
            Ok(content) => {
                let lines: Vec<&str> = content.lines().collect();
                let total_lines = lines.len();

                let start = start_line.unwrap_or(1).max(1);
                let end = end_line.unwrap_or(total_lines).min(total_lines);

                if start > total_lines {
                    return ToolResult {
                        success: false,
                        output: format!("Error: start_line ({}) excede el total de líneas del archivo ({}).", start, total_lines),
                    };
                }

                if start > end {
                    return ToolResult {
                        success: false,
                        output: format!("Error: start_line ({}) no puede ser mayor que end_line ({}).", start, end),
                    };
                }

                let mut output_lines = Vec::new();
                for idx in (start - 1)..end {
                    output_lines.push(format!("{}: {}", idx + 1, lines[idx]));
                }

                let header = if start_line.is_some() || end_line.is_some() {
                    format!("[Líneas {}-{} de {} en '{}']\n", start, end, total_lines, path_str)
                } else {
                    String::new()
                };

                ToolResult {
                    success: true,
                    output: format!("{}{}", header, output_lines.join("\n")),
                }
            }
            Err(e) => ToolResult {
                success: false,
                output: format!("Error al leer archivo '{}': {}", path_str, e),
            },
        }
    }

    /// Reemplaza quirúrgicamente un bloque exacto de texto dentro de un archivo
    pub fn replace_file_content(path_str: &str, target_content: &str, replacement_content: &str) -> ToolResult {
        let p = Path::new(path_str);
        if !p.exists() {
            return ToolResult {
                success: false,
                output: format!("Error: El archivo '{}' no existe.", path_str),
            };
        }

        let content = match fs::read_to_string(p) {
            Ok(c) => c,
            Err(e) => return ToolResult {
                success: false,
                output: format!("Error al leer '{}': {}", path_str, e),
            },
        };

        let matches_count = content.matches(target_content).count();
        if matches_count == 0 {
            return ToolResult {
                success: false,
                output: format!(
                    "Error: El texto objetivo 'target_content' no fue encontrado exactamente en '{}'. Asegúrate de incluir espacios e indentación exacta.",
                    path_str
                ),
            };
        }

        if matches_count > 1 {
            return ToolResult {
                success: false,
                output: format!(
                    "Error: El texto objetivo aparece {} veces en '{}'. Proporciona un bloque con más líneas circundantes para que sea único.",
                    matches_count, path_str
                ),
            };
        }

        let new_content = content.replacen(target_content, replacement_content, 1);
        match fs::write(p, &new_content) {
            Ok(_) => ToolResult {
                success: true,
                output: format!(
                    "Archivo '{}' actualizado con éxito. Bloque reemplazado quirúrgicamente ({} bytes -> {} bytes).",
                    path_str,
                    target_content.len(),
                    replacement_content.len()
                ),
            },
            Err(e) => ToolResult {
                success: false,
                output: format!("Error al escribir los cambios en '{}': {}", path_str, e),
            },
        }
    }

    /// Escribe o sobrescribe un archivo con el contenido proporcionado
    pub fn write_file(path_str: &str, content: &str) -> ToolResult {
        let p = Path::new(path_str);
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }

        match fs::write(p, content) {
            Ok(_) => ToolResult {
                success: true,
                output: format!("Archivo '{}' escrito correctamente ({} bytes).", path_str, content.len()),
            },
            Err(e) => ToolResult {
                success: false,
                output: format!("Error al escribir archivo '{}': {}", path_str, e),
            },
        }
    }

    /// Ejecuta un script de Python y captura stdout/stderr
    pub fn run_python(script_path: &str, args: &[String]) -> ToolResult {
        let mut cmd = Command::new("python");
        cmd.env("PYTHONIOENCODING", "utf-8");
        cmd.arg(script_path);
        for arg in args {
            cmd.arg(arg);
        }

        match cmd.output() {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout).to_string();
                let stderr = String::from_utf8_lossy(&output.stderr).to_string();
                let code = output.status.code().unwrap_or(-1);

                let mut out_text = String::new();
                if !stdout.is_empty() {
                    out_text.push_str(&format!("[STDOUT]:\n{}", stdout));
                }
                if !stderr.is_empty() {
                    if !out_text.is_empty() {
                        out_text.push('\n');
                    }
                    out_text.push_str(&format!("[STDERR]:\n{}", stderr));
                }

                ToolResult {
                    success: output.status.success(),
                    output: format!("Código de salida: {}\n{}", code, out_text),
                }
            }
            Err(e) => ToolResult {
                success: false,
                output: format!("Error al invocar intérprete de python: {}", e),
            },
        }
    }

    /// Ejecuta un comando arbitrario de la consola del sistema (PowerShell en Windows / sh en Unix)
    pub fn run_command(command: &str) -> ToolResult {
        #[cfg(target_os = "windows")]
        let mut cmd = Command::new("powershell");
        #[cfg(target_os = "windows")]
        cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", command]);

        #[cfg(not(target_os = "windows"))]
        let mut cmd = Command::new("sh");
        #[cfg(not(target_os = "windows"))]
        cmd.args(["-c", command]);

        match cmd.output() {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout).to_string();
                let stderr = String::from_utf8_lossy(&output.stderr).to_string();
                let code = output.status.code().unwrap_or(-1);

                let mut out_text = String::new();
                if !stdout.is_empty() {
                    out_text.push_str(&format!("[STDOUT]:\n{}", stdout));
                }
                if !stderr.is_empty() {
                    if !out_text.is_empty() {
                        out_text.push('\n');
                    }
                    out_text.push_str(&format!("[STDERR]:\n{}", stderr));
                }

                ToolResult {
                    success: output.status.success(),
                    output: format!("Código de salida: {}\n{}", code, out_text),
                }
            }
            Err(e) => ToolResult {
                success: false,
                output: format!("Error al ejecutar comando '{}': {}", command, e),
            },
        }
    }

    /// Busca recursivamente una coincidencia de texto dentro de los archivos de una ruta
    pub fn grep_search(path_str: &str, query: &str) -> ToolResult {
        let root = Path::new(path_str);
        if !root.exists() {
            return ToolResult {
                success: false,
                output: format!("Error: La ruta '{}' no existe.", path_str),
            };
        }

        let q_lower = query.to_lowercase();
        let mut matches = Vec::new();
        let max_matches = 40;

        fn visit_dirs(
            dir: &Path,
            q_lower: &str,
            matches: &mut Vec<String>,
            max_matches: usize,
        ) {
            if matches.len() >= max_matches {
                return;
            }
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    if matches.len() >= max_matches {
                        break;
                    }
                    let path = entry.path();
                    let file_name = entry.file_name().to_string_lossy().to_string();

                    // Ignorar carpetas pesadas o irrelevantes
                    if file_name.starts_with('.') || file_name == "target" || file_name == "node_modules" || file_name == "__pycache__" {
                        continue;
                    }

                    if path.is_dir() {
                        visit_dirs(&path, q_lower, matches, max_matches);
                    } else if path.is_file() {
                        // Leer solo archivos de texto
                        if let Ok(content) = fs::read_to_string(&path) {
                            for (idx, line) in content.lines().enumerate() {
                                if line.to_lowercase().contains(q_lower) {
                                    let rel_path = path.to_string_lossy();
                                    matches.push(format!("{}:{}: {}", rel_path, idx + 1, line.trim()));
                                    if matches.len() >= max_matches {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if root.is_file() {
            if let Ok(content) = fs::read_to_string(root) {
                for (idx, line) in content.lines().enumerate() {
                    if line.to_lowercase().contains(&q_lower) {
                        matches.push(format!("{}:{}: {}", root.display(), idx + 1, line.trim()));
                        if matches.len() >= max_matches {
                            break;
                        }
                    }
                }
            }
        } else {
            visit_dirs(root, &q_lower, &mut matches, max_matches);
        }

        if matches.is_empty() {
            ToolResult {
                success: true,
                output: format!("No se encontraron coincidencias para '{}' en '{}'.", query, path_str),
            }
        } else {
            let count = matches.len();
            let mut out = matches.join("\n");
            if count >= max_matches {
                out.push_str("\n[AVISO]: Se alcanzó el límite máximo de coincidencias (40).");
            }
            ToolResult {
                success: true,
                output: out,
            }
        }
    }

    /// Limpia etiquetas HTML, scripts y estilos para extraer texto legible de forma segura con UTF-8
    fn clean_html(html: &str) -> String {
        let mut text = String::new();
        let mut in_tag = false;
        let mut current_tag = String::new();
        let mut in_script = false;
        let mut in_style = false;

        for ch in html.chars() {
            if ch == '<' {
                in_tag = true;
                current_tag.clear();
            } else if ch == '>' {
                in_tag = false;
                let tag_lower = current_tag.trim().to_lowercase();
                if tag_lower.starts_with("script") {
                    in_script = true;
                } else if tag_lower.starts_with("/script") {
                    in_script = false;
                } else if tag_lower.starts_with("style") {
                    in_style = true;
                } else if tag_lower.starts_with("/style") {
                    in_style = false;
                }
                text.push(' ');
            } else if in_tag {
                current_tag.push(ch);
            } else if !in_script && !in_style {
                text.push(ch);
            }
        }

        // Colapsar espacios y líneas vacías
        let mut cleaned_lines = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                cleaned_lines.push(trimmed);
            }
        }
        cleaned_lines.join("\n")
    }

    /// Descarga y extrae el texto limpio de una página web o endpoint URL
    pub async fn web_fetch(url_str: &str) -> ToolResult {
        let client = match reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
            .build() {
                Ok(c) => c,
                Err(e) => return ToolResult { success: false, output: format!("Error creando cliente HTTP: {}", e) },
            };

        match client.get(url_str).send().await {
            Ok(res) => {
                let status = res.status();
                if !status.is_success() {
                    return ToolResult {
                        success: false,
                        output: format!("La petición a '{}' devolvió código HTTP {}", url_str, status),
                    };
                }

                match res.text().await {
                    Ok(raw_text) => {
                        let cleaned = Self::clean_html(&raw_text);
                        let max_chars = 6000;
                        let truncated = if cleaned.len() > max_chars {
                            let mut end = max_chars;
                            while end > 0 && !cleaned.is_char_boundary(end) {
                                end -= 1;
                            }
                            format!("{}\n\n[AVISO: Contenido web truncado a {} caracteres]", &cleaned[..end], end)
                        } else {
                            cleaned
                        };
                        ToolResult {
                            success: true,
                            output: truncated,
                        }
                    }
                    Err(e) => ToolResult {
                        success: false,
                        output: format!("Error al leer respuesta textual: {}", e),
                    },
                }
            }
            Err(e) => ToolResult {
                success: false,
                output: format!("Fallo al conectar con '{}': {}", url_str, e),
            },
        }
    }

    /// Busca información en internet usando DuckDuckGo sin necesidad de API keys
    pub async fn search_web(query: &str) -> ToolResult {
        let encoded_q = query.trim().replace(' ', "+");
        let search_url = format!("https://html.duckduckgo.com/html/?q={}", encoded_q);

        let client = match reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
            .build() {
                Ok(c) => c,
                Err(e) => return ToolResult { success: false, output: format!("Error creando cliente HTTP: {}", e) },
            };

        match client.get(&search_url).send().await {
            Ok(res) => {
                match res.text().await {
                    Ok(html) => {
                        let mut results = Vec::new();
                        let parts: Vec<&str> = html.split("class=\"result__snippet\"").collect();

                        for (idx, part) in parts.iter().skip(1).take(5).enumerate() {
                            if let Some(snippet_end) = part.find("</a>") {
                                let raw_snippet = &part[..snippet_end];
                                let clean_snippet = Self::clean_html(raw_snippet)
                                    .replace("&#x27;", "'")
                                    .replace("&quot;", "\"")
                                    .replace("&amp;", "&");

                                if !clean_snippet.is_empty() {
                                    results.push(format!("{}. {}", idx + 1, clean_snippet.trim()));
                                }
                            }
                        }

                        if results.is_empty() {
                            ToolResult {
                                success: true,
                                output: format!("No se encontraron resultados en la web para '{}'.", query),
                            }
                        } else {
                            ToolResult {
                                success: true,
                                output: format!("Resultados web para '{}':\n\n{}", query, results.join("\n\n")),
                            }
                        }
                    }
                    Err(e) => ToolResult {
                        success: false,
                        output: format!("Error al leer resultados web: {}", e),
                    },
                }
            }
            Err(e) => ToolResult {
                success: false,
                output: format!("Fallo al conectar con el buscador web: {}", e),
            },
        }
    }

    /// Ejecuta una llamada de herramienta genérica basada en nombre y JSON (Asíncrono)
    pub async fn execute(call: &ToolCall) -> ToolResult {
        match call.name.as_str() {
            "list_dir" => {
                let raw_path = call.parameters.get("path")
                    .and_then(|v| v.as_str())
                    .unwrap_or(".");
                let path = if raw_path.contains("ruta/a") || raw_path == "esta_carpeta" || raw_path.is_empty() {
                    "."
                } else {
                    raw_path
                };
                Self::list_dir(path)
            }
            "read_file" => {
                let path = match call.parameters.get("path").and_then(|v| v.as_str()) {
                    Some(p) => p,
                    None => return ToolResult { success: false, output: "Falta parámetro 'path'".into() },
                };
                let start_line = call.parameters.get("start_line")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize);
                let end_line = call.parameters.get("end_line")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize);
                Self::read_file(path, start_line, end_line)
            }
            "replace_file_content" => {
                let path = match call.parameters.get("path").and_then(|v| v.as_str()) {
                    Some(p) => p,
                    None => return ToolResult { success: false, output: "Falta parámetro 'path'".into() },
                };
                let target_content = match call.parameters.get("target_content").and_then(|v| v.as_str()) {
                    Some(tc) => tc,
                    None => return ToolResult { success: false, output: "Falta parámetro 'target_content'".into() },
                };
                let replacement_content = match call.parameters.get("replacement_content").and_then(|v| v.as_str()) {
                    Some(rc) => rc,
                    None => return ToolResult { success: false, output: "Falta parámetro 'replacement_content'".into() },
                };
                Self::replace_file_content(path, target_content, replacement_content)
            }
            "write_file" => {
                let path = match call.parameters.get("path").and_then(|v| v.as_str()) {
                    Some(p) => p,
                    None => return ToolResult { success: false, output: "Falta parámetro 'path'".into() },
                };
                let content = match call.parameters.get("content").and_then(|v| v.as_str()) {
                    Some(c) => c,
                    None => return ToolResult { success: false, output: "Falta parámetro 'content'".into() },
                };
                Self::write_file(path, content)
            }
            "run_python" => {
                let script_path = match call.parameters.get("script_path").and_then(|v| v.as_str()) {
                    Some(p) => p,
                    None => return ToolResult { success: false, output: "Falta parámetro 'script_path'".into() },
                };
                let args: Vec<String> = call.parameters.get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                Self::run_python(script_path, &args)
            }
            "run_command" => {
                let command = match call.parameters.get("command").and_then(|v| v.as_str()) {
                    Some(cmd) => cmd,
                    None => return ToolResult { success: false, output: "Falta parámetro 'command'".into() },
                };
                Self::run_command(command)
            }
            "grep_search" => {
                let raw_path = call.parameters.get("path")
                    .and_then(|v| v.as_str())
                    .unwrap_or(".");
                let query = match call.parameters.get("query").and_then(|v| v.as_str()) {
                    Some(q) => q,
                    None => return ToolResult { success: false, output: "Falta parámetro 'query'".into() },
                };
                Self::grep_search(raw_path, query)
            }
            "web_fetch" => {
                let url = match call.parameters.get("url").and_then(|v| v.as_str()) {
                    Some(u) => u,
                    None => return ToolResult { success: false, output: "Falta parámetro 'url'".into() },
                };
                Self::web_fetch(url).await
            }
            "search_web" => {
                let query = match call.parameters.get("query").and_then(|v| v.as_str()) {
                    Some(q) => q,
                    None => return ToolResult { success: false, output: "Falta parámetro 'query'".into() },
                };
                Self::search_web(query).await
            }
            _ => ToolResult {
                success: false,
                output: format!("Herramienta desconocida: '{}'", call.name),
            },
        }
    }
}
