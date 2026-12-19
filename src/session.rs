//! Persistencia de sesiones: estructura de datos, almacenamiento JSON e IO a disco.
//! La vista modal interactiva se encuentra en `input::pick_session`.
//!
//! * Folder: `./.medcore/sessions/` if present; otherwise `~/.medcore/sessions/`.
//!   `MEDCORE_SESSIONS_DIR` overrides the storage location.
//!   Al listar se leen la del proyecto y la global.
//! * Guardado atómico (archivo temporal + rename): un Ctrl+C a mitad de escritura
//!   no deja un JSON a medias.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const DEFAULT_TITLE: &str = "Nueva conversación";
const TITLE_WORDS: usize = 7;
const TITLE_MAX: usize = 60;

// ──────────────────────────── Estructura de datos ────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SessionRecord {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub workspace_name: String,
    pub model: String,
    pub effort: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub step_count: usize,
    pub history: Vec<Value>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
}

/// Cabecera ligera para listar: no reserva memoria para el historial
#[derive(Deserialize, Clone, Debug, Default)]
pub struct SessionMeta {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub workspace_name: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(default)]
    pub step_count: usize,
    #[serde(skip)]
    pub path: PathBuf,
}

impl SessionRecord {
    pub fn new(model: &str, effort: &str) -> Self {
        let now = now_unix();
        let cwd = std::env::current_dir()
            .ok()
            .and_then(|p| p.to_str().map(|s| s.to_string()))
            .unwrap_or_default();
        let workspace_name = std::env::current_dir()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| "workspace".to_string());
        Self {
            id: Uuid::new_v4().to_string(),
            title: DEFAULT_TITLE.to_string(),
            cwd,
            workspace_name,
            model: model.to_string(),
            effort: effort.to_string(),
            created_at: now,
            updated_at: now,
            step_count: 0,
            history: vec![],
            provider: None,
            account_id: None,
        }
    }

    /// Genera el título automáticamente desde el primer mensaje de usuario.
    pub fn auto_title_from(&mut self, user_msg: &str) {
        if self.title == DEFAULT_TITLE {
            let mut t = user_msg.split_whitespace().take(TITLE_WORDS).collect::<Vec<_>>().join(" ");
            if t.chars().count() > TITLE_MAX {
                t = t.chars().take(TITLE_MAX - 1).collect::<String>() + "…";
            }
            let mut ch = t.chars();
            if let Some(f) = ch.next() {
                self.title = f.to_uppercase().collect::<String>() + ch.as_str();
            }
        }
    }
}

// ──────────────────────────── Helpers de tiempo ────────────────────────────

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// (año, mes 1-12, día) a partir de días desde 1970-01-01 (UTC); considera bisiestos
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

fn relative_time_at(now: u64, ts: u64) -> String {
    let delta = now.saturating_sub(ts);
    if delta < 60 {
        return "just now".to_string();
    }
    if delta < 3600 {
        return format!("{}m ago", delta / 60);
    }
    if delta < 86400 {
        return format!("{}h ago", delta / 3600);
    }
    let days = delta / 86400;
    if days < 7 {
        return format!("{}d ago", days);
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (y, m, d) = civil_from_days((ts / 86400) as i64);
    let (cy, _, _) = civil_from_days((now / 86400) as i64);
    if y == cy {
        format!("{} {}", MONTHS[(m - 1) as usize], d)
    } else {
        format!("{} {}", MONTHS[(m - 1) as usize], y)
    }
}

/// Formatea un Unix timestamp como "Xm ago", "Xh ago", "Xd ago" o "Oct 16" (fecha en UTC).
pub fn relative_time(ts: u64) -> String {
    relative_time_at(now_unix(), ts)
}

// ──────────────────────────── Rutas de almacenamiento ────────────────────────

fn override_dir() -> Option<PathBuf> {
    std::env::var_os("MEDCORE_SESSIONS_DIR").filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn global_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".medcore").join("sessions")
}

fn local_dir() -> Option<PathBuf> {
    let d = std::env::current_dir().ok()?.join(".medcore").join("sessions");
    d.is_dir().then_some(d)
}

