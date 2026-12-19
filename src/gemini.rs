//! Cliente para Google Gemini Cloud API (gemini-3.5-flash-lite).
//! Maneja autenticación por API Key, selección única de cuenta y
//! conversión transparente de historial para el bucle del agente.

use crate::ollama::{OllamaResponseMessage, OllamaToolCall, OllamaToolCallFunction};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

pub const DEFAULT_GEMINI_MODEL: &str = "gemini-3.5-flash-lite";

// ──────────────────────────── Perfil de Cuenta ────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GeminiAccount {
    pub id: String,
    pub name: String,
    pub email: String,
    pub api_key: String,
    pub active: bool,
}

impl GeminiAccount {
    /// Etiqueta corta para la interfaz: "email (nombre)"
    pub fn display_label(&self) -> String {
        format!("{} ({})", self.email, self.name)
    }

    /// Truncado seguro de la key para depuración
    pub fn masked_key(&self) -> String {
        if self.api_key.len() > 10 {
            format!("{}...{}", &self.api_key[..6], &self.api_key[self.api_key.len() - 4..])
        } else {
            "***".to_string()
        }
    }
}

// ──────────────────────────── Carga de Cuentas ────────────────────────────

fn find_profiles_file() -> Option<PathBuf> {
    // 1. Local CLI folder: .medcore/profiles.json
    let local = PathBuf::from(".medcore/profiles.json");
    if local.exists() {
        return Some(local);
    }
    // 2. User home: ~/.medcore/profiles.json
    if let Some(home) = dirs::home_dir() {
        let p = home.join(".medcore").join("profiles.json");
        if p.exists() {
            return Some(p);
        }
    }
    // 3. Optional custom path via MEDCORE_PROFILES_FILE
    if let Ok(custom) = std::env::var("MEDCORE_PROFILES_FILE") {
        let p = PathBuf::from(custom);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// Carga todas las cuentas con API Key configurada y activas en profiles.json
pub fn load_active_accounts() -> Vec<GeminiAccount> {
    let Some(path) = find_profiles_file() else {
        return Vec::new();
    };
    let Ok(data_str) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&data_str) else {
        return Vec::new();
    };

    let Some(agents) = v.get("agents").and_then(Value::as_object) else {
        return Vec::new();
    };

    let mut accounts = Vec::new();
    for (id, val) in agents {
        let api_key = val.get("api_key").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let active = val.get("active").and_then(Value::as_bool).unwrap_or(true);
        let name = val.get("name").and_then(Value::as_str).unwrap_or(id).to_string();
        let email = val.get("email").and_then(Value::as_str).unwrap_or("").to_string();

        // Omitir cuentas sin API key o explícitamente inactivas
        if api_key.is_empty() || !active {
            continue;
        }

        accounts.push(GeminiAccount {
            id: id.clone(),
            name,
            email,
            api_key,
            active,
        });
    }

    // Ordenar de forma determinista por ID
    accounts.sort_by(|a, b| a.id.cmp(&b.id));
    accounts
}

// ──────────────────────────── Cliente Gemini ────────────────────────────

pub struct GeminiClient {
    client: Client,
    pub model: String,
    pub account: GeminiAccount,
}

impl GeminiClient {
    pub fn new(account: GeminiAccount, model: Option<&str>) -> Self {
        let model = model.unwrap_or(DEFAULT_GEMINI_MODEL).to_string();
        Self {
            client: Client::builder()
                .timeout(Duration::from_secs(45))
                .build()
                .unwrap_or_default(),
            model,
            account,
        }
    }

    /// Converts MedCore-CLI history (`role: system / user / assistant / tool`)
    /// al formato de Gemini (`system_instruction` + array de `contents` con roles alternos `user`/`model`).
    fn build_gemini_payload(&self, history: &[Value]) -> Value {
        let mut system_text = String::new();
        let mut raw_turns: Vec<(String, String)> = Vec::new(); // (role, text)

        for msg in history {
            let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
            let content = msg.get("content").and_then(Value::as_str).unwrap_or("");

            match role {
                "system" => {
                    if !content.is_empty() {
                        if !system_text.is_empty() {
                            system_text.push_str("\n\n");
                        }
                        system_text.push_str(content);
                    }
                }
                "user" => {
                    raw_turns.push(("user".to_string(), content.to_string()));
                }
                "assistant" => {
                    // Un turno con llamadas a herramientas puede traer el texto vacío, y Gemini
                    // rechaza partes vacías: se describe la llamada en texto.
                    let mut text = content.to_string();
                    if let Some(calls) = msg.get("tool_calls").and_then(Value::as_array) {
                        for c in calls {
                            let name = c.pointer("/function/name").and_then(Value::as_str).unwrap_or("tool");
                            let args = c.pointer("/function/arguments").map(|a| a.to_string()).unwrap_or_default();
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(&format!("[Llamada a herramienta]: {name}({args})"));
                        }
                    }
                    if !text.trim().is_empty() {
                        raw_turns.push(("model".to_string(), text));
                    }
                }
                "tool" => {
                    // El resultado de una herramienta se pasa como entrada de usuario
                    let tool_msg = format!("[Resultado de herramienta]:\n{}", content);
                    raw_turns.push(("user".to_string(), tool_msg));
                }
                _ => {}
            }
        }

        // Combinar turnos consecutivos con el mismo rol (Gemini exige alternancia estricta user <-> model)
        let mut contents: Vec<Value> = Vec::new();
        for (role, text) in raw_turns {
            if let Some(last) = contents.last_mut() {
                let last_role = last.get("role").and_then(Value::as_str).unwrap_or("");
                if last_role == role {
                    if let Some(parts) = last.get_mut("parts").and_then(Value::as_array_mut) {
                        parts.push(json!({ "text": text }));
                        continue;
                    }
                }
            }
            contents.push(json!({
                "role": role,
                "parts": [{ "text": text }]
            }));
        }

        // Asegurarse de que el primer turno sea 'user'
        if let Some(first) = contents.first() {
            if first.get("role").and_then(Value::as_str) == Some("model") {
                contents.insert(0, json!({
                    "role": "user",
                    "parts": [{ "text": "Hola" }]
                }));
            }
        }

        let mut payload = json!({
            "contents": contents,
            "generationConfig": {
                "temperature": 0.7,
                "topP": 0.95,
                "maxOutputTokens": 4096
            }
        });

        if !system_text.is_empty() {
            payload["system_instruction"] = json!({
                "parts": [{ "text": system_text }]
            });
        }

        payload
    }

    /// Realiza la consulta de generación a Google Gemini
    pub async fn chat_with_tools(
        &self,
        history: &[Value],
    ) -> Result<OllamaResponseMessage, String> {
        // La key va en cabecera, no en la URL: así nunca aparece en mensajes de error ni logs
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
            self.model
        );

        let payload = self.build_gemini_payload(history);

        let resp = self
            .client
            .post(&url)
            .header("Content-Type", "application/json")
            .header("x-goog-api-key", &self.account.api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| format!("Error de conexión con Google Gemini: {}", e.without_url()))?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp
                .text()
                .await
                .unwrap_or_else(|_| "<sin respuesta>".to_string());
            return Err(format!(
                "Google Gemini API error [{}]: {}\nCuenta: {}",
                status, body, self.account.email
            ));
        }

        let res_json: Value = resp
            .json()
            .await
            .map_err(|e| format!("Error parseando JSON de Gemini: {e}"))?;

        let candidates = res_json
            .get("candidates")
            .and_then(Value::as_array)
            .ok_or_else(|| "Gemini no devolvió candidatos en la respuesta".to_string())?;

        let first = candidates
            .first()
            .ok_or_else(|| "Lista de candidatos vacía".to_string())?;

        let parts = first
            .pointer("/content/parts")
            .and_then(Value::as_array)
            .ok_or_else(|| "No hay partes de contenido en el candidato".to_string())?;

        let mut text_parts = Vec::new();
        let mut tool_calls = Vec::new();

        for part in parts {
            if let Some(txt) = part.get("text").and_then(Value::as_str) {
                text_parts.push(txt.to_string());
            }
            if let Some(fc) = part.get("functionCall") {
                let name = fc.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                let args = fc.get("args").cloned().unwrap_or(Value::Null);
                if !name.is_empty() {
                    tool_calls.push(OllamaToolCall {
                        function: OllamaToolCallFunction {
                            name,
                            arguments: args,
                        },
                    });
                }
            }
        }

        let combined_text = text_parts.join("\n");
        let tc_opt = if tool_calls.is_empty() {
            None
        } else {
            Some(tool_calls)
        };

        Ok(OllamaResponseMessage {
            role: "assistant".to_string(),
            content: combined_text,
            tool_calls: tc_opt,
        })
    }
}
