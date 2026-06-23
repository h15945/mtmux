// mtmux —— 极简多路复用器:多 session + 底部 tab 栏,配合 Ghostty 顶部 tab 凑二级。
// 单进程、不 detach。退出: Alt+q
mod config;
mod dbg;
mod detect;
mod input;
mod manager;
mod render;
mod session;

use std::time::Duration;

use anyhow::Result;
use crossterm::{
    cursor,
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};

use input::Action;
use manager::{BranchFlow, BranchStep, Manager};

/// 退出时恢复终端(panic unwind 时也会跑)。
struct TermGuard;
impl Drop for TermGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let mut so = std::io::stdout();
        let _ = execute!(
            so,
            LeaveAlternateScreen,
            DisableMouseCapture,
            DisableBracketedPaste,
            cursor::Show
        );
    }
}

/// 持有 Manager,在 Drop 时 kill_all。保证 `?` 提前返回 / panic unwind / 正常退出
/// 三条路径都会清理所有 session 子进程(kill_all 幂等,重复调用无害)。
struct ManagerGuard(Manager);
impl Drop for ManagerGuard {
    fn drop(&mut self) {
        self.0.kill_all();
    }
}
impl std::ops::Deref for ManagerGuard {
    type Target = Manager;
    fn deref(&self) -> &Manager {
        &self.0
    }
}
impl std::ops::DerefMut for ManagerGuard {
    fn deref_mut(&mut self) -> &mut Manager {
        &mut self.0
    }
}

/// MTMUX_SIZE="cols,rows" 覆盖尺寸(无头冒烟测试用)。
fn parse_size_override() -> Option<(u16, u16)> {
    let s = std::env::var("MTMUX_SIZE").ok()?;
    let (c, r) = s.split_once(',')?;
    Some((c.trim().parse().ok()?, r.trim().parse().ok()?))
}

enum Mode {
    Normal,
    /// 重命名中:(编辑缓冲, 原名用于 Esc 还原)
    Rename(String, String),
}

/// 右键菜单动作(项数动态:非 claude tab 不含 CloneClaude)。
#[derive(Clone, Copy, PartialEq)]
enum MenuAction {
    Rename,
    CloneShell,
    CloneClaude,
    Delete,
}

impl MenuAction {
    fn label(self) -> &'static str {
        match self {
            MenuAction::Rename => "改名",
            MenuAction::CloneShell => "复制 shell",
            MenuAction::CloneClaude => "复制 claude 会话",
            MenuAction::Delete => "删除",
        }
    }
}

/// 右键 tab 上下文菜单状态。
struct Menu {
    tab: usize,             // 目标 tab 索引
    sel: usize,             // 当前选中项(items 下标)
    col: u16,               // 锚点列(被右键的 tab 左缘)
    items: Vec<MenuAction>, // 本次菜单的动态项
}

impl Menu {
    fn labels(&self) -> Vec<String> {
        self.items.iter().map(|a| a.label().to_string()).collect()
    }
}

/// 据该 tab 是否在跑 claude 构建菜单项:claude tab 才有"复制 claude 会话"。
fn menu_items_for(mgr: &Manager, tab: usize) -> Vec<MenuAction> {
    let mut v = vec![MenuAction::Rename, MenuAction::CloneShell];
    if mgr.is_claude_tab(tab) {
        v.push(MenuAction::CloneClaude);
    }
    v.push(MenuAction::Delete);
    v
}

/// 复制 claude 会话前的"名字输入"浮层状态:预填默认名,用户可改;回车确认 → 新会话+tab 都用这个名。
struct BranchInput {
    buf: String, // 正在编辑的新会话/tab 名(预填默认)
    tab: usize,
    busy: bool, // 该 tab 是否正在执行(用于红字提示)
}

/// 菜单动作执行结果:由 main 主循环据此决定退出 / 开确认浮层 / 继续。
enum MenuResult {
    Continue,
    Exit,               // 删到 0 个 session
    ConfirmBranch(usize), // 复制 claude 会话:交 main 开确认浮层
}