/// Dónde se guardan las conversaciones NUEVAS: la del proyecto si existe, si no la global
pub fn sessions_dir() -> PathBuf {
    override_dir().or_else(local_dir).unwrap_or_else(global_dir)
}

/// Carpetas donde se buscan conversaciones (la del proyecto tiene prioridad)
fn read_dirs() -> Vec<PathBuf> {
    if let Some(o) = override_dir() {
        return vec![o];
    }
    let mut v = Vec::new();
    if let Some(l) = local_dir() {
        v.push(l);
    }
    let g = global_dir();
    if !v.contains(&g) {
        v.push(g);
    }
    v
}

/// Ruta del archivo de una sesión: la existente, o la de la carpeta de escritura si es nueva
fn session_path(id: &str) -> PathBuf {
    let name = format!("{}.json", id);
    read_dirs()
        .into_iter()
        .map(|d| d.join(&name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| sessions_dir().join(name))
}

pub fn is_saved(id: &str) -> bool {
    session_path(id).is_file()
}

fn norm_dir(s: &str) -> String {
    let t = s.replace('\\', "/");
    let t = t.trim_end_matches('/');
    if cfg!(windows) { t.to_lowercase() } else { t.to_string() }
}

/// ¿Es `cwd` el directorio de trabajo actual? (para la pestaña CLI)
pub fn is_current_dir(cwd: &str) -> bool {
    let here = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    !cwd.is_empty() && norm_dir(cwd) == norm_dir(&here)
}

// ──────────────────────────── Carga / Guardado ────────────────────────────

/// Pasos = prompts + respuestas con texto + llamadas a herramientas
pub fn count_steps(history: &[Value]) -> usize {
    history
        .iter()
        .map(|m| match m.get("role").and_then(Value::as_str).unwrap_or("") {
            "user" => 1,
            "assistant" => {
                let text = m.get("content").and_then(Value::as_str).map_or(false, |c| !c.trim().is_empty());
                let calls = m.get("tool_calls").and_then(Value::as_array).map_or(0, Vec::len);
                usize::from(text) + calls
            }
            _ => 0,
        })
        .sum()
}

/// Escribe sin dejar nunca un archivo a medias: temporal + rename
fn write_atomic(path: &Path, record: &SessionRecord) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let data = serde_json::to_vec_pretty(record).map_err(io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &data)?;
    if std::fs::rename(&tmp, path).is_err() {
        // p. ej. antivirus bloqueando el destino en Windows
        let r = std::fs::write(path, &data);
        let _ = std::fs::remove_file(&tmp);
        return r;
    }
    Ok(())
}

/// Persiste la sesión en disco (llamar tras cada paso). Devuelve el error si falla.
pub fn save(record: &mut SessionRecord) -> io::Result<()> {
    record.updated_at = now_unix();
    write_atomic(&session_path(&record.id), record)
}

/// Guarda el estado actual de la conversación. No crea el archivo hasta que existe
/// al menos un prompt del usuario. Avisa una sola vez si el disco falla.
pub fn persist(record: &mut SessionRecord, history: &[Value]) {
    if !history.iter().any(|m| m.get("role").and_then(Value::as_str) == Some("user")) {
        return;
    }
    record.history = history.to_vec();
    record.step_count = count_steps(history);
    if let Err(e) = save(record) {
        static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            crate::ui::render_error(&format!("No se pudo guardar la conversación: {e}"));
        }
    }
}

/// Todas las sesiones (cabeceras) ordenadas por `updated_at` desc.
pub fn list_meta() -> Vec<SessionMeta> {
    let mut out: Vec<SessionMeta> = Vec::new();
    for dir in read_dirs() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let Ok(mut m) = serde_json::from_slice::<SessionMeta>(&bytes) else { continue };
            if m.id.is_empty() || out.iter().any(|o| o.id == m.id) {
                continue;
            }
            m.path = path;
            out.push(m);
        }
    }
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    out
}

