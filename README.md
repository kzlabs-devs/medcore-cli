<p align="center">
  <img src="./assets/kzlabs_logo.png" alt="Kaze Labs — MedCore-CLI" width="64" height="64" />
</p>

<h1 align="center">MedCore-CLI</h1>

<p align="center">
  <b>100% offline biomedical terminal assistant written in Rust, powered by Ollama &amp; MedGemma 2.</b><br/>
  Private local inference. Truecolor half-block emblem. Segmented ENIG Gold LED wave spinner.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-1.0.0-D4A034?style=flat-square&labelColor=09090B" alt="Version 1.0.0" />
  <img src="https://img.shields.io/badge/rust-2021-F4F4F5?style=flat-square&labelColor=09090B" alt="Rust 2021" />
  <img src="https://img.shields.io/badge/model-medgemma2%3Ae4b-D4A034?style=flat-square&labelColor=09090B" alt="MedGemma 2" />
  <img src="https://img.shields.io/badge/privacy-100%25%20offline-D4A034?style=flat-square&labelColor=09090B" alt="100% Offline" />
  <img src="https://img.shields.io/badge/license-MIT-A1A1AA?style=flat-square&labelColor=09090B" alt="MIT License" />
</p>

---

> **Intended Use Disclaimer:** MedCore-CLI is a developer and biomedical research utility built on top of Google's open **MedGemma 2** model — **not a certified clinical diagnosis or patient-management tool**. Outputs must be independently verified by qualified professionals.

---

## Live Preview

<p align="center">
  <img src="./docs/medcore_header.png" alt="MedCore-CLI header with Kaze Labs half-block emblem and ENIG Gold LED spinner" width="100%" />
</p>

| Context Usage (`/context`) | Offline Response (`medgemma2:e4b · low` — 19s) |
| :---: | :---: |
| <img src="./docs/medcore_context.png" alt="MedCore-CLI /context usage grid" width="100%" /> | <img src="./docs/medcore_response.png" alt="MedCore-CLI structured biomedical response" width="100%" /> |

---

## Features

- **100% Offline Local Inference:** Connects directly to your local **Ollama** runtime (`medgemma2:e4b` by default — 128K context, text + image/audio-ready model family).
- **Stealth Black & ENIG Gold Terminal UI (`crossterm`):**
  - Kaze Labs emblem rendered in truecolor **Unicode half-blocks (`▀ ▄ █`)**.
  - **16-segment ENIG Gold LED wave spinner** (`▪`) with elapsed timer while the model reasons.
  - Syntax-highlighted Markdown and Unicode table rendering (`pulldown-cmark` + `syntect`).
- **Observed Local Timing (`medgemma2:e4b`):**
  - Cold start (model load): `~163s`
  - Warm (`medium` effort): `~41s`
  - Warm (`low` effort): **`~19s`** for a full structured multi-section biomedical answer
- **Developer & Biomedical Workflow Commands:**
  - `/model` — inspect or switch installed Ollama models live.
  - `/effort` — toggle reasoning effort (`low` / `medium` / `high`).
  - `/context` — inspect token usage and context window health (`358 tokens` system prompt).
  - `/resume` — browse and resume saved local sessions (`.medcore/sessions/`).
  - `/clear` — start a fresh conversation.
  - `/help` & `/exit` (`quit`).
- **Optional Custom Profile:** Place a `MEDCORE.md` file in any project directory to append custom domain instructions to the default biomedical system prompt.
- **Zero Telemetry / Zero Hardcoded Secrets:** All session logs stay strictly local inside `~/.medcore/sessions/` (overridable via `MEDCORE_SESSIONS_DIR`).

---

## Quick Start

### 1. Pull `medgemma2:e4b` in Ollama

```bash
ollama pull medgemma2:e4b
```

*(Optionally pull `medgemma2:26b` on higher-VRAM workstations.)*

### 2. Build & Run

```bash
git clone https://github.com/kzlabs-devs/medcore-cli.git
cd medcore-cli
cargo build --release
./target/release/medcore-cli
```

Pass any alternate model or resume a saved session:

```bash
medcore-cli medgemma2:26b
medcore-cli --resume <session-id>
```

---

## Roadmap

- [ ] Finish `/compact` history summarization command.
- [ ] Export / save answers directly to Markdown files (`.md`).
- [ ] **Medical imaging / vision input** leveraging `medgemma2`'s multimodal support (ECG, X-ray, ultrasound, dermatology).
- [ ] Optional audio dictation workflow (`medgemma2:e4b`).

---

## Project Structure

```text
medcore-cli/
├── assets/kzlabs_logo.png   # Kaze Labs brand mark (PNG)
├── docs/                    # Terminal screenshots
├── src/
│   ├── main.rs              # CLI entry point, event loop, tool orchestration
│   ├── ui.rs                # Half-block logo, LED wave spinner, truecolor renderer
│   ├── identity.rs          # Biomedical system prompt + optional MEDCORE.md loader
│   ├── ollama.rs            # Local Ollama streaming HTTP client
│   ├── commands.rs          # Slash command registry
│   ├── session.rs           # Local session persistence (.medcore/sessions)
│   ├── context.rs           # Token accounting & context helpers
│   ├── md.rs                # Terminal Markdown, tables & syntax highlighting
│   ├── input.rs             # Interactive line editor & history
│   ├── models.rs            # Ollama model discovery
│   ├── settings.rs          # Reasoning effort / think mapping
│   ├── tools.rs             # Local workspace tools
│   ├── toolparse.rs         # Structured tool-call parser
│   └── gemini.rs            # Optional BYOK profile loader (disabled offline)
├── Cargo.toml
└── LICENSE
```

---

## License

MIT — © 2026 **Kaze Labs**
