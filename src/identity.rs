//! Dynamic profile loader for MedCore-CLI.
//! Defaults to a clean offline biomedical research & engineering assistant prompt.
//! Optionally loads a local `MEDCORE.md` from the current directory (or ancestors).

use std::fs;
use std::path::{Path, PathBuf};

/// Active assistant profile for the session.
#[derive(Clone, Debug)]
pub struct ActiveIdentity {
    pub name: String,
    pub is_agent: bool,
    pub system_prompt: String,
}

const MEDCORE_SYSTEM_PROMPT: &str = r#"
You are MedCore-CLI, a 100% offline biomedical research, clinical documentation, and technical assistant created by Kaze Labs, running locally on Ollama with MedGemma 2.

Guidelines:
1. Be concise, structured, and grounded in established biomedical and engineering principles.
2. When reasoning over clinical notes, labs, literature, or medical calculations, show step-by-step assumptions and flag missing data clearly.
3. Intended Use Disclaimer: You are a developer and research assistant — NOT a certified diagnostic or clinical decision-making tool. Outputs must be independently verified by qualified professionals.
4. Never fabricate citations, lab values, or patient records.
"#;

const BASE_TOOL_RULES: &str = r#"
─────────────────────────────────────────────────────────────────────────────
# Local Tooling Rules (MedCore-CLI)
You are operating inside a local terminal session with access to authorized workspace tools.
1. Use `read_file` with line ranges for large files.
2. Use `replace_file_content` for surgical edits; reserve `write_file` for new files.
3. Use `grep_search` to locate symbols or text quickly.
4. On Windows PowerShell, chain commands with `;` (never `&&` or `||`).
5. Never expose secrets or transmit local biomedical data outside the machine.
"#;

impl ActiveIdentity {
    pub fn load() -> Self {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

        // Optional local workspace override: MEDCORE.md
        let mut curr: Option<&Path> = Some(&cwd);
        while let Some(dir) = curr {
            let candidate = dir.join("MEDCORE.md");
            if candidate.exists() {
                if let Ok(content) = fs::read_to_string(&candidate) {
                    return Self {
                        name: "MedCore-CLI (Custom Profile)".to_string(),
                        is_agent: true,
                        system_prompt: format!(
                            "{}\n\n# Workspace Profile (MEDCORE.md)\n\n{}\n\n{}",
                            MEDCORE_SYSTEM_PROMPT, content, BASE_TOOL_RULES
                        ),
                    };
                }
            }
            curr = dir.parent();
        }

        Self {
            name: "MedCore-CLI · Biomedical Offline Assistant".to_string(),
            is_agent: false,
            system_prompt: format!("{}\n{}", MEDCORE_SYSTEM_PROMPT, BASE_TOOL_RULES),
        }
    }
}
