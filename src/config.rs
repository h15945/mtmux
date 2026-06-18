// 配置:~/.config/mtmux/config.toml(TOML)。缺省即现行行为;**任何坏项回退默认 + 收集 warning,绝不崩**。
// 基于 toml::Value 逐字段提取:单字段类型错/值错只影响该字段,其余照常生效(整体 abort 会殃及合法项)。
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyModifiers};
use crossterm::style::Color;

// ───────────────────────── typed config ─────────────────────────

pub struct Config {
    pub keys: Keybinds,
    pub scroll_lines: usize,
    pub scrollback: usize,
    pub shell: Option<String>,
    pub theme: Theme,
    /// claude 启动命令(数组,一个 token 一元素)。mtmux 复制 claude 会话 与
    /// mtmux-claude-tree resume 共用。默认 ["claude"];坏/空 → 回退默认。
    pub claude_command: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeySpec {
    pub mods: KeyModifiers,
    pub code: KeyCode,
}

pub struct Keybinds {
    pub quit: KeySpec,
    pub new_tab: KeySpec,
    pub close_tab: KeySpec,
    pub prev_tab: KeySpec,
    pub next_tab: KeySpec,
    pub rename_tab: KeySpec,
    /// 复制当前 tab 为新 shell(实时 cwd)。None = 配置留空禁用(只走右键菜单)
    pub clone_shell: Option<KeySpec>,
    /// 复制当前 tab 的 claude 会话(--continue --fork-session);非 claude → 降级为复制 shell。
    /// None = 配置留空禁用(只走右键菜单)
    pub clone_claude: Option<KeySpec>,
    /// 切换 mtmux 鼠标上报开关:关掉后终端接管鼠标→原生选区可持久(用于复制文本),再按切回。
    pub toggle_mouse: KeySpec,
    /// 切第 N 个 tab = switch_mod + 数字
    pub switch_mod: KeyModifiers,
}

impl Default for Keybinds {
    fn default() -> Self {
        let alt = |c| KeySpec {
            mods: KeyModifiers::ALT,
            code: KeyCode::Char(c),
        };
        Keybinds {
            quit: alt('q'),
            new_tab: alt('t'),
            close_tab: alt('w'),
            prev_tab: alt('h'),
            next_tab: alt('l'),
            rename_tab: alt(','),
            clone_shell: Some(alt('d')),
            clone_claude: Some(alt('f')),
            toggle_mouse: alt('m'),
            switch_mod: KeyModifiers::ALT,
        }
    }
}

/// 颜色 None = 保持现行(Reverse / 不设色)。
#[derive(Default)]
pub struct Theme {
    pub tab_active_fg: Option<Color>,
    pub tab_active_bg: Option<Color>,
    pub tab_inactive_fg: Option<Color>,
    pub hint_fg: Option<Color>,
    pub menu_fg: Option<Color>,
    pub menu_bg: Option<Color>,
    pub menu_sel_fg: Option<Color>,
    pub menu_sel_bg: Option<Color>,
}

fn default_theme() -> Theme {
    Theme {
        tab_active_fg: None, // None → Reverse
        tab_active_bg: None,
        tab_inactive_fg: Some(Color::DarkGrey),
        hint_fg: Some(Color::DarkGrey),
        menu_fg: Some(Color::White),
        menu_bg: Some(Color::DarkGrey),
        menu_sel_fg: None, // None → Reverse
        menu_sel_bg: None,
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            keys: Keybinds::default(),
            scroll_lines: 3,
            scrollback: 2000,
            shell: None,
            theme: default_theme(),
            claude_command: vec!["claude".to_string()],
        }
    }
}

// ───────────────────────── load ─────────────────────────

fn config_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("MTMUX_CONFIG") {
        return Some(PathBuf::from(p));
    }
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(x).join("mtmux/config.toml"));
    }
    std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join(".config/mtmux/config.toml"))
}

/// 加载配置。返回 (Config, warnings)。文件不存在/读失败/TOML 失败 → 默认 + warning;
/// 单字段错只回退该字段 + warning,其余生效。
pub fn load() -> (Config, Vec<String>) {
    let mut warns = Vec::new();
    let value = match config_path() {
        Some(p) if p.exists() => match std::fs::read_to_string(&p) {
            Ok(s) => match s.parse::<toml::Value>() {
                Ok(v) => Some(v),
                Err(e) => {
                    warns.push(format!("配置解析失败({}):{e};全部用默认", p.display()));
                    None
                }
            },
            Err(e) => {
                warns.push(format!("配置读取失败:{e};用默认"));
                None
            }
        },
        _ => None,
    };
    (from_value(value, &mut warns), warns)
}

