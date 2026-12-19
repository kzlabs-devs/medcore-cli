mod commands;
mod context;
mod gemini;
mod identity;
mod input;
mod md;
mod models;
mod ollama;
mod session;
mod settings;
mod toolparse;
mod tools;
mod ui;

use ollama::OllamaClient;
use serde_json::{json, Value};
use std::collections::HashSet;
use tools::{ToolCall, ToolRegistry};

pub enum LlmBackend {
    Ollama(OllamaClient),
    Gemini(gemini::GeminiClient),
}

impl LlmBackend {
    pub async fn chat_with_tools(
        &self,
        history: &[Value],
        stream: bool,
    ) -> Result<ollama::OllamaResponseMessage, String> {
        match self {
            LlmBackend::Ollama(c) => c
                .chat_with_tools(history, stream)
                .await
                .map_err(|e| e.to_string()),
            LlmBackend::Gemini(c) => c.chat_with_tools(history).await,
        }
    }

    pub async fn check_connection(&self) -> bool {
        match self {
            LlmBackend::Ollama(_) => models::is_alive().await,
            LlmBackend::Gemini(_) => true,
        }
    }

    pub fn display_name(&self) -> String {
        match self {
            LlmBackend::Ollama(c) => c.model.clone(),
            LlmBackend::Gemini(c) => {
                let email = &c.account.email;
                let user = email.split('@').next().unwrap_or(email);
                format!("{} ({})", c.model, user)
            }
        }
    }

    pub fn account_id(&self) -> Option<String> {
        match self {
            LlmBackend::Ollama(_) => None,
            LlmBackend::Gemini(c) => Some(c.account.id.clone()),
        }
    }
}

/// Averigua qué `think` admite el modelo y lo deja listo para ollama.rs
async fn apply_model_settings(model: &str) {
    settings::set_think(models::think_support(model).await);
}

/// Ejecuta una llamada (nativa o rescatada del texto) y anota el resultado en el historial.
/// Devuelve false si es una repetición (anti-loop).
async fn run_call(
    name: String,
    args: Value,
    prose: &str,
    seen: &mut HashSet<String>,
    history: &mut Vec<Value>,
) -> bool {
    let sig = format!("{}:{}", name, args);
    if !seen.insert(sig) {
        ui::render_error("Llamada repetida detectada (anti-loop). Abortando.");
        return false;
    }
    ui::render_tool_call(&name, &args);
    let call = ToolCall { name: name.clone(), parameters: args.clone() };
    let sp = ui::Spinner::start(&format!("Ejecutando {}", name));
    let result = ToolRegistry::execute(&call).await;
    let _ = sp.stop().await;
    ui::render_tool_result(result.success, &result.output);

    history.push(json!({
        "role": "assistant",
        "content": prose,
        "tool_calls": [{ "function": { "name": name, "arguments": args } }]
    }));
    history.push(json!({ "role": "tool", "content": result.output }));
    true
}

/// CLI options: `medcore-cli [model] [--resume [id]]`
struct Cli {
    model: Option<String>,
    /// None = sin --resume · Some(None) = abrir el selector · Some(Some(id)) = reanudar ese id
    resume: Option<Option<String>>,
}

fn parse_cli() -> Cli {
    let mut cli = Cli { model: None, resume: None };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--resume" || a == "-r" {
            // El id es el argumento siguiente si no es otro flag (no se confunde con el modelo)
            let id = args.get(i + 1).filter(|n| !n.starts_with('-')).cloned();
            if id.is_some() {
                i += 1;
            }
            cli.resume = Some(id);
        } else if let Some(id) = a.strip_prefix("--resume=") {
            cli.resume = Some(Some(id.to_string()));
        } else if !a.starts_with('-') && cli.model.is_none() {
            cli.model = Some(a.to_string());
        }
        i += 1;
    }
    cli
}

