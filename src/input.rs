// 按键编码(发往 PTY)、鼠标 SGR 编码、全局快捷键分类。
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::config::{KeySpec, Keybinds};

/// 普通模式下一个按键的归类:要么工具自己处理,要么编码后转发给当前 session。
pub enum Action {
    Quit,
    NewSession,
    CloseSession,
    Next,
    Prev,
    Switch(usize),
    Rename,
    /// 复制当前 tab 为新 shell
    CloneShell,
    /// 复制当前 tab 的 claude 会话(非 claude 时调用方降级为复制 shell)
    CloneClaude,
    /// 切换鼠标上报开关(关掉后终端原生选区可持久,用于复制)
    ToggleMouse,
    Forward(Vec<u8>),
}

/// 按配置的快捷键归类。各全局动作用配置的 keyspec 精确匹配;否则编码转发给当前 session。
/// (Ctrl+q 默认不再是退出键,会落到 Forward 转发——除非用户配置成退出键。)
pub fn classify(k: KeyEvent, app_cursor: bool, kb: &Keybinds) -> Action {
    let m = k.modifiers;
    if spec_match(k, kb.quit) {
        return Action::Quit;
    }
    if spec_match(k, kb.new_tab) {
        return Action::NewSession;
    }
    if spec_match(k, kb.close_tab) {
        return Action::CloseSession;
    }
    if spec_match(k, kb.prev_tab) {
        return Action::Prev;
    }
    if spec_match(k, kb.next_tab) {
        return Action::Next;
    }
    if spec_match(k, kb.rename_tab) {
        return Action::Rename;
    }
    if kb.clone_shell.is_some_and(|s| spec_match(k, s)) {
        return Action::CloneShell;
    }
    if kb.clone_claude.is_some_and(|s| spec_match(k, s)) {
        return Action::CloneClaude;
    }
    if spec_match(k, kb.toggle_mouse) {
        return Action::ToggleMouse;
    }
    // 切第 N 个 tab:switch_mod + 数字
    if m == kb.switch_mod {
        if let KeyCode::Char(c) = k.code {
            if ('1'..='9').contains(&c) {
                return Action::Switch((c as u8 - b'1') as usize);
            }
        }
    }
    Action::Forward(encode_key(k.code, m, app_cursor))
}

fn spec_match(k: KeyEvent, s: KeySpec) -> bool {
    let (kc, km) = normalize_key(k.code, k.modifiers);
    let (sc, sm) = normalize_key(s.code, s.mods);
    kc == sc && km == sm
}

/// 归一字母键的大小写/SHIFT 歧义:不同终端对 Shift+字母 可能上报 'X'(无 SHIFT)或 'X'+SHIFT,
/// 配置解析又把字母统一存小写。统一成「小写字母 + 大写则补 SHIFT」,两侧比较才一致。
fn normalize_key(code: KeyCode, mods: KeyModifiers) -> (KeyCode, KeyModifiers) {
    if let KeyCode::Char(c) = code {
        if c.is_ascii_alphabetic() {
            let m = if c.is_ascii_uppercase() {
                mods | KeyModifiers::SHIFT
            } else {
                mods
            };
            return (KeyCode::Char(c.to_ascii_lowercase()), m);
        }
    }
    (code, mods)
}