fn from_value(value: Option<toml::Value>, warns: &mut Vec<String>) -> Config {
    let mut cfg = Config::default();
    let Some(value) = value else { return cfg };
    let Some(root) = value.as_table() else {
        warns.push("配置顶层不是表,全部用默认".into());
        return cfg;
    };
    warn_unknown(root, warns);

    // ── keys ──
    let keys = root.get("keys").and_then(|v| v.as_table());
    let d = Keybinds::default();
    cfg.keys = Keybinds {
        quit: key_field(keys, "quit", d.quit, warns),
        new_tab: key_field(keys, "new_tab", d.new_tab, warns),
        close_tab: key_field(keys, "close_tab", d.close_tab, warns),
        prev_tab: key_field(keys, "prev_tab", d.prev_tab, warns),
        next_tab: key_field(keys, "next_tab", d.next_tab, warns),
        rename_tab: key_field(keys, "rename_tab", d.rename_tab, warns),
        clone_shell: key_field_opt(keys, "clone_shell", d.clone_shell, warns),
        clone_claude: key_field_opt(keys, "clone_claude", d.clone_claude, warns),
        toggle_mouse: key_field(keys, "toggle_mouse", d.toggle_mouse, warns),
        switch_mod: match get_str(keys, "switch_mod", "keys", warns) {
            None => d.switch_mod,
            Some(s) => parse_mods(&s).unwrap_or_else(|e| {
                warns.push(format!("keys.switch_mod 无效({e});用默认 alt"));
                d.switch_mod
            }),
        },
    };

    // ── general ──
    let general = root.get("general").and_then(|v| v.as_table());
    cfg.scroll_lines = get_int_ranged(general, "scroll_lines", "general", 3, 1, 1000, warns);
    cfg.scrollback = get_int_ranged(general, "scrollback", "general", 2000, 0, 100_000, warns);
    if let Some(s) = get_str(general, "shell", "general", warns) {
        let s = s.trim();
        if !s.is_empty() {
            cfg.shell = Some(s.to_string());
        }
    }

    // ── theme ──(无效色回退该字段默认,不是 None;留空才是 None=反显)
    let theme = root.get("theme").and_then(|v| v.as_table());
    let dt = default_theme();
    cfg.theme = Theme {
        tab_active_fg: col(theme, "tab_active_fg", dt.tab_active_fg, warns),
        tab_active_bg: col(theme, "tab_active_bg", dt.tab_active_bg, warns),
        tab_inactive_fg: col(theme, "tab_inactive_fg", dt.tab_inactive_fg, warns),
        hint_fg: col(theme, "hint_fg", dt.hint_fg, warns),
        menu_fg: col(theme, "menu_fg", dt.menu_fg, warns),
        menu_bg: col(theme, "menu_bg", dt.menu_bg, warns),
        menu_sel_fg: col(theme, "menu_sel_fg", dt.menu_sel_fg, warns),
        menu_sel_bg: col(theme, "menu_sel_bg", dt.menu_sel_bg, warns),
    };

    // ── claude ──(命令数组;缺失/非数组/空/含非字符串 → 默认 ["claude"])
    let claude = root.get("claude").and_then(|v| v.as_table());
    if let Some(cmd) = get_str_array(claude, "command", "claude", warns) {
        cfg.claude_command = cmd;
    }

    cfg
}

// ───────────────────────── field extractors ─────────────────────────