/// Restaura una conversación guardada: proveedor, modelo, effort e historial.
/// Si no se puede (p. ej. la cuenta de Gemini ya no está activa) devuelve Err SIN cambiar nada.
async fn apply_session(
    rec: session::SessionRecord,
    model_name: &mut String,
    backend: &mut LlmBackend,
    history: &mut Vec<Value>,
    sess: &mut session::SessionRecord,
    active_id: &identity::ActiveIdentity,
) -> Result<(), String> {
    let is_gemini = rec.provider.as_deref() == Some("gemini");
    let new_backend = if is_gemini {
        let acc_id = rec.account_id.clone().unwrap_or_default();
        let acc = gemini::load_active_accounts()
            .into_iter()
            .find(|a| a.id == acc_id)
            .ok_or_else(|| {
                format!("La cuenta de Gemini de esta conversación («{acc_id}») ya no está activa en profiles.json")
            })?;
        LlmBackend::Gemini(gemini::GeminiClient::new(acc, Some(&rec.model)))
    } else {
        LlmBackend::Ollama(OllamaClient::new(&rec.model))
    };

    *backend = new_backend;
    *model_name = rec.model.clone();
    if is_gemini {
        settings::set_think(settings::Think::Unsupported);
    } else {
        apply_model_settings(model_name).await;
    }
    if let Ok(e) = rec.effort.parse::<settings::EffortFromStr>() {
        settings::set_effort(e.0);
    }

    // El system prompt vigente de la identidad activa (así heredan las reglas e identidad)
    let mut h = rec.history.clone();
    match h.first_mut() {
        Some(m) if m.get("role").and_then(Value::as_str) == Some("system") => {
            m["content"] = json!(&active_id.system_prompt)
        }
        _ => h.insert(0, json!({ "role": "system", "content": &active_id.system_prompt })),
    }

    ui::clear_screen();
    ui::render_header(env!("CARGO_PKG_VERSION"), &backend.display_name());
    if active_id.is_agent {
        ui::render_identity(&active_id.name);
    }
    ui::render_info(&format!(
        "Sesión reanudada: «{}» · {} pasos",
        rec.title,
        session::count_steps(&h)
    ));
    ui::replay_history(&h);
    *history = h;
    *sess = rec;
    sess.history = Vec::new(); // el historial vive en `history`
    Ok(())
}

