//! Slash command registry (`/`).

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Exit,
    Context,
    Clear,
    Resume,
    Effort,
    Compact,
    Model,
    Help,
}

pub struct CmdInfo {
    pub cmd: Cmd,
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub desc: &'static str,
}

impl CmdInfo {
    pub fn label(&self) -> String {
        if self.aliases.is_empty() {
            format!("/{}", self.name)
        } else {
            format!("/{} ({})", self.name, self.aliases.join(", "))
        }
    }

    fn starts_with(&self, q: &str) -> bool {
        self.name.starts_with(q) || self.aliases.iter().any(|a| a.starts_with(q))
    }

    fn contains(&self, q: &str) -> bool {
        self.name.contains(q) || self.aliases.iter().any(|a| a.contains(q))
    }
}

pub const COMMANDS: &[CmdInfo] = &[
    CmdInfo { cmd: Cmd::Exit, name: "exit", aliases: &["quit"], desc: "Exit MedCore-CLI" },
    CmdInfo { cmd: Cmd::Context, name: "context", aliases: &["tokens"], desc: "Show context window & token usage" },
    CmdInfo { cmd: Cmd::Clear, name: "clear", aliases: &["new"], desc: "Clear conversation and start fresh" },
    CmdInfo { cmd: Cmd::Resume, name: "resume", aliases: &["switch"], desc: "Resume or switch saved sessions" },
    CmdInfo { cmd: Cmd::Effort, name: "effort", aliases: &[], desc: "Adjust reasoning effort level" },
    CmdInfo { cmd: Cmd::Compact, name: "compact", aliases: &[], desc: "Compact history to free context" },
    CmdInfo { cmd: Cmd::Model, name: "model", aliases: &[], desc: "Inspect or switch Ollama model" },
    CmdInfo { cmd: Cmd::Help, name: "help", aliases: &[], desc: "Show help and keyboard shortcuts" },
];

pub fn info(cmd: Cmd) -> &'static CmdInfo {
    COMMANDS.iter().find(|c| c.cmd == cmd).expect("every Cmd is registered")
}

pub fn filter(q: &str) -> Vec<&'static CmdInfo> {
    let q = q.to_lowercase();
    if q.is_empty() {
        return COMMANDS.iter().collect();
    }
    let mut out: Vec<&'static CmdInfo> = COMMANDS.iter().filter(|c| c.starts_with(&q)).collect();
    out.extend(COMMANDS.iter().filter(|c| !c.starts_with(&q) && c.contains(&q)));
    out
}

pub fn resolve(token: &str) -> Option<&'static CmdInfo> {
    let t = token.strip_prefix('/')?.to_lowercase();
    COMMANDS.iter().find(|c| c.name == t || c.aliases.contains(&t.as_str()))
}