fn known_segments() -> [(&'static str, &'static [&'static str]); 4] {
    [
        (
            "keys",
            &[
                "quit", "new_tab", "close_tab", "prev_tab", "next_tab", "rename_tab",
                "clone_shell", "clone_claude", "toggle_mouse", "switch_mod",
            ],
        ),
        ("general", &["scroll_lines", "scrollback", "shell"]),
        (
            "theme",
            &[
                "tab_active_fg", "tab_active_bg", "tab_inactive_fg", "hint_fg",
                "menu_fg", "menu_bg", "menu_sel_fg", "menu_sel_bg",
            ],
        ),
        ("claude", &["command"]),
    ]
}

/// 对未知段/字段、以及"已知段写成非表"补 warning(已知项仍正常生效)。
fn warn_unknown(root: &toml::Table, warns: &mut Vec<String>) {
    let known = known_segments();
    for (seg, v) in root {
        match known.iter().find(|(n, _)| n == seg) {
            None => warns.push(format!("配置未知段 [{seg}],已忽略")),
            Some((_, fields)) => match v.as_table() {
                Some(sub) => {
                    for fk in sub.keys() {
                        if !fields.contains(&fk.as_str()) {
                            warns.push(format!("配置未知项 {seg}.{fk},已忽略"));
                        }
                    }
                }
                None => warns.push(format!("配置 [{seg}] 应为表,已忽略")),
            },
        }
    }
}

/// 取字符串字段:缺失→None(用默认);类型错→warning+None(用默认)。
fn get_str(table: Option<&toml::Table>, key: &str, seg: &str, warns: &mut Vec<String>) -> Option<String> {
    let v = table?.get(key)?;
    match v.as_str() {
        Some(s) => Some(s.to_string()),
        None => {
            warns.push(format!("{seg}.{key} 应为字符串,忽略"));
            None
        }
    }
}

/// 取字符串数组字段:缺失→None(用默认);非数组/空数组/含非字符串元素→warning+None(用默认)。
/// 用于 [claude].command —— 要求一个 token 一个元素、至少一项、全为字符串。
fn get_str_array(table: Option<&toml::Table>, key: &str, seg: &str, warns: &mut Vec<String>) -> Option<Vec<String>> {
    let v = table?.get(key)?;
    let arr = match v.as_array() {
        Some(a) => a,
        None => {
            warns.push(format!("{seg}.{key} 应为字符串数组,忽略"));
            return None;
        }
    };
    if arr.is_empty() {
        warns.push(format!("{seg}.{key} 为空数组,用默认"));
        return None;
    }
    let mut out = Vec::with_capacity(arr.len());
    for e in arr {
        match e.as_str() {
            Some(s) if !s.trim().is_empty() => out.push(s.to_string()),
            Some(_) => {
                warns.push(format!("{seg}.{key} 含空字符串元素,用默认"));
                return None;
            }
            None => {
                warns.push(format!("{seg}.{key} 含非字符串元素,用默认"));
                return None;
            }
        }
    }
    Some(out)
}

fn get_int(table: Option<&toml::Table>, key: &str, seg: &str, warns: &mut Vec<String>) -> Option<i64> {
    let v = table?.get(key)?;
    match v.as_integer() {
        Some(n) => Some(n),
        None => {
            warns.push(format!("{seg}.{key} 应为整数,忽略"));
            None
        }
    }
}

/// 取整数字段并做范围校验:缺失/类型错/越界 → 默认 + warning(越界守内存,如 scrollback 上限)。
fn get_int_ranged(
    table: Option<&toml::Table>,
    key: &str,
    seg: &str,
    default: usize,
    min: i64,
    max: i64,
    warns: &mut Vec<String>,
) -> usize {
    match get_int(table, key, seg, warns) {
        None => default, // 缺失 / 类型错(get_int 已 warn)→ 默认
        Some(n) if n < min || n > max => {
            warns.push(format!("{seg}.{key}={n} 超出范围 [{min},{max}],用默认 {default}"));
            default
        }
        Some(n) => n as usize, // 已在 [min,max] 且 min>=0 → 转 usize 安全
    }
}

fn key_field(table: Option<&toml::Table>, key: &str, dflt: KeySpec, warns: &mut Vec<String>) -> KeySpec {
    match get_str(table, key, "keys", warns) {
        None => dflt,
        Some(s) => parse_keyspec(&s).unwrap_or_else(|e| {
            warns.push(format!("keys.{key} 无效({e});用默认"));
            dflt
        }),
    }
}

/// 可禁用的快捷键:缺失→默认;显式留空("")→None(禁用,只走右键菜单,无 warning);
/// 非空但无效→默认 + warning。
fn key_field_opt(
    table: Option<&toml::Table>,
    key: &str,
    dflt: Option<KeySpec>,
    warns: &mut Vec<String>,
) -> Option<KeySpec> {
    match get_str(table, key, "keys", warns) {
        None => dflt,
        Some(s) if s.trim().is_empty() => None,
        Some(s) => match parse_keyspec(&s) {
            Ok(k) => Some(k),
            Err(e) => {
                warns.push(format!("keys.{key} 无效({e});用默认"));
                dflt
            }
        },
    }
}

/// 颜色字段:缺失/类型错→默认;留空("")→None(显式清色,反显/无色);无效值→默认 + warning。
fn col(table: Option<&toml::Table>, key: &str, dflt: Option<Color>, warns: &mut Vec<String>) -> Option<Color> {
    match get_str(table, key, "theme", warns) {
        None => dflt,
        Some(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                parse_color_value(t).or_else(|| {
                    warns.push(format!("theme.{key} 未知颜色 '{t}',用默认"));
                    dflt
                })
            }
        }
    }
}

// ───────────────────────── parsers ─────────────────────────

/// "alt+q" / "ctrl+shift+x" / "alt+," → KeySpec。
pub fn parse_keyspec(s: &str) -> Result<KeySpec, String> {
    let parts: Vec<&str> = s.split('+').map(|p| p.trim()).collect();
    if parts.iter().any(|p| p.is_empty()) {
        return Err(format!("keyspec '{s}' 含空段(多余的 '+' 或缺键)"));
    }
    let (key_part, mod_parts) = parts.split_last().unwrap(); // split('+') 至少 1 段
    let mut mods = KeyModifiers::NONE;
    for m in mod_parts {
        mods |= parse_one_mod(m)?;
    }
    Ok(KeySpec {
        mods,
        code: parse_keycode(key_part)?,
    })
}

/// "alt" / "ctrl+shift" → 仅修饰键(用于 switch_mod)。
pub fn parse_mods(s: &str) -> Result<KeyModifiers, String> {
    let parts: Vec<&str> = s.split('+').map(|p| p.trim()).collect();
    if parts.iter().any(|p| p.is_empty()) {
        return Err(format!("修饰键 '{s}' 含空段"));
    }
    let mut mods = KeyModifiers::NONE;
    for m in &parts {
        mods |= parse_one_mod(m)?;
    }
    if mods.is_empty() {
        return Err("无修饰键".into());
    }
    Ok(mods)
}

fn parse_one_mod(m: &str) -> Result<KeyModifiers, String> {
    match m.to_lowercase().as_str() {
        "alt" | "meta" | "opt" | "option" => Ok(KeyModifiers::ALT),
        "ctrl" | "control" => Ok(KeyModifiers::CONTROL),
        "shift" => Ok(KeyModifiers::SHIFT),
        other => Err(format!("未知修饰键 '{other}'")),
    }
}

fn parse_keycode(k: &str) -> Result<KeyCode, String> {
    match k.to_lowercase().as_str() {
        "comma" | "," => Ok(KeyCode::Char(',')),
        "space" => Ok(KeyCode::Char(' ')),
        "period" | "." => Ok(KeyCode::Char('.')),
        _ => {
            let chars: Vec<char> = k.chars().collect();
            if chars.len() == 1 {
                Ok(KeyCode::Char(chars[0].to_ascii_lowercase()))
            } else {
                Err(format!("不支持的键 '{k}'(只支持单字符/comma/space/period)"))
            }
        }
    }
}

/// "#RRGGBB" / "idx:N" / 命名色 → Some;无效 → None(由 col 决定回退默认 + warning)。
fn parse_color_value(s: &str) -> Option<Color> {
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 {
            if let Ok(n) = u32::from_str_radix(hex, 16) {
                return Some(Color::Rgb {
                    r: (n >> 16) as u8,
                    g: (n >> 8) as u8,
                    b: n as u8,
                });
            }
        }
        return None;
    }
    if let Some(idx) = s.strip_prefix("idx:") {
        return idx.trim().parse::<u8>().ok().map(Color::AnsiValue);
    }
    match s.to_lowercase().as_str() {
        "black" => Some(Color::Black),
        "red" => Some(Color::DarkRed),
        "green" => Some(Color::DarkGreen),
        "yellow" => Some(Color::DarkYellow),
        "blue" => Some(Color::DarkBlue),
        "magenta" => Some(Color::DarkMagenta),
        "cyan" => Some(Color::DarkCyan),
        "white" => Some(Color::White),
        "grey" | "gray" => Some(Color::Grey),
        "darkgrey" | "darkgray" => Some(Color::DarkGrey),
        "brightred" => Some(Color::Red),
        "brightgreen" => Some(Color::Green),
        "brightblue" => Some(Color::Blue),
        "reset" | "default" => Some(Color::Reset),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyspec_parsing() {
        let q = parse_keyspec("alt+q").unwrap();
        assert_eq!(q.mods, KeyModifiers::ALT);
        assert_eq!(q.code, KeyCode::Char('q'));
        let cs = parse_keyspec("ctrl+shift+x").unwrap();
        assert_eq!(cs.mods, KeyModifiers::CONTROL | KeyModifiers::SHIFT);
        assert_eq!(cs.code, KeyCode::Char('x'));
        assert_eq!(parse_keyspec("alt+,").unwrap().code, KeyCode::Char(','));
        assert_eq!(parse_keyspec("alt+Q").unwrap().code, KeyCode::Char('q'));
        assert!(parse_keyspec("alt+f1").is_err());
        assert!(parse_keyspec("bogus+q").is_err());
        assert!(parse_keyspec("alt++q").is_err());
        assert!(parse_keyspec("alt+").is_err());
        assert!(parse_keyspec("").is_err());
    }

    #[test]
    fn mods_parsing() {
        assert_eq!(parse_mods("alt").unwrap(), KeyModifiers::ALT);
        assert_eq!(parse_mods("ctrl").unwrap(), KeyModifiers::CONTROL);
        assert!(parse_mods("").is_err());
        assert!(parse_mods("alt+").is_err());
    }

    #[test]
    fn color_parsing() {
        assert_eq!(parse_color_value("white"), Some(Color::White));
        assert_eq!(parse_color_value("idx:5"), Some(Color::AnsiValue(5)));
        assert_eq!(
            parse_color_value("#ff8800"),
            Some(Color::Rgb { r: 255, g: 136, b: 0 })
        );
        assert_eq!(parse_color_value("nosuchcolor"), None);
        assert_eq!(parse_color_value("idx:999"), None);
        assert_eq!(parse_color_value("#xyzxyz"), None);
    }

    #[test]
    fn defaults_match_current_behavior() {
        let c = Config::default();
        assert_eq!(c.scroll_lines, 3);
        assert_eq!(c.scrollback, 2000);
        assert_eq!(c.keys.quit.code, KeyCode::Char('q'));
        assert_eq!(c.keys.switch_mod, KeyModifiers::ALT);
        assert_eq!(c.theme.tab_active_fg, None);
        assert_eq!(c.theme.tab_inactive_fg, Some(Color::DarkGrey));
        // 新增:复制键默认 alt+d / alt+f;claude 命令默认 ["claude"]
        assert_eq!(c.keys.clone_shell, Some(KeySpec { mods: KeyModifiers::ALT, code: KeyCode::Char('d') }));
        assert_eq!(c.keys.clone_claude, Some(KeySpec { mods: KeyModifiers::ALT, code: KeyCode::Char('f') }));
        assert_eq!(c.claude_command, vec!["claude".to_string()]);
    }

    #[test]
    fn clone_key_empty_disables() {
        // 显式留空 → None(禁用);坏值 → 默认 + warning;缺失 → 默认
        let s = "[keys]\nclone_shell = \"\"\nclone_claude = \"bogus+x\"\n";
        let mut w = Vec::new();
        let c = from_value(Some(s.parse().unwrap()), &mut w);
        assert_eq!(c.keys.clone_shell, None); // 留空禁用
        assert_eq!(c.keys.clone_claude, Some(KeySpec { mods: KeyModifiers::ALT, code: KeyCode::Char('f') })); // 坏 → 默认
        assert!(w.iter().any(|m| m.contains("clone_claude")));
    }

    #[test]
    fn command_with_empty_element_falls_back() {
        for bad in ["[claude]\ncommand = [\"\"]\n", "[claude]\ncommand = [\"claude\", \"  \"]\n"] {
            let mut w = Vec::new();
            let c = from_value(Some(bad.parse().unwrap()), &mut w);
            assert_eq!(c.claude_command, vec!["claude".to_string()]);
            assert!(!w.is_empty());
        }
    }

    #[test]
    fn claude_command_parsing() {
        // 正常数组生效
        let s = "[claude]\ncommand = [\"claude\", \"--permission-mode\", \"acceptEdits\"]\n";
        let mut w = Vec::new();
        let c = from_value(Some(s.parse().unwrap()), &mut w);
        assert_eq!(c.claude_command, vec!["claude", "--permission-mode", "acceptEdits"]);
        assert!(w.is_empty());
        // 空数组 / 非数组 / 含非字符串 → 回退默认 + warning
        for bad in ["[claude]\ncommand = []\n", "[claude]\ncommand = \"claude\"\n", "[claude]\ncommand = [\"claude\", 1]\n"] {
            let mut w = Vec::new();
            let c = from_value(Some(bad.parse().unwrap()), &mut w);
            assert_eq!(c.claude_command, vec!["claude".to_string()]);
            assert!(!w.is_empty(), "应有 warning: {bad}");
        }
        // 缺失 → 默认,无 warning
        let mut w = Vec::new();
        let c = from_value(Some("[general]\nshell = \"zsh\"\n".parse().unwrap()), &mut w);
        assert_eq!(c.claude_command, vec!["claude".to_string()]);
    }

    #[test]
    fn toggle_mouse_default_and_remap() {
        // 默认 alt+m
        assert_eq!(
            Config::default().keys.toggle_mouse,
            KeySpec { mods: KeyModifiers::ALT, code: KeyCode::Char('m') }
        );
        // 可 remap
        let mut w = Vec::new();
        let c = from_value(Some("[keys]\ntoggle_mouse = \"ctrl+b\"\n".parse().unwrap()), &mut w);
        assert_eq!(
            c.keys.toggle_mouse,
            KeySpec { mods: KeyModifiers::CONTROL, code: KeyCode::Char('b') }
        );
        // 非法值 → 回退默认 + warning(不可禁用:key_field 而非 key_field_opt)
        let mut w2 = Vec::new();
        let c2 = from_value(Some("[keys]\ntoggle_mouse = \"bogus+z\"\n".parse().unwrap()), &mut w2);
        assert_eq!(c2.keys.toggle_mouse.code, KeyCode::Char('m'));
        assert!(w2.iter().any(|m| m.contains("toggle_mouse")));
    }

    #[test]
    fn clone_keys_remap() {
        let s = "[keys]\nclone_shell = \"ctrl+d\"\nclone_claude = \"ctrl+f\"\n";
        let mut w = Vec::new();
        let c = from_value(Some(s.parse().unwrap()), &mut w);
        assert_eq!(c.keys.clone_shell, Some(KeySpec { mods: KeyModifiers::CONTROL, code: KeyCode::Char('d') }));
        assert_eq!(c.keys.clone_claude, Some(KeySpec { mods: KeyModifiers::CONTROL, code: KeyCode::Char('f') }));
    }

    #[test]
    fn empty_config_is_defaults() {
        let mut w = Vec::new();
        let c = from_value(None, &mut w);
        assert_eq!(c.keys.quit.code, KeyCode::Char('q'));
        assert!(w.is_empty());
    }

    #[test]
    fn bad_field_does_not_nuke_others() {
        // 单字段类型错(scroll_lines 字符串)/ 坏颜色,不应殃及合法的 quit,坏色回退默认而非 None
        let s = r#"
[keys]
quit = "ctrl+x"
[general]
scroll_lines = "bad"
[theme]
menu_fg = "whtie"
"#;
        let mut w = Vec::new();
        let v: toml::Value = s.parse().unwrap();
        let c = from_value(Some(v), &mut w);
        assert_eq!(c.keys.quit.code, KeyCode::Char('x')); // 合法项仍生效
        assert_eq!(c.keys.quit.mods, KeyModifiers::CONTROL);
        assert_eq!(c.scroll_lines, 3); // 坏整数 → 默认
        assert_eq!(c.theme.menu_fg, Some(Color::White)); // 坏颜色 → 字段默认(非 None)
        assert!(w.len() >= 2); // 有 warning
    }

    #[test]
    fn empty_color_clears_to_none() {
        let s = "[theme]\ntab_inactive_fg = \"\"\n";
        let mut w = Vec::new();
        let v: toml::Value = s.parse().unwrap();
        let c = from_value(Some(v), &mut w);
        assert_eq!(c.theme.tab_inactive_fg, None); // 显式留空 → 清色
    }

    #[test]
    fn int_out_of_range_falls_back() {
        let s = "[general]\nscroll_lines = 0\nscrollback = 99999999999\n";
        let mut w = Vec::new();
        let v: toml::Value = s.parse().unwrap();
        let c = from_value(Some(v), &mut w);
        assert_eq!(c.scroll_lines, 3); // 0 越界(min 1)→ 默认
        assert_eq!(c.scrollback, 2000); // 过大(>100000)→ 默认
        assert!(w.len() >= 2);
    }

    #[test]
    fn unknown_keys_warn() {
        let s = "[keys]\nquitt = \"alt+x\"\n[wat]\nx = 1\n";
        let mut w = Vec::new();
        let v: toml::Value = s.parse().unwrap();
        let _ = from_value(Some(v), &mut w);
        assert!(w.iter().any(|s| s.contains("keys.quitt")));
        assert!(w.iter().any(|s| s.contains("[wat]")));
    }
}