#[tokio::main]
async fn main() {
    ui::init();
    md::warmup();

    let cli = parse_cli();
    let mut model_name: String = cli.model.clone().unwrap_or_else(|| "medgemma2:e4b".to_string());

    let mut backend = LlmBackend::Ollama(OllamaClient::new(&model_name));
    apply_model_settings(&model_name).await;

    let active_id = identity::ActiveIdentity::load();

    let mut sess = session::SessionRecord::new(&model_name, settings::effort().label());
    sess.provider = Some("local".to_string());
    let mut history: Vec<Value> = vec![json!({ "role": "system", "content": active_id.system_prompt })];

    // ── Sesión: nueva o reanudada (--resume [id]) ──────────────────
    let mut resumed = false;
    match &cli.resume {
        Some(Some(id)) => match session::find(id) {
            Ok(rec) => match apply_session(rec, &mut model_name, &mut backend, &mut history, &mut sess, &active_id).await {
                Ok(()) => resumed = true,
                Err(e) => {
                    ui::render_header(env!("CARGO_PKG_VERSION"), &backend.display_name());
                    ui::render_error(&e);
                }
            },
            Err(e) => {
                ui::render_header(env!("CARGO_PKG_VERSION"), &backend.display_name());
                ui::render_error(&e);
            }
        },
        Some(None) => {
            ui::render_header(env!("CARGO_PKG_VERSION"), &backend.display_name());
            if let input::SessionPick::Selected(rec) =
                input::pick_session(None, &settings::status(&backend.display_name()))
            {
                match apply_session(rec, &mut model_name, &mut backend, &mut history, &mut sess, &active_id).await {
                    Ok(()) => resumed = true,
                    Err(e) => ui::render_error(&e),
                }
            }
        }
        None => ui::render_header(env!("CARGO_PKG_VERSION"), &backend.display_name()),
    }
    if !resumed {
        if active_id.is_agent {
            ui::render_identity(&active_id.name);
        }
        let is_ok = backend.check_connection().await;
        ui::render_connection(is_ok, &backend.display_name(), &models::host());
    }

    let mut input_box = input::InputBox::new();

    loop {
        let status = settings::status(&backend.display_name());
        let trimmed = match input_box.read(&status) {
            None => break,
            Some(input::Input::Text(t)) => t,
            Some(input::Input::Unknown(c)) => {
                ui::render_error(&format!(
                    "Comando desconocido: {c} · escribe / para ver los disponibles"
                ));
                continue;
            }
            Some(input::Input::Command(cmd, cmd_args)) => {
                match cmd {
                    commands::Cmd::Exit => {
                        break;
                    }
                    commands::Cmd::Context => {
                        let usage = context::measure(&history);
                        let lines =
                            context::panel(&backend.display_name(), &usage, context::window(), ui::term_width());
                        input::show_panel(&lines);
                    }
                    commands::Cmd::Clear => {
                        // La conversación anterior queda guardada y se puede reanudar con /resume
                        history.clear();
                        history.push(json!({ "role": "system", "content": active_id.system_prompt }));
                        sess = session::SessionRecord::new(&model_name, settings::effort().label());
                        sess.provider = match &backend {
                            LlmBackend::Ollama(_) => Some("local".to_string()),
                            LlmBackend::Gemini(_) => Some("gemini".to_string()),
                        };
                        sess.account_id = backend.account_id();
                        ui::clear_screen();
                        ui::render_header(env!("CARGO_PKG_VERSION"), &backend.display_name());
                        if active_id.is_agent {
                            ui::render_identity(&active_id.name);
                        }
                        ui::render_info("Conversación limpiada · sesión nueva");
                    }
                    commands::Cmd::Resume => {
                        // /resume abre el selector · /resume <id> reanuda directamente
                        let chosen = if cmd_args.is_empty() {
                            match input::pick_session(Some(&sess.id), &status) {
                                input::SessionPick::Selected(r) => Some(r),
                                input::SessionPick::Cancelled => None,
                            }
                        } else {
                            match session::find(&cmd_args) {
                                Ok(r) => Some(r),
                                Err(e) => {
                                    ui::render_error(&e);
                                    None
                                }
                            }
                        };
                        session::refresh_title(&mut sess); // por si se renombró la activa con F2
                        if let Some(rec) = chosen {
                            if rec.id == sess.id {
                                ui::render_info("Ya estás en esa conversación");
                            } else if let Err(e) =
                                apply_session(rec, &mut model_name, &mut backend, &mut history, &mut sess, &active_id).await
                            {
                                ui::render_error(&e);
                            }
                        }
                    }
                    commands::Cmd::Model | commands::Cmd::Effort => {
                        let focus = if cmd == commands::Cmd::Model {
                            input::PickFocus::Models
                        } else {
                            input::PickFocus::EffortOnly
                        };
                        let local_list = models::list(&model_name).await;
                        let gemini_list = models::list_gemini();
                        let cur_acc_id = backend.account_id();

                        if let Some(pick) = input::pick_model(
                            &local_list,
                            &gemini_list,
                            &model_name,
                            cur_acc_id.as_deref(),
                            settings::effort(),
                            focus,
                        ) {
                            settings::set_effort(pick.effort);
                            match pick.provider {
                                models::ProviderKind::Local => {
                                    model_name = pick.model.clone();
                                    backend = LlmBackend::Ollama(OllamaClient::new(&model_name));
                                    apply_model_settings(&model_name).await;
                                    sess.provider = Some("local".to_string());
                                    sess.account_id = None;
                                }
                                models::ProviderKind::Gemini => {
                                    let acc_id = pick.account_id.clone().unwrap_or_default();
                                    match gemini::load_active_accounts().into_iter().find(|a| a.id == acc_id) {
                                        Some(acc) => {
                                            model_name = pick.model.clone();
                                            backend = LlmBackend::Gemini(gemini::GeminiClient::new(acc, Some(&model_name)));
                                            settings::set_think(settings::Think::Unsupported);
                                            sess.provider = Some("gemini".to_string());
                                            sess.account_id = Some(acc_id);
                                        }
                                        None => ui::render_error("La cuenta de Gemini seleccionada ya no está activa"),
                                    }
                                }
                            }
                            sess.model = model_name.clone();
                            sess.effort = settings::effort().label().to_string();
                            session::persist(&mut sess, &history); // recuerda modelo y effort
                            let is_ok = backend.check_connection().await;
                            if is_ok {
                                ui::render_info(&format!("Modelo: {}", settings::status(&backend.display_name())));
                            } else {
                                ui::render_error(&format!(
                                    "Modelo: {} · Desconectado (Ollama inactivo en {})",
                                    settings::status(&backend.display_name()),
                                    models::host()
                                ));
                            }
                        }
                    }
                    other => ui::render_soon(&format!("/{}", commands::info(other).name)),
                }
                continue;
            }
        };

        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "exit" || trimmed == "quit" {
            break;
        }

        // Auto-título desde el primer mensaje del usuario y guardado incremental
        sess.auto_title_from(&trimmed);
        history.push(json!({ "role": "user", "content": trimmed }));
        session::persist(&mut sess, &history);

        const MAX_LOOPS: usize = 6;
        let mut loop_count = 0;
        let mut seen: HashSet<String> = HashSet::new();

        'agent: while loop_count < MAX_LOOPS {
            loop_count += 1;
            let spinner = ui::Spinner::start(&format!("Thinking with {}", backend.display_name()));
            let response = backend.chat_with_tools(&history, true).await;
            let elapsed = spinner.stop().await;
            ui::render_thought(elapsed);

            let msg = match response {
                Ok(m) => m,
                Err(e) => {
                    ui::render_error(&e.to_string());
                    break;
                }
            };

            // Ruta 1: tool calls nativos
            let native: Vec<(String, Value)> = msg
                .tool_calls
                .unwrap_or_default()
                .into_iter()
                .map(|tc| (tc.function.name, tc.function.arguments))
                .collect();
            if !native.is_empty() {
                for (name, args) in native {
                    if !run_call(name, args, "", &mut seen, &mut history).await {
                        break 'agent;
                    }
                    session::persist(&mut sess, &history);
                }
                continue;
            }

            // Ruta 2: JSON de herramienta embebido en texto
            if let Some(ex) = toolparse::extract(&msg.content) {
                if !ex.prose.is_empty() {
                    ui::render_assistant(&ex.prose);
                }
                for (name, args) in ex.calls {
                    if !run_call(name, args, &ex.prose, &mut seen, &mut history).await {
                        break 'agent;
                    }
                    session::persist(&mut sess, &history);
                }
                continue;
            }

            // Respuesta en texto natural
            if !msg.content.is_empty() {
                ui::render_assistant(&msg.content);
                history.push(json!({ "role": "assistant", "content": msg.content }));
                session::persist(&mut sess, &history);
            }
            break;
        }
    }

    // ── Despedida: el id solo se muestra si de verdad se guardó algo ───────
    ui::render_info("Closing MedCore-CLI. See you next time!");
    if session::is_saved(&sess.id) {
        println!("{}", ui::p(format!("Session saved: {}", sess.id), ui::DIM));
        println!("{}", ui::p(format!("To resume: medcore-cli --resume {}", sess.id), ui::DIM));
    }
}
