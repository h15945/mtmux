# mtmux

[简体中文](README.md) | **English**

A multi-session manager built for Claude: manage sessions as tabs, bundled with a Claude session-tree tool.

![Demo](docs/demo.gif)

## Quick start

Download the prebuilt release for your architecture, unzip it, and run the bundled `install.sh` — no cargo/rust required.

### Requirements

- **macOS**.
- **python3 ≥ 3.11** (optional): needed only for the session-tree tool `mtmux-claude-tree`.

### Install

Pick the package matching your CPU (`uname -m`: `arm64` → Apple Silicon, `x86_64` → Intel):

- `mtmux-<version>-darwin-arm64.zip` (Apple Silicon)
- `mtmux-<version>-darwin-x86_64.zip` (Intel)

```bash
unzip mtmux-<version>-darwin-<arch>.zip
cd mtmux-<version>-darwin-<arch>
./install.sh                              # installs to ~/.local/bin
INSTALL_DIR=/usr/local/bin ./install.sh   # custom install dir
```

## Launch

In your terminal (Ghostty / Terminal.app, etc.) run:

```bash
mtmux                 # first session runs $SHELL in the current directory
mtmux claude          # first session runs claude directly
MTMUX_CWD=/path mtmux  # start in a given directory
```

## Mouse

- Click a tab to switch, click `+` to create, right-click a tab for the menu, scroll to scroll back; mouse events are also forwarded to the current session (e.g. claude's mouse features).
- **Copying text**: while mouse reporting is on, **hold Shift and drag** to select/copy; or press **`Alt+m`** to turn mouse reporting off (status bar shows `[MOUSE OFF]`) and drag to select directly, then press `Alt+m` again to restore.

## Shortcuts

> Your terminal must treat **Option as Meta**, or the Alt shortcuts won't work: in Ghostty set `macos-option-as-alt = true`; in Terminal.app check "Use Option as Meta key".

Shortcuts can be customized in the config file — see the [Config](#config) section.

| Key | Action |
|---|---|
| `Alt+q` | **Quit** (the only quit key) |
| `Alt+t` | New session (starts a shell) |
| `Alt+w` | Close current session (closing the last one quits) |
| `Alt+1`…`Alt+9` | Switch to the Nth session |
| `Alt+h` / `Alt+l` | Previous / next session |
| `Alt+,` | Rename current session (type → Enter to confirm / Esc to cancel) |
| `Alt+d` | **Clone shell**: open a new shell in the current tab's live directory |
| `Alt+f` | **Fork claude session**: branch a new session off the current claude session and open it in a new tab |
| `Alt+m` | **Mouse toggle**: turn mouse reporting off so you can copy text with the terminal's native selection (status bar shows `[MOUSE OFF]`); press again to restore |
| Other keys | Forwarded to the current session (including `Ctrl+q` — it is not a quit key) |


## Fork claude session

Press `Alt+f` (or right-click → "Fork claude session"): branch a new session off the current claude session and open it in a new tab.

- **Prerequisite**: the current tab must be in a claude session.
- **How it works**: reads `/status` to get the session info, then calls `/branch` to create the new session.
- **Caveat**: `/status` may interrupt claude's current output, so do it while the session is idle; a prompt is shown during the operation — just follow it.

## mtmux-claude-tree (browse / jump to sessions)

View all Claude sessions as a tree (indented by fork parent/child/grandchild), with interactive jumping:

```bash
mtmux-claude-tree           # group by project, list all sessions as a tree
mtmux-claude-tree -i        # interactive select (↑↓/mouse), Enter to open (claude --resume)
mtmux-claude-tree -c        # current directory only (add -R to include subdirectories)
mtmux-claude-tree -f        # only trees that contain a fork
mtmux-claude-tree -h        # all options
```

The claude command used for jumping also reads `[claude].command` (falls back to `claude` if unset).

## Build from source / development

Development or building it yourself additionally requires **Rust / cargo** (end users don't need it).

```bash
git clone <repo> && cd mtmux
./install.sh                              # cargo build --release + install to ~/.local/bin
INSTALL_DIR=/usr/local/bin ./install.sh   # custom install dir
```

The repo-root `install.sh` runs `cargo build --release` before installing — this is **not** the same as the pure-copy `install.sh` bundled inside the release zip.

### Build release packages

`./publish.sh` (cross-)compiles per architecture and builds zips into `dist/`:

- `dist/mtmux-<version>-darwin-arm64.zip` (Apple Silicon)
- `dist/mtmux-<version>-darwin-x86_64.zip` (Intel)

Each zip contains the architecture-specific `mtmux` binary / `mtmux-claude-tree` / `config.toml.example` / `README.md` / the pure-copy `install.sh`. You can produce both from any Mac (the script runs `rustup target add` automatically; an architecture that can't be added or fails to build is skipped with a warning, without affecting the others). End users just unzip → `cd` into the directory → `./install.sh`, with no cargo needed.

## Config

The config file lives at `~/.config/mtmux/config.toml` (respects `$XDG_CONFIG_HOME`; `MTMUX_CONFIG` overrides the path).
**Every key is optional — omitting it uses the default, and parse errors don't crash** (a bad value warns and falls back to the default). See `config.toml.example` for the full template. Options:

- **Shortcuts** `[keys]`: quit / new_tab / close_tab / prev_tab / next_tab / rename_tab / clone_shell / clone_claude / toggle_mouse,
  each a `"mod+key"` value (mod = alt/ctrl/shift, stackable; key = a single char / comma / period / space);
  `switch_mod` sets the modifier for switching tabs (default alt → `alt+1..9`). Set clone_shell/clone_claude to an empty string `""` to disable that shortcut (right-click menu only).
- **`[general]`**: `scroll_lines` (lines per scroll step), `scrollback` (scrollback buffer lines), `shell` (default shell).
- **`[theme]`**: colors for the tab bar / hints / menu; values are named colors / `idx:N` / `#RRGGBB`, empty = keep default.
- **`[claude] command`**: the claude launch command, as an **array** (one token per element, **no shell aliases**).
  Example: `command = ["claude", "--permission-mode", "acceptEdits"]`. Default `["claude"]`.

> Changing the config requires **restarting mtmux** to take effect (no hot reload).