/// 把按键编码成发往 PTY 的字节(覆盖驱动 claude / shell 所需常用键)。
/// `app_cursor` = 当前 session 是否开启 DECCKM(application cursor mode):
/// 开启时未修饰方向/Home/End 应发 SS3(`ESC O x`)而非 CSI。
pub fn encode_key(code: KeyCode, mods: KeyModifiers, app_cursor: bool) -> Vec<u8> {
    let alt = mods.contains(KeyModifiers::ALT);
    let mut out: Vec<u8> = Vec::new();
    match code {
        KeyCode::Char(c) => {
            if mods.contains(KeyModifiers::CONTROL) {
                if alt {
                    out.push(0x1b);
                }
                out.push(ctrl_byte(c));
            } else {
                if alt {
                    out.push(0x1b);
                }
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        KeyCode::Enter => {
            if alt {
                out.push(0x1b);
            }
            out.push(b'\r');
        }
        KeyCode::Tab => out.push(b'\t'),
        KeyCode::BackTab => out.extend_from_slice(b"\x1b[Z"),
        KeyCode::Backspace => out.push(0x7f),
        KeyCode::Esc => out.push(0x1b),
        KeyCode::Left => csi_letter(&mut out, mods, app_cursor, b'D'),
        KeyCode::Right => csi_letter(&mut out, mods, app_cursor, b'C'),
        KeyCode::Up => csi_letter(&mut out, mods, app_cursor, b'A'),
        KeyCode::Down => csi_letter(&mut out, mods, app_cursor, b'B'),
        KeyCode::Home => csi_letter(&mut out, mods, app_cursor, b'H'),
        KeyCode::End => csi_letter(&mut out, mods, app_cursor, b'F'),
        KeyCode::PageUp => csi_tilde(&mut out, mods, 5),
        KeyCode::PageDown => csi_tilde(&mut out, mods, 6),
        KeyCode::Delete => csi_tilde(&mut out, mods, 3),
        KeyCode::Insert => csi_tilde(&mut out, mods, 2),
        KeyCode::F(n) => encode_fkey(&mut out, mods, n),
        _ => {}
    }
    out
}

fn ctrl_byte(c: char) -> u8 {
    if c == ' ' {
        return 0;
    }
    let u = (c as u8).to_ascii_uppercase();
    if (b'@'..=b'_').contains(&u) {
        u & 0x1f
    } else {
        c as u8
    }
}

/// xterm 修饰参数:1 + shift(1) + alt(2) + ctrl(4)。
fn mod_param(mods: KeyModifiers) -> u8 {
    let mut m = 1u8;
    if mods.contains(KeyModifiers::SHIFT) {
        m += 1;
    }
    if mods.contains(KeyModifiers::ALT) {
        m += 2;
    }
    if mods.contains(KeyModifiers::CONTROL) {
        m += 4;
    }
    m
}

/// 字母结尾的 CSI/SS3(方向/Home/End):
/// 无修饰 + app cursor → `ESC O D`;无修饰普通 → `ESC[D`;带修饰 → `ESC[1;{m}D`。
fn csi_letter(out: &mut Vec<u8>, mods: KeyModifiers, app_cursor: bool, final_byte: u8) {
    let m = mod_param(mods);
    if m == 1 {
        if app_cursor {
            out.extend_from_slice(b"\x1bO");
        } else {
            out.extend_from_slice(b"\x1b[");
        }
    } else {
        out.extend_from_slice(format!("\x1b[1;{m}").as_bytes());
    }
    out.push(final_byte);
}

/// `~` 结尾的 CSI(PageUp/Delete/F5+):无修饰 `ESC[{code}~`,带修饰 `ESC[{code};{m}~`。
fn csi_tilde(out: &mut Vec<u8>, mods: KeyModifiers, code: u8) {
    let m = mod_param(mods);
    if m == 1 {
        out.extend_from_slice(format!("\x1b[{code}~").as_bytes());
    } else {
        out.extend_from_slice(format!("\x1b[{code};{m}~").as_bytes());
    }
}

/// 功能键:F1-F4 走 SS3(`ESC O P..S`,带修饰退化为 `ESC[1;{m}P`),F5-F12 走 `~` 序列。
fn encode_fkey(out: &mut Vec<u8>, mods: KeyModifiers, n: u8) {
    let m = mod_param(mods);
    let ss3_last = match n {
        1 => Some(b'P'),
        2 => Some(b'Q'),
        3 => Some(b'R'),
        4 => Some(b'S'),
        _ => None,
    };
    if let Some(last) = ss3_last {
        if m == 1 {
            out.extend_from_slice(b"\x1bO");
        } else {
            out.extend_from_slice(format!("\x1b[1;{m}").as_bytes());
        }
        out.push(last);
        return;
    }
    let code: u8 = match n {
        5 => 15,
        6 => 17,
        7 => 18,
        8 => 19,
        9 => 20,
        10 => 21,
        11 => 23,
        12 => 24,
        _ => return,
    };
    csi_tilde(out, mods, code);
}

/// 鼠标事件编码成 SGR-1006 序列(转发给开启了鼠标上报的 app)。
/// 坐标用 app 视角(子区域),已是 0 起,协议要 1 起 -> +1。
pub fn encode_mouse_sgr(ev: &MouseEvent) -> Option<Vec<u8>> {
    let (mut cb, release) = match ev.kind {
        MouseEventKind::Down(b) => (button_code(b), false),
        MouseEventKind::Up(b) => (button_code(b), true),
        MouseEventKind::Drag(b) => (button_code(b) + 32, false),
        MouseEventKind::Moved => (35, false),
        MouseEventKind::ScrollUp => (64, false),
        MouseEventKind::ScrollDown => (65, false),
        MouseEventKind::ScrollLeft => (66, false),
        MouseEventKind::ScrollRight => (67, false),
    };
    if ev.modifiers.contains(KeyModifiers::SHIFT) {
        cb += 4;
    }
    if ev.modifiers.contains(KeyModifiers::ALT) {
        cb += 8;
    }
    if ev.modifiers.contains(KeyModifiers::CONTROL) {
        cb += 16;
    }
    let x = ev.column + 1;
    let y = ev.row + 1;
    let final_b = if release { 'm' } else { 'M' };
    Some(format!("\x1b[<{cb};{x};{y}{final_b}").into_bytes())
}

fn button_code(b: MouseButton) -> u16 {
    match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    }
}

/// 按 app 实际订阅的鼠标模式过滤要转发的事件,避免把 wheel/move 塞给只想要点击的 app。
/// (调用方还须确认 encoding 为 SGR 才转发;非转发的滚轮交给 mtmux 自身 scrollback。)
/// - Press        : 仅按下
/// - PressRelease : 按下 + 释放
/// - ButtonMotion : 按下 + 释放 + 拖动 + 滚轮(1002,TUI 常用,含 claude)
/// - AnyMotion    : 以上 + 无按钮移动
pub fn should_forward_mouse(mode: vt100::MouseProtocolMode, kind: &MouseEventKind) -> bool {
    use vt100::MouseProtocolMode as M;
    match kind {
        MouseEventKind::Down(_) => {
            matches!(mode, M::Press | M::PressRelease | M::ButtonMotion | M::AnyMotion)
        }
        MouseEventKind::Up(_) => matches!(mode, M::PressRelease | M::ButtonMotion | M::AnyMotion),
        MouseEventKind::Drag(_) => matches!(mode, M::ButtonMotion | M::AnyMotion),
        MouseEventKind::Moved => matches!(mode, M::AnyMotion),
        // 滚轮 = xterm button 4/5 的 press 事件,任何非 None 的鼠标模式(含 normal tracking
        // DECSET 1000 = PressRelease)都订阅了 button 事件,故都转发;仅 None 时走 mtmux scrollback。
        MouseEventKind::ScrollUp
        | MouseEventKind::ScrollDown
        | MouseEventKind::ScrollLeft
        | MouseEventKind::ScrollRight => {
            matches!(mode, M::Press | M::PressRelease | M::ButtonMotion | M::AnyMotion)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use vt100::MouseProtocolMode as M;

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn ctrl_q_is_forwarded_not_quit() {
        // F1: 默认配置下 Ctrl+q 不退出,而是作为 0x11 转发给当前 session
        let kb = Keybinds::default();
        match classify(key(KeyCode::Char('q'), KeyModifiers::CONTROL), false, &kb) {
            Action::Forward(b) => assert_eq!(b, vec![0x11]),
            _ => panic!("Ctrl+q 应被转发,不应触发其它 Action"),
        }
    }

    #[test]
    fn alt_q_quits() {
        let kb = Keybinds::default();
        assert!(matches!(
            classify(key(KeyCode::Char('q'), KeyModifiers::ALT), false, &kb),
            Action::Quit
        ));
    }

    #[test]
    fn custom_keybind_remaps_quit() {
        // 配置把退出改成 ctrl+x:ctrl+x → Quit;alt+q 不再退出(转发)
        let kb = Keybinds {
            quit: KeySpec {
                mods: KeyModifiers::CONTROL,
                code: KeyCode::Char('x'),
            },
            ..Keybinds::default()
        };
        assert!(matches!(
            classify(key(KeyCode::Char('x'), KeyModifiers::CONTROL), false, &kb),
            Action::Quit
        ));
        assert!(matches!(
            classify(key(KeyCode::Char('q'), KeyModifiers::ALT), false, &kb),
            Action::Forward(_)
        ));
    }

    #[test]
    fn shift_letter_keybind_matches_either_report() {
        // 配置 ctrl+shift+x:终端可能上报 'X'+CTRL 或 'X'+CTRL|SHIFT,两者都应命中
        let kb = Keybinds {
            quit: KeySpec {
                mods: KeyModifiers::CONTROL | KeyModifiers::SHIFT,
                code: KeyCode::Char('x'),
            },
            ..Keybinds::default()
        };
        assert!(matches!(
            classify(key(KeyCode::Char('X'), KeyModifiers::CONTROL), false, &kb),
            Action::Quit
        ));
        assert!(matches!(
            classify(
                key(KeyCode::Char('X'), KeyModifiers::CONTROL | KeyModifiers::SHIFT),
                false,
                &kb
            ),
            Action::Quit
        ));
    }

    #[test]
    fn mouse_filter_by_mode() {
        // F3: 按模式过滤
        let down = MouseEventKind::Down(MouseButton::Left);
        let wheel = MouseEventKind::ScrollUp;
        let moved = MouseEventKind::Moved;

        // None:什么都不转发(滚轮走自身 scrollback)
        assert!(!should_forward_mouse(M::None, &down));
        assert!(!should_forward_mouse(M::None, &wheel));
        // Press:转发按下;滚轮=button4/5 也属 button 事件,转发
        assert!(should_forward_mouse(M::Press, &down));
        assert!(should_forward_mouse(M::Press, &wheel));
        // PressRelease(DECSET 1000 normal tracking):按下/释放 + 滚轮都转发
        assert!(should_forward_mouse(M::PressRelease, &down));
        assert!(should_forward_mouse(M::PressRelease, &wheel));
        // ButtonMotion:按下 + 滚轮(claude 类),但不转发无按钮移动
        assert!(should_forward_mouse(M::ButtonMotion, &down));
        assert!(should_forward_mouse(M::ButtonMotion, &wheel));
        assert!(!should_forward_mouse(M::ButtonMotion, &moved));
        // AnyMotion:连无按钮移动也转发
        assert!(should_forward_mouse(M::AnyMotion, &moved));
    }
}
