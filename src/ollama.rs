use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize)]
struct OllamaChatOptions {
    num_ctx: u32,
    num_predict: u32,
}

#[derive(Serialize)]
struct OllamaChatRequest {
    model: String,
    messages: Vec<Value>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<Value>>,
    options: OllamaChatOptions,
}

#[derive(Deserialize, Debug)]
pub struct OllamaToolCallFunction {
    pub name: String,
    pub arguments: Value,
}

#[derive(Deserialize, Debug)]
pub struct OllamaToolCall {
    pub function: OllamaToolCallFunction,
}

#[derive(Deserialize, Debug)]
pub struct OllamaResponseMessage {
    pub role: String,
    pub content: String,
    pub tool_calls: Option<Vec<OllamaToolCall>>,
}

#[derive(Deserialize, Debug)]
struct OllamaChatResponse {
    pub message: OllamaResponseMessage,
}

pub struct OllamaClient {
    base_url: String,
    client: Client,
    pub model: String,
}

impl OllamaClient {
    pub fn new(model: &str) -> Self {
        Self {
            base_url: crate::models::host(),
            client: Client::new(),
            model: model.to_string(),
        }
    }

    /// Retorna las declaraciones de herramientas oficiales en formato JSON Schema de OpenAI / Ollama
    pub fn get_tool_declarations() -> Vec<Value> {
        vec![
            json!({
                "type": "function",
                "function": {
                    "name": "list_dir",
                    "description": "Lista archivos y subdirectorios de una ruta específica.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "path": {
                                "type": "string",
                                "description": "Ruta del directorio a inspeccionar (usa '.' para el directorio actual)."
                            }
                        },
                        "required": ["path"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "read_file",
                    "description": "Lee el contenido textual de un archivo con números de línea, opcionalmente entre start_line y end_line.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "path": {
                                "type": "string",
                                "description": "Ruta del archivo a leer."
                            },
                            "start_line": {
                                "type": "integer",
                                "description": "Línea inicial a leer (1-indexed, opcional)."
                            },
                            "end_line": {
                                "type": "integer",
                                "description": "Línea final a leer (1-indexed, opcional)."
                            }
                        },
                        "required": ["path"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "replace_file_content",
                    "description": "Reemplaza quirúrgicamente un bloque exacto de texto en un archivo por nuevo contenido. Exige que el bloque objetivo coincida exactamente una sola vez.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "path": {
                                "type": "string",
                                "description": "Ruta del archivo a modificar."
                            },
                            "target_content": {
                                "type": "string",
                                "description": "El fragmento exacto de texto a ser reemplazado (debe coincidir exactamente incluyendo espacios)."
                            },
                            "replacement_content": {
                                "type": "string",
                                "description": "El nuevo contenido que sustituirá a target_content."
                            }
                        },
                        "required": ["path", "target_content", "replacement_content"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "write_file",
                    "description": "Crea o sobrescribe un archivo con el contenido especificado.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "path": {
                                "type": "string",
                                "description": "Ruta del archivo a crear o sobrescribir."
                            },
                            "content": {
                                "type": "string",
                                "description": "Contenido textual completo a escribir en el archivo."
                            }
                        },
                        "required": ["path", "content"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "run_python",
                    "description": "Ejecuta un script de Python existente y captura su salida estándar (STDOUT) y errores (STDERR).",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "script_path": {
                                "type": "string",
                                "description": "Ruta del script .py a ejecutar."
                            },
                            "args": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Argumentos opcionales de línea de comandos para el script."
                            }
                        },
                        "required": ["script_path"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "run_command",
                    "description": "Ejecuta un comando de consola en Windows PowerShell como git, cargo, dir, New-Item, etc.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "command": {
                                "type": "string",
                                "description": "El comando completo a ejecutar en PowerShell."
                            }
                        },
                        "required": ["command"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "grep_search",
                    "description": "Busca coincidencias de texto o patrones de forma recursiva en archivos de código o texto dentro de un directorio.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "query": {
                                "type": "string",
                                "description": "La palabra clave, función o fragmento de texto a buscar."
                            },
                            "path": {
                                "type": "string",
                                "description": "Ruta del directorio o archivo donde buscar (opcional, por defecto '.')."
                            }
                        },
                        "required": ["query"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "web_fetch",
                    "description": "Descarga y extrae el texto limpio y legible de cualquier URL o página web en internet.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "url": {
                                "type": "string",
                                "description": "La URL completa a consultar (ej: https://es.wikipedia.org/... o https://api.github.com/...)."
                            }
                        },
                        "required": ["url"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "search_web",
                    "description": "Busca información general, noticias o temas en internet y devuelve resúmenes de los resultados.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "query": {
                                "type": "string",
                                "description": "El término de búsqueda o tema a investigar en internet."
                            }
                        },
                        "required": ["query"]
                    }
                }
            }),
        ]
    }

    /// Envía un historial de mensajes con soporte nativo de Tools a Ollama
    pub async fn chat_with_tools(&self, messages: &[Value], include_tools: bool) -> Result<OllamaResponseMessage, String> {
        let endpoint = format!("{}/api/chat", self.base_url);
        let mut body = json!({
            "model": self.model.clone(),
            "messages": messages,
            "stream": false,
            "options": {
                "num_ctx": 16384,
                "num_predict": 4096
            }
        });

        if include_tools {
            body["tools"] = json!(Self::get_tool_declarations());
        }

        if let Some(t) = crate::settings::think_param() {
            body["think"] = t;
        }

        let res = self.client.post(&endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Fallo al conectar con Ollama en {}: {}", self.base_url, e))?;

        if !res.status().is_success() {
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            return Err(format!("Ollama devolvió código {}: {}", status, text));
        }

        let chat_res: OllamaChatResponse = res.json()
            .await
            .map_err(|e| format!("Error al deserializar respuesta de Ollama: {}", e))?;

        Ok(chat_res.message)
    }
}
