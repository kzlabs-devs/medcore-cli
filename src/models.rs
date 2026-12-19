//! Consulta a Ollama: modelos instalados (/api/tags) y qué `think` admite cada uno (/api/show).

use crate::settings::Think;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderKind {
    Local,
    Gemini,
}

#[derive(Clone, Debug)]
pub struct ModelInfo {
    pub name: String,
    pub size: Option<u64>,
    pub provider: ProviderKind,
    pub account_id: Option<String>,
    pub account_email: Option<String>,
    pub account_name: Option<String>,
}

/// Dirección del servidor: OLLAMA_HOST (con o sin esquema/puerto) o 127.0.0.1:11434
pub fn host() -> String {
    let raw = std::env::var("OLLAMA_HOST").unwrap_or_default();
    let raw = raw.trim();
    if raw.is_empty() {
        return "http://127.0.0.1:11434".to_string();
    }
    let mut url = if raw.contains("://") { raw.to_string() } else { format!("http://{raw}") };
    url = url.replace("0.0.0.0", "127.0.0.1").trim_end_matches('/').to_string();
    let authority = url.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("");
    if !authority.contains(':') {
        url.push_str(":11434");
    }
    url
}

fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder().timeout(Duration::from_secs(3)).build().ok()
}

/// Comprueba de forma no bloqueante si el servidor de Ollama está activo
pub async fn is_alive() -> bool {
    let Some(c) = reqwest::Client::builder().timeout(Duration::from_millis(500)).build().ok() else {
        return false;
    };
    c.get(format!("{}/api/tags", host()))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}


async fn fetch_tags() -> Option<Vec<ModelInfo>> {
    let v: Value = client()?
        .get(format!("{}/api/tags", host()))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    let list = v.get("models")?.as_array()?;
    Some(
        list.iter()
            .filter_map(|m| {
                let name = m.get("name")?.as_str()?.to_string();
                if name.to_lowercase().contains("embed") {
                    return None; // los modelos de embeddings no sirven para chatear
                }
                Some(ModelInfo {
                    name,
                    size: m.get("size").and_then(Value::as_u64),
                    provider: ProviderKind::Local,
                    account_id: None,
                    account_email: None,
                    account_name: None,
                })
            })
            .collect(),
    )
}

/// Modelos disponibles en Ollama local
pub async fn list(current: &str) -> Vec<ModelInfo> {
    let mut out = fetch_tags().await.unwrap_or_default();
    if out.is_empty() {
        if let Ok(v) = std::env::var("KZ_MODELS") {
            out = v
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| ModelInfo {
                    name: s.to_string(),
                    size: None,
                    provider: ProviderKind::Local,
                    account_id: None,
                    account_email: None,
                    account_name: None,
                })
                .collect();
        }
    }
    if !out.iter().any(|m| m.name == current) {
        out.push(ModelInfo {
            name: current.to_string(),
            size: None,
            provider: ProviderKind::Local,
            account_id: None,
            account_email: None,
            account_name: None,
        });
    }
    out.sort_by_key(|m| (m.name != current, m.name.to_lowercase()));
    out
}

/// Cuentas disponibles en Google Gemini (gemini-3.5-flash-lite)
pub fn list_gemini() -> Vec<ModelInfo> {
    let accounts = crate::gemini::load_active_accounts();
    accounts
        .into_iter()
        .map(|acc| ModelInfo {
            name: crate::gemini::DEFAULT_GEMINI_MODEL.to_string(),
            size: None,
            provider: ProviderKind::Gemini,
            account_id: Some(acc.id),
            account_email: Some(acc.email),
            account_name: Some(acc.name),
        })
        .collect()
}

/// Qué valores de `think` admite el modelo, según /api/show
pub async fn think_support(model: &str) -> Think {
    let Some(c) = client() else { return Think::Unsupported };
    let resp = c
        .post(format!("{}/api/show", host()))
        .json(&json!({ "model": model, "name": model }))
        .send()
        .await;
    let Ok(resp) = resp else { return Think::Unsupported };
    let Ok(v) = resp.json::<Value>().await else { return Think::Unsupported };

    if let Some(values) = v.pointer("/thinking/values").and_then(Value::as_array) {
        let levels: Vec<String> =
            values.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
        if !levels.is_empty() {
            return Think::Levels(levels);
        }
        return if values.iter().any(|x| x.as_bool() == Some(true)) {
            Think::OnOff
        } else {
            Think::Unsupported // values: [false]
        };
    }
    // Versiones antiguas: solo la lista de capacidades
    let has_thinking = v
        .get("capabilities")
        .and_then(Value::as_array)
        .map_or(false, |c| c.iter().any(|x| x.as_str() == Some("thinking")));
    if has_thinking { Think::OnOff } else { Think::Unsupported }
}
