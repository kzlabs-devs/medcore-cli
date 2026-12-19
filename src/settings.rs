//! Ajustes de sesión que cambian en caliente: nivel de esfuerzo (Effort) y
//! cómo se traduce al parámetro `think` de Ollama según el modelo.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effort {
    Low,
    Medium,
    High,
}

impl Effort {
    pub const ALL: [Effort; 3] = [Effort::Low, Effort::Medium, Effort::High];

    pub fn label(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
        }
    }

    pub fn desc(self) -> &'static str {
        match self {
            Effort::Low => "Faster responses, lighter reasoning – great for simpler tasks",
            Effort::Medium => "Balanced speed and reasoning – the default for everyday tasks",
            Effort::High => "Deeper reasoning, slower responses – best for complex problems",
        }
    }

    pub fn idx(self) -> usize {
        self as usize
    }

    pub fn prev(self) -> Effort {
        Effort::ALL[self.idx().saturating_sub(1)]
    }

    pub fn next(self) -> Effort {
        Effort::ALL[(self.idx() + 1).min(2)]
    }
}

/// Qué admite el modelo actual como `think` (lo informa /api/show -> thinking.values)
#[derive(Clone, Debug, PartialEq)]
pub enum Think {
    /// El modelo no razona o no expone control: no se envía `think`
    Unsupported,
    /// Solo encendido/apagado (true / false)
    OnOff,
    /// Niveles con nombre, p. ej. ["low","medium","high"] en gpt-oss
    Levels(Vec<String>),
}

static EFFORT: AtomicU8 = AtomicU8::new(1); // medium
static THINK: Mutex<Think> = Mutex::new(Think::Unsupported);

pub fn effort() -> Effort {
    Effort::ALL[(EFFORT.load(Ordering::Relaxed) as usize).min(2)]
}

pub fn set_effort(e: Effort) {
    EFFORT.store(e.idx() as u8, Ordering::Relaxed);
}

pub fn set_think(t: Think) {
    *THINK.lock().unwrap_or_else(|e| e.into_inner()) = t;
}

/// Texto del pie derecho: "modelo · effort"
pub fn status(model: &str) -> String {
    format!("{} · {}", model, effort().label())
}

/// Valor para el campo `think` del cuerpo de /api/chat (None = no enviar el campo).
///
/// * niveles con nombre -> "low" | "medium" | "high" (si el modelo lo admite)
/// * on/off             -> low = false · medium = por defecto del modelo · high = true
/// * sin soporte        -> no se envía
#[allow(dead_code)] // lo usa ollama.rs al armar la petición
pub fn think_param() -> Option<Value> {
    let think = THINK.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match think {
        Think::Unsupported => None,
        Think::OnOff => match effort() {
            Effort::Low => Some(json!(false)),
            Effort::Medium => None,
            Effort::High => Some(json!(true)),
        },
        Think::Levels(levels) => {
            let want = effort().label();
            levels.iter().any(|l| l == want).then(|| json!(want))
        }
    }
}

// ──────────────────────────────── EffortFromStr (para deserializar sesiones) ──

/// Wrapper para parsear un &str guardado en sesión de vuelta a Effort.
/// Uso: `"medium".parse::<EffortFromStr>().map(|e| e.0)`.
pub struct EffortFromStr(pub Effort);

impl std::str::FromStr for EffortFromStr {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "low" => Ok(EffortFromStr(Effort::Low)),
            "medium" => Ok(EffortFromStr(Effort::Medium)),
            "high" => Ok(EffortFromStr(Effort::High)),
            _ => Err(()),
        }
    }
}