/// Carga una sesión desde un archivo.
pub fn load_path(path: &Path) -> io::Result<SessionRecord> {
    let bytes = std::fs::read(path)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

/// Carga una sesión por ID.
pub fn load_by_id(id: &str) -> Option<SessionRecord> {
    load_path(&session_path(id)).ok()
}

/// Busca una sesión por id completo o por prefijo único (para `--resume <id>`).
pub fn find(query: &str) -> Result<SessionRecord, String> {
    let q = query.trim().trim_end_matches(".json");
    if q.is_empty() {
        return Err("Falta el id de la conversación".into());
    }
    if !q.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("Id de conversación no válido: «{q}»"));
    }
    if let Some(r) = load_by_id(q) {
        return Ok(r);
    }
    let ql = q.to_lowercase();
    let hits: Vec<SessionMeta> = list_meta().into_iter().filter(|m| m.id.to_lowercase().starts_with(&ql)).collect();
    match hits.len() {
        0 => Err(format!("No existe la conversación «{q}»")),
        1 => load_path(&hits[0].path).map_err(|e| format!("No se pudo leer la conversación {}: {e}", hits[0].id)),
        n => Err(format!("«{q}» coincide con {n} conversaciones; escribe más caracteres del id")),
    }
}

/// Elimina una sesión por ID.
pub fn delete_by_id(id: &str) -> io::Result<()> {
    std::fs::remove_file(session_path(id))
}

/// Renombra el título de una sesión (no cambia `updated_at`: no la sube al primer puesto).
pub fn rename_session(id: &str, new_title: &str) -> io::Result<()> {
    let path = session_path(id);
    let mut r = load_path(&path)?;
    r.title = new_title.to_string();
    write_atomic(&path, &r)
}

/// Recoge un renombrado hecho desde el selector (F2) para que el siguiente guardado no lo pise.
pub fn refresh_title(record: &mut SessionRecord) {
    if let Ok(bytes) = std::fs::read(session_path(&record.id)) {
        if let Ok(m) = serde_json::from_slice::<SessionMeta>(&bytes) {
            if !m.title.trim().is_empty() {
                record.title = m.title;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fecha_civil_con_bisiestos() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(civil_from_days(20_742), (2026, 10, 16));
    }

    #[test]
    fn tiempo_relativo() {
        let oct16 = 20_742u64 * 86_400; // 2026-10-16 00:00 UTC
        let now = oct16 + 20 * 86_400;
        assert_eq!(relative_time_at(now, now - 20), "just now");
        assert_eq!(relative_time_at(now, now - 5 * 60), "5m ago");
        assert_eq!(relative_time_at(now, now - 5 * 3600), "5h ago");
        assert_eq!(relative_time_at(now, now - 2 * 86_400), "2d ago");
        assert_eq!(relative_time_at(now, oct16 + 3600), "Oct 16");
        assert_eq!(relative_time_at(now, 19_723 * 86_400), "Jan 2024");
    }

    #[test]
    fn titulo_automatico() {
        let mut r = SessionRecord::new("m", "low");
        r.auto_title_from("hola   mundo, esto es una prueba larga de título");
        assert_eq!(r.title, "Hola mundo, esto es una prueba larga");
        r.auto_title_from("otro"); // ya tiene título: no se pisa
        assert_eq!(r.title, "Hola mundo, esto es una prueba larga");
    }

    #[test]
    fn cuenta_pasos() {
        let h = vec![
            json!({"role":"system","content":"s"}),
            json!({"role":"user","content":"a"}),
            json!({"role":"assistant","content":"","tool_calls":[{"function":{"name":"x","arguments":{}}}]}),
            json!({"role":"tool","content":"ok"}),
            json!({"role":"assistant","content":"listo"}),
        ];
        assert_eq!(count_steps(&h), 3);
    }

    #[test]
    fn guardado_atomico_ida_y_vuelta_y_rename() {
        let dir = std::env::temp_dir().join(format!("kz-test-{}", Uuid::new_v4()));
        let path = dir.join("a.json");
        let mut rec = SessionRecord::new("m", "low");
        rec.history = vec![json!({"role":"user","content":"hola ñ € \"q\""})];
        write_atomic(&path, &rec).unwrap();
        write_atomic(&path, &rec).unwrap(); // sobrescribir
        assert_eq!(load_path(&path).unwrap().history, rec.history);
        assert!(!dir.join("a.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ids_con_rutas_se_rechazan() {
        assert!(find("../secreto").is_err());
        assert!(find("a\\b").is_err());
        assert!(find("").is_err());
    }
}