/// 执行菜单动作。
fn exec_menu(mgr: &mut Manager, mode: &mut Mode, tab: usize, action: MenuAction) -> MenuResult {
    match action {
        MenuAction::Rename => {
            // 改名:聚焦该 tab 后进入重命名模式
            mgr.switch_to(tab);
            let cur = mgr.active_ref().map(|s| s.title.clone()).unwrap_or_default();
            *mode = Mode::Rename(cur.clone(), cur);
            MenuResult::Continue
        }
        MenuAction::CloneShell => {
            let _ = mgr.clone_session(tab);
            MenuResult::Continue
        }
        MenuAction::CloneClaude => {
            // 执行前复验 claude 状态(与键盘 Alt+f 同语义);仍是 claude → 开确认浮层,否则降级复制 shell
            if mgr.is_claude_tab(tab) {
                MenuResult::ConfirmBranch(tab)
            } else {
                let _ = mgr.clone_session(tab);
                MenuResult::Continue
            }
        }
        // 删除:关闭该 tab;close_at 返回是否还剩 session,空则退出
        MenuAction::Delete => {
            if mgr.close_at(tab) {
                MenuResult::Continue
            } else {
                MenuResult::Exit
            }
        }
    }
}

fn main() -> Result<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();

    let (cols, rows) =
        parse_size_override().unwrap_or_else(|| terminal::size().unwrap_or((80, 24)));
    let cols = cols.max(8);
    let mut child_rows = rows.saturating_sub(1).max(2); // 最后一行留给 tab 栏

    // 加载配置(缺省即现行行为);warnings 在进 alt-screen 前打 stderr,否则被吞
    let (cfg, cfg_warnings) = config::load();
    for w in &cfg_warnings {
        eprintln!("mtmux 配置警告: {w}");
    }

    let cwd = std::env::var("MTMUX_CWD").ok().unwrap_or_else(|| {
        std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| ".".to_string())
    });
    // shell: 配置 general.shell 优先,否则 $SHELL,再回退 /bin/zsh
    let shell = cfg
        .shell
        .clone()
        .or_else(|| std::env::var("SHELL").ok())
        .unwrap_or_else(|| "/bin/zsh".to_string());

    // ManagerGuard:Drop 时 kill_all,确保 `?`/panic/正常退出都清理子进程
    let mut mgr = ManagerGuard(Manager::new(
        child_rows,
        cols,
        cwd,
        shell,
        cfg.scrollback,
        cfg.claude_command.clone(),
    ));
    // 首个 session:argv 给了就跑它(如 `mtmux claude`),否则起 shell
    if argv.is_empty() {
        mgr.new_shell()?;
    } else {
        mgr.spawn_session(&argv[0], &argv[0], &argv[1..])?;
    }

    terminal::enable_raw_mode()?;
    // 先装恢复 guard,再做后续可能失败的初始化:任何 `?` 提前返回都能恢复终端
    let _guard = TermGuard;
    {
        let mut so = std::io::stdout();
        execute!(
            so,
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste,
            cursor::Hide
        )?;
    }
    let mut out = std::io::BufWriter::new(std::io::stdout());

    let mut cur_cols = cols;
    let mut cur_term_rows = rows;
    let mut mode = Mode::Normal;
    let mut menu: Option<Menu> = None;
    let mut branch_input: Option<BranchInput> = None; // 复制 claude 会话:名字输入浮层
    let mut notice: Option<String> = None; // 错误/提示浮层(任意键关闭)
    let mut branch: Option<BranchFlow> = None; // 复制 claude 会话:非阻塞分支状态机(后台逐帧推进)
    let mut dirty = true;
    let mut tab_ranges: Vec<(u16, u16)> = Vec::new();
    let mut plus_range: Option<(u16, u16)> = None; // tab 栏 `+` 新建按钮的列区间
    let mut renderer = render::Renderer::default(); // 帧间差量渲染(保留终端原生选区)
    // 强制全量重绘的判定依据:这些变了/浮层涉及内容区时,差量不可靠,需整屏重画
    let mut last_active = usize::MAX;
    let mut last_scrolled = false;
    let mut last_overlay = false;
    let mut pending_full = false; // resize 事件后强制下一帧全量重绘(含等大小 resize/重绘请求)
    let mut mouse_capture = true; // 鼠标上报开关;关掉=终端接管鼠标,原生选区可持久(Alt+m 切换)

    loop {
        // ── 先排空所有 session,让随后的输入处理读到最新的 parser 状态 ──
        // (TUI 刚发 DECCKM/鼠标开启序列时,方向键/鼠标须按新状态编码,否则首次按键编错)
        let got = mgr.drain_all();

        // ── 推进非阻塞分支流程(若进行中):每帧一小步,UI 全程不冻结 ──
        // 用稳定 id 锁定目标 tab,故 reap/增删 tab 期间不会注入错位;目标消失即安全中止。
        if let Some(flow) = branch.as_mut() {
            match mgr.step_branch(flow) {
                BranchStep::Pending => {}
                BranchStep::Done => branch = None,
                BranchStep::Failed(msg) => {
                    branch = None;
                    notice = Some(msg);
                }
            }
            dirty = true;
        }

        // ── 输入 ──
        if event::poll(Duration::from_millis(8))? {
            match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => {
                    if notice.is_some() {
                        notice = None; // 任意键关闭提示浮层
                    } else if let Some(bi) = branch_input.as_mut() {
                        // 名字输入浮层:编辑预填名;Enter 用此名启动分支流程,Esc 取消
                        match k.code {
                            KeyCode::Enter => {
                                let (tab, name) = (bi.tab, bi.buf.trim().to_string());
                                branch_input = None;
                                if branch.is_some() {
                                    notice = Some("已有分支流程进行中,请稍候。".to_string());
                                } else if name.is_empty() {
                                    notice = Some("名字不能为空,已取消。".to_string());
                                } else {
                                    // 启动非阻塞分支流程;非 claude 已在 begin_branch 内降级复制 shell
                                    branch = mgr.begin_branch(tab, name);
                                }
                            }
                            KeyCode::Esc => branch_input = None,
                            KeyCode::Backspace => {
                                bi.buf.pop();
                            }
                            // 无 Alt/Ctrl 的字符才写进名字(Shift 大写 OK)
                            KeyCode::Char(c)
                                if !k
                                    .modifiers
                                    .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
                            {
                                bi.buf.push(c);
                            }
                            _ => {}
                        }
                    } else if let Some(mn) = menu.as_mut() {
                        // 菜单打开:方向键移动、Enter 执行、Esc 关闭
                        match k.code {
                            KeyCode::Up => mn.sel = mn.sel.saturating_sub(1),
                            KeyCode::Down => {
                                mn.sel = (mn.sel + 1).min(mn.items.len() - 1)
                            }
                            KeyCode::Enter => {
                                let (tab, action) = (mn.tab, mn.items[mn.sel]);
                                menu = None;
                                match exec_menu(&mut mgr, &mut mode, tab, action) {
                                    MenuResult::Exit => break,
                                    MenuResult::ConfirmBranch(t) => {
                                        branch_input = Some(BranchInput {
                                            buf: mgr.default_branch_name(t),
                                            tab: t,
                                            busy: mgr.is_busy(t),
                                        });
                                    }
                                    MenuResult::Continue => {}
                                }
                            }
                            KeyCode::Esc => menu = None,
                            _ => {}
                        }
                    } else {
                    match &mut mode {
                        Mode::Rename(buf, orig) => match k.code {
                            KeyCode::Enter => {
                                mgr.rename_active(buf.clone());
                                mode = Mode::Normal;
                            }
                            KeyCode::Esc => {
                                mgr.rename_active(orig.clone());
                                mode = Mode::Normal;
                            }
                            KeyCode::Backspace => {
                                buf.pop();
                                mgr.rename_active(buf.clone());
                            }
                            // 只接受无 Alt/Ctrl 的字符(Shift 大写 OK);带 Alt/Ctrl 的(如 Alt+m)不写进名字
                            KeyCode::Char(c)
                                if !k
                                    .modifiers
                                    .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
                            {
                                buf.push(c);
                                mgr.rename_active(buf.clone());
                            }
                            _ => {}
                        },
                        Mode::Normal => {
                          let app_cursor = mgr
                            .active_ref()
                            .map(|s| s.parser.screen().application_cursor())
                            .unwrap_or(false);
                          match input::classify(k, app_cursor, &cfg.keys) {
                            Action::Quit => break,
                            Action::NewSession => {
                                let _ = mgr.new_shell();
                            }
                            Action::CloseSession => {
                                mgr.close_active();
                                if mgr.sessions.is_empty() {
                                    break;
                                }
                            }
                            Action::Next => mgr.next(),
                            Action::Prev => mgr.prev(),
                            Action::Switch(i) => mgr.switch_to(i),
                            Action::Rename => {
                                let cur = mgr.active_ref().map(|s| s.title.clone()).unwrap_or_default();
                                mode = Mode::Rename(cur.clone(), cur);
                            }
                            Action::CloneShell => {
                                let a = mgr.active;
                                let _ = mgr.clone_session(a);
                            }
                            Action::CloneClaude => {
                                // claude tab → 开名字输入浮层(回车后走 /status 精确分支);非 claude → 降级复制 shell
                                let a = mgr.active;
                                if mgr.is_claude_tab(a) {
                                    branch_input = Some(BranchInput {
                                        buf: mgr.default_branch_name(a),
                                        tab: a,
                                        busy: mgr.is_busy(a),
                                    });
                                } else {
                                    let _ = mgr.clone_session(a);
                                }
                            }
                            Action::ToggleMouse => {
                                // 关掉鼠标上报 → 终端接管鼠标,原生选区可持久(复制文本);再按切回
                                mouse_capture = !mouse_capture;
                                if mouse_capture {
                                    let _ = execute!(out, EnableMouseCapture);
                                } else {
                                    let _ = execute!(out, DisableMouseCapture);
                                }
                                pending_full = true; // 强制重画以更新 tab 栏 [MOUSE OFF] 指示
                            }
                            Action::Forward(bytes) => {
                                if !bytes.is_empty() {
                                    if let Some(s) = mgr.active_mut() {
                                        s.write_input(&bytes);
                                    }
                                }
                            }
                          }
                        }
                    }
                    }
                    dirty = true;
                }
                Event::Mouse(me)
                    if mouse_capture
                        && branch_input.is_none()
                        && notice.is_none()
                        && matches!(mode, Mode::Normal) =>
                {
                    // mouse_capture 关时彻底忽略鼠标事件(硬保证"mouse off=应用看不到鼠标",
                    // 即便 disable 生效前有残留事件入队也不处理);确认/提示浮层打开时也忽略,由键盘决定;
                    // 重命名编辑态(Mode::Rename)也忽略鼠标——否则点别的 tab 会切走 active、改错 tab(改名易错)
                    // tab 栏实际行 = 与 render 一致的 bar_row(极小终端会被夹住)
                    let bar_row = child_rows.min(cur_term_rows.saturating_sub(1));
                    if menu.is_some() {
                        // 菜单打开:点中项执行 / 点外关闭 / 移动高亮
                        let (mtab, anchor, labels) = {
                            let m = menu.as_ref().unwrap();
                            (m.tab, m.col, m.labels())
                        };
                        let (top, mcol, mw) = render::menu_layout(bar_row, anchor, cur_cols, &labels);
                        let n = labels.len() as u16;
                        let in_menu = me.row >= top
                            && me.row < top + n
                            && me.column >= mcol
                            && me.column < mcol + mw;
                        match me.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                if in_menu {
                                    let sel = (me.row - top) as usize;
                                    let action = menu.as_ref().unwrap().items[sel];
                                    menu = None;
                                    match exec_menu(&mut mgr, &mut mode, mtab, action) {
                                        MenuResult::Exit => break,
                                        MenuResult::ConfirmBranch(t) => {
                                            branch_input = Some(BranchInput {
                                                buf: mgr.default_branch_name(t),
                                                tab: t,
                                                busy: mgr.is_busy(t),
                                            });
                                        }
                                        MenuResult::Continue => {}
                                    }
                                } else {
                                    menu = None; // 点菜单外关闭
                                }
                            }
                            MouseEventKind::Moved | MouseEventKind::Drag(_) if in_menu => {
                                if let Some(m) = menu.as_mut() {
                                    m.sel = (me.row - top) as usize;
                                }
                            }
                            _ => {}
                        }
                    } else if me.row == bar_row {
                        // tab 栏:左键点 `+` 新建 / 点 tab 切换;右键 tab 弹上下文菜单
                        match me.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                if plus_range
                                    .is_some_and(|(s, e)| me.column >= s && me.column <= e)
                                {
                                    let _ = mgr.new_shell(); // 与 Alt+t 同语义
                                } else {
                                    for (i, (s, e)) in tab_ranges.iter().enumerate() {
                                        if me.column >= *s && me.column <= *e {
                                            mgr.switch_to(i);
                                            break;
                                        }
                                    }
                                }
                            }
                            MouseEventKind::Down(MouseButton::Right) => {
                                for (i, (s, e)) in tab_ranges.iter().enumerate() {
                                    if me.column >= *s && me.column <= *e {
                                        let items = menu_items_for(&mgr, i);
                                        menu = Some(Menu {
                                            tab: i,
                                            sel: 0,
                                            col: *s,
                                            items,
                                        });
                                        break;
                                    }
                                }
                            }
                            _ => {}
                        }
                    } else if me.row < bar_row {
                        // 转发条件:SGR 编码 + 该事件类型在 app 订阅的 mouse mode 范围内
                        let (mode, is_sgr) = mgr
                            .active_ref()
                            .map(|s| (s.mouse_mode(), s.mouse_is_sgr()))
                            .unwrap_or((vt100::MouseProtocolMode::None, false));
                        let forward = is_sgr && input::should_forward_mouse(mode, &me.kind);
                        if forward {
                            if let Some(bytes) = input::encode_mouse_sgr(&me) {
                                if let Some(s) = mgr.active_mut() {
                                    s.write_input(&bytes);
                                }
                            }
                        } else {
                            match me.kind {
                                MouseEventKind::ScrollUp => {
                                    if let Some(s) = mgr.active_mut() {
                                        s.scroll_up(cfg.scroll_lines);
                                    }
                                }
                                MouseEventKind::ScrollDown => {
                                    if let Some(s) = mgr.active_mut() {
                                        s.scroll_down(cfg.scroll_lines);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    dirty = true;
                }
                // 粘贴:在普通态(无浮层/重命名)整段转发给当前 session。app 开了 bracketed paste
                // 就包 \e[200~…\e[201~(claude 才当"一次粘贴"完整接收,不逐行提交、不误判为命令),否则发原文。
                Event::Paste(text)
                    if branch_input.is_none() && notice.is_none() && matches!(mode, Mode::Normal) =>
                {
                    if let Some(s) = mgr.active_mut() {
                        if s.bracketed_paste() {
                            let mut b = Vec::with_capacity(text.len() + 12);
                            b.extend_from_slice(b"\x1b[200~");
                            b.extend_from_slice(text.as_bytes());
                            b.extend_from_slice(b"\x1b[201~");
                            s.write_input(&b);
                        } else {
                            s.write_input(text.as_bytes());
                        }
                    }
                    dirty = true;
                }
                Event::Resize(c, r) => {
                    cur_cols = c.max(8);
                    cur_term_rows = r;
                    child_rows = r.saturating_sub(1).max(2);
                    mgr.resize(child_rows, cur_cols);
                    dirty = true;
                    pending_full = true; // resize/重绘后整屏重画(等大小也兜底,避免差量留空白)
                }
                _ => {}
            }
        }

        // ── 渲染(在回收前,确保关闭中的 session 最后一帧能画出)──
        if got || dirty {
            let titles: Vec<String> = mgr.sessions.iter().map(|s| s.title.clone()).collect();
            let active = mgr.active;
            // 菜单标签需在 draw 调用期间存活,先物化到本地变量再借用
            let menu_labels: Option<Vec<String>> = menu.as_ref().map(|m| m.labels());
            let menu_view = match (&menu, &menu_labels) {
                (Some(m), Some(l)) => Some((m.col, m.sel, l.as_slice())),
                _ => None,
            };
            // 模态浮层(错误提示优先于名字输入);同样先物化再借用
            let modal_lines: Option<Vec<String>> = if let Some(msg) = &notice {
                Some(vec![msg.clone(), String::new(), "按任意键关闭".to_string()])
            } else if let Some(bi) = &branch_input {
                let mut v = vec![
                    "复制 claude 会话 —— 新会话/Tab 名(可改):".to_string(),
                    format!("  {}▏", bi.buf), // ▏ 作输入光标
                    String::new(),
                    "回车确认会向该会话发 /status 探测当前会话(面板会闪一下)".to_string(),
                ];
                if bi.busy {
                    v.push("⚠ claude 正在执行,打断风险更高".to_string());
                }
                v.push(String::new());
                v.push("[⏎] 确认     [Esc] 取消".to_string());
                Some(v)
            } else {
                None
            };
            let modal_view = modal_lines.as_deref();
            // 强制全量:切 tab / 滚动态变 / 浮层(菜单·确认·提示)此帧开着或上帧开着(关闭后需修残影)。
            // 这些场景下差量会留残影或错位,必须整屏重画;代价是这几帧会抹掉选区(用户此时一般不在选)。
            let overlay_now = menu_view.is_some() || modal_view.is_some();
            let renaming = matches!(mode, Mode::Rename(_, _)); // 重命名编辑态 → tab 栏高亮反馈
            if let Some(s) = mgr.active_ref() {
                let scrolled = s.scrollback != 0;
                let show_cursor = !scrolled;
                let force_full = pending_full
                    || active != last_active
                    || scrolled != last_scrolled
                    || overlay_now
                    || last_overlay;
                let (tr, pr) = renderer.draw(
                    &mut out,
                    s.parser.screen(),
                    cur_cols,
                    child_rows,
                    cur_term_rows,
                    &titles,
                    active,
                    show_cursor,
                    scrolled,
                    menu_view,
                    modal_view,
                    &cfg.theme,
                    !mouse_capture,
                    renaming,
                    force_full,
                )?;
                tab_ranges = tr;
                plus_range = pr;
                last_active = active;
                last_scrolled = scrolled;
                last_overlay = overlay_now;
                pending_full = false;
            }
            dirty = false;
        }

        // ── 回收已断开 session(删过则下帧重绘,刷新 tab 栏/active)──
        if mgr.reap() {
            dirty = true;
            // reap 会移动索引,菜单/名字输入浮层持有的 tab 索引会失效 → 关闭它们(用户可重开),
            // 否则确认后可能注入 /status 到错误 tab(分支错会话)
            menu = None;
            branch_input = None;
            // 重命名中若有 session 被回收,active 可能漂移 → 退出 rename(不再 rename_active,
            // 否则后续 Enter/Esc 会把名字写到漂移后的错误 tab);已输入的部分名保留为现状
            if matches!(mode, Mode::Rename(_, _)) {
                mode = Mode::Normal;
            }
        }
        if mgr.sessions.is_empty() {
            break;
        }
    }

    // kill_all 由 ManagerGuard 的 Drop 负责(覆盖此处正常退出 + `?` 错误路径 + panic)
    Ok(())
}
