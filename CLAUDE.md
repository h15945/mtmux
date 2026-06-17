# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

`mtmux` — a minimal terminal multiplexer in Rust. Single binary (`src/`) plus one companion script (`bin/mtmux-claude-tree`). Core stack: `crossterm` (input/terminal), `portable-pty` (PTY), `vt100` (terminal emulation), `toml` (config), `anyhow` (errors).

## Build & install

- Build: `cargo build --release`
- Install: `./install.sh` (builds + copies binary to `~/.local/bin/mtmux`; override with `INSTALL_DIR=/usr/local/bin ./install.sh`). `install.sh` also seeds `~/.config/mtmux/config.toml` from `config.toml.example`.

## Verifying changes

No test suite exists. Verify by building, then driving the binary headlessly with env overrides (it requires a real TTY interactively, but these let it run non-interactively):

- `MTMUX_SIZE="cols,rows"` — force terminal size for headless runs
- `MTMUX_CWD=/path` — start in a given directory
- `MTMUX_CONFIG=/path/to/config.toml` — point at an alternate config

## Gotchas

- **macOS only** — live cwd detection (`src/detect.rs`) shells out to `ps`/`lsof` and is hardcoded for macOS. Other modules may be portable but are untested elsewhere.
- Terminal must map Option→Meta for Alt shortcuts (Ghostty: `macos-option-as-alt = true`; Terminal.app: "Use option as meta key").
- `bin/mtmux-claude-tree` needs **Python 3.11+** (uses stdlib `tomllib`) and reads `~/.claude/projects/*/**.jsonl`.

## Config

User config lives at `~/.config/mtmux/config.toml` (respects `$XDG_CONFIG_HOME`; `MTMUX_CONFIG` overrides). `config.toml.example` is the canonical template — keep it in sync when adding/changing options. Config parsing degrades gracefully: a bad value warns and falls back to default rather than aborting (`src/config.rs`). Sections: `[keys]` (format `"mod+key"`, mods alt/ctrl/shift stackable; `""` disables a binding), `[general]` (scroll_lines, scrollback, shell), `[theme]` (colors as named / `idx:N` / `#RRGGBB`), `[claude] command` (token array, **no shell aliases**; default `["claude"]`).

## Claude integration

`Alt+f` / right-click on a tab running `claude` forks it via `<[claude].command> --continue --fork-session`; on a non-claude tab it falls back to cloning a shell. `mtmux-claude-tree` reads `[claude].command` to resume sessions and builds fork trees from `forkedFrom.sessionId` / `fork-context-ref.parentSessionId` in the session JSONL.

## Conventions

- Code comments, doc comments, and many identifiers are in **Chinese** — match this when editing existing modules.
- Commit messages: `mtmux: <中文描述>` (see `git log`), Chinese, concise.
- No rustfmt/clippy config — standard Rust formatting; errors via `anyhow::Result`.
