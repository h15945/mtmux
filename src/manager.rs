// 管理多个 session:增删、切换、重命名、尺寸传播、回收已退出的。
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::detect;
use crate::session::Session;

/// 构造 resume 启动命令:`claude_command + ["--resume", <id>] (+ ["--model", <model>])`。
/// 传 model 时附加 `--model`,让 fork 继承源会话的当前模型(含 1M 变体 `[1m]`,否则会退回账号默认非 1M)。
fn resume_invocation(
    claude_command: &[String],
    session_id: &str,
    model: Option<&str>,
) -> (String, Vec<String>) {
    let prog = claude_command
        .first()
        .cloned()
        .unwrap_or_else(|| "claude".to_string());
    let mut args: Vec<String> = claude_command.iter().skip(1).cloned().collect();
    args.push("--resume".to_string());
    args.push(session_id.to_string());
    // 仅当用户配置命令里没有显式 --model 时才自动继承(否则会出现重复 --model;显式配置优先)。
    // 同时认 `--model=x` 连写形式,避免漏判后追加出第二个 --model。
    if let Some(m) = model {
        let has_model = claude_command
            .iter()
            .any(|a| a == "--model" || a.starts_with("--model="));
        if !has_model {
            args.push("--model".to_string());
            args.push(m.to_string());
        }
    }
    (prog, args)
}

/// 新分支 tab 名后缀的随机数(0-9999):取系统时间纳秒低位,够区分、无需引入 rand crate。
fn rand_suffix() -> u32 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() % 10000)
        .unwrap_or(0)
}

/// 屏幕文本里所有 `Session ID: <uuid>` 行的 uuid(按出现先后)。**逐行 + 同行约束**:只取与 "Session ID"
/// 同一行的 uuid,避免误匹配聊天/旧屏残留的无关 uuid(窄终端把 uuid 换行截断者也取不到 → 安全失败)。
fn session_ids(screen_text: &str) -> Vec<String> {
    screen_text
        .lines()
        .filter(|l| l.contains("Session ID"))
        .filter_map(find_uuid)
        .collect()
}

/// 屏幕是否像 `/status` 面板(除 "Session ID" 外还有面板专有字段),用来把聊天里偶发的
/// "Session ID: <uuid>" 文本排除,同时确保 /status 已真正渲染完再解析。
fn looks_like_status_panel(screen_text: &str) -> bool {
    screen_text.contains("Session ID")
        && (screen_text.contains("Session name") || screen_text.contains("Login method"))
}

/// 扫描出第一个 uuid(8-4-4-4-12 hex,连续无内嵌空白)。
fn find_uuid(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let dash = [8usize, 13, 18, 23];
    let mut i = 0;
    while i + 36 <= b.len() {
        let w = &b[i..i + 36];
        let ok = w.iter().enumerate().all(|(k, &c)| {
            if dash.contains(&k) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        });
        if ok {
            return Some(s[i..i + 36].to_string());
        }
        i += 1;
    }
    None
}

/// 从 /status 面板解析 "Model:" 行的模型标识(供 fork 继承源模型)。
/// 取冒号后的值、去掉括号补充说明(如 `opus (claude-opus-4-8)` → `opus`)、滤控制字符;
/// 空 / 占位(以 / 开头)→ None(调用方据此不加 --model,退回默认)。
fn parse_model(screen_text: &str) -> Option<String> {
    // 倒序扫:/status 面板在屏幕底部,先命中面板那一行(而非上面残留对话里偶发的 "Model:" 文本)。
    // 要求严格 "Model:" 前缀,排除 "Model has changed: …" 之类误命中(否则会拼出非法 --model 让 fork 起不来)。
    for line in screen_text.lines().rev() {
        if let Some(rest) = line.trim().strip_prefix("Model:") {
            let v: String = rest
                .split('(') // 去掉 "opus (claude-opus-4-8)" 的括号补充
                .next()
                .unwrap_or("")
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .collect();
            return if v.is_empty() || v.starts_with('/') {
                None
            } else {
                Some(v)
            };
        }
    }
    None
}

/// 复制 claude 会话的**非阻塞**状态机:每个主循环 tick 推进一小步(无 sleep),UI 全程不冻结。
/// 用 session **稳定 id**(非索引)锁定目标 tab —— 流程跨越多帧,期间 reap/关 tab 会移动索引,
/// 靠 id 每步重解析索引;目标 tab 消失即安全中止,绝不注入到错误 tab(分支错会话)。
pub enum BranchFlow {
    /// 阶段1:向源 tab 注入 Esc+`/status`,轮询读屏解析其**当前** session id 与**当前模型**(供 fork 继承)。
    /// `name` = 用户在弹窗里定的新名(透传到 spawn 标题与 `/branch <name>`)。
    Probe {
        src_id: u64,
        name: String,
        baseline: Vec<String>, // 注入前已有的 id,只认新出现的
        esc_sent: bool,
        status_sent: bool,
        act_at: Instant,   // 下次允许动作的时刻(分散注入/轮询的节流)
        deadline: Instant, // 解析超时(status 发出后才设)
    },
    /// 阶段2:已 spawn `claude --resume <id> [--model …]` 新 tab,轮询补发 `/status` 直到面板出现=就绪。
    /// `name` = 用户定的新名(tab 标题已设此值,稍后作 `/branch <name>` 的初始名)。
    WaitReady {
        new_id: u64,
        name: String,
        next_probe: Instant,
        deadline: Instant,
    },
    /// 阶段3:就绪,发 Esc 关掉探测用的 /status 面板(可能要按几次)。
    CloseStatus {
        new_id: u64,
        name: String,
        attempts: u8,
        act_at: Instant,
    },
    /// 阶段4:逐字符输入 `/branch {name}`(一次性写会被自动补全面板吞掉),全部输入后停顿再单独回车,
    /// 一步完成"分叉子会话 + 设初始名(运行时显示 + 终端标题)"。`/branch` 只命名新分支,绝不碰父会话。
    BranchType {
        new_id: u64,
        chars: Vec<char>,
        pos: usize,
        next_at: Instant,
    },
    /// 阶段5:强制整屏重绘——给新 tab 发 resize 抖动(缩 1 行再复原 → 两次 SIGWINCH),
    /// 让 claude 整屏重画一帧干净的,覆盖分支流程注入扰动(开关 /status 面板、逐字 /branch)留下的脏网格。
    Repaint {
        new_id: u64,
        shrunk: bool,
        at: Instant,
    },
}

/// step_branch 的单步结果。
pub enum BranchStep {
    Pending,        // 流程进行中,保留状态下一帧继续
    Done,           // /branch 已注入,流程结束
    Failed(String), // 失败(超时/目标 tab 消失),交主循环显示提示浮层
}

pub struct Manager {
    pub sessions: Vec<Session>,
    pub active: usize,
    pub rows: u16, // 子区域行数(已扣掉底部 tab 栏)
    pub cols: u16,
    cwd: String,
    shell: String,
    scrollback: usize,
    /// claude 启动命令(复制 claude 会话用);默认 ["claude"]
    claude_command: Vec<String>,
}

impl Manager {
    pub fn new(
        rows: u16,
        cols: u16,
        cwd: String,
        shell: String,
        scrollback: usize,
        claude_command: Vec<String>,
    ) -> Self {
        Manager {
            sessions: Vec::new(),
            active: 0,
            rows,
            cols,
            cwd,
            shell,
            scrollback,
            claude_command,
        }
    }

    /// tab 的实时 cwd:优先 lsof 取进程当前 cwd(跟踪 `cd`),失败回退启动 cwd。
    /// `distrust_root` = 把 "/" 视为不可靠并回退启动 cwd:仅复制 claude 会话时用——因为 claude 会把
    /// 自身 cwd 设为 /(尤其 root 本身就是 claude 的 tab,如 `mtmux claude` / clone_claude 产物),
    /// 取 / 会让 `--continue` 找错目录。复制 shell 不开此项:shell 真在 / 下是合法的,应如实用。
    fn live_cwd(&self, idx: usize, distrust_root: bool) -> Option<String> {
        let s = self.sessions.get(idx)?;
        let mut live = s.pid().and_then(detect::effective_cwd);
        if distrust_root {
            live = live.filter(|p| p != "/");
        }
        Some(live.unwrap_or_else(|| s.cwd.clone()))
    }

    pub fn spawn_session(&mut self, title: impl Into<String>, prog: &str, args: &[String]) -> Result<()> {
        let s = Session::spawn(title, prog, args, &self.cwd, self.rows, self.cols, self.scrollback)?;
        self.sessions.push(s);
        self.active = self.sessions.len() - 1;
        Ok(())
    }

    pub fn new_shell(&mut self) -> Result<()> {
        let n = self.sessions.len() + 1;
        let shell = self.shell.clone();
        self.spawn_session(format!("shell{n}"), &shell, &[])
    }

    /// 复制指定 tab 为新 shell:在该 tab 的**实时 cwd**(lsof 取,跟踪 `cd`;失败回退启动 cwd)新开 shell。
    pub fn clone_session(&mut self, idx: usize) -> Result<()> {
        let Some(cwd) = self.live_cwd(idx, false) else {
            return Ok(());
        };
        let title = format!("{} 副本", self.sessions[idx].title);
        let shell = self.shell.clone();
        let s = Session::spawn(title, &shell, &[], &cwd, self.rows, self.cols, self.scrollback)?;
        self.sessions.push(s);
        self.active = self.sessions.len() - 1;
        Ok(())
    }

    /// 新开一个 tab,`claude --resume <session_id> [--model <model>]` 接续指定会话;返回新 tab 索引。
    /// 实时 cwd(distrust_root:claude 进程 cwd=/ 时回退启动 cwd)。`title` = 新 tab 标题(= 用户定的名)。
    /// `model` = 源会话当前模型(从 /status 解析),让 fork 继承(含 1M),None 则不指定退回默认。
    pub fn spawn_claude_resume(
        &mut self,
        idx: usize,
        session_id: &str,
        model: Option<&str>,
        title: &str,
    ) -> Result<usize> {
        let Some(cwd) = self.live_cwd(idx, true) else {
            return Ok(usize::MAX); // 源 tab 不存在,无新 tab
        };
        let (prog, args) = resume_invocation(&self.claude_command, session_id, model);
        let s = Session::spawn(title, &prog, &args, &cwd, self.rows, self.cols, self.scrollback)?;
        self.sessions.push(s);
        self.active = self.sessions.len() - 1;
        Ok(self.active)
    }

    /// "复制 claude 会话"弹窗的预填默认名:`{源 tab 标题}-fork-{新tab序号}-{随机数}`(序号=新 tab 1-based 位置)。
    pub fn default_branch_name(&self, tab: usize) -> String {
        let base = self
            .sessions
            .get(tab)
            .map(|s| s.title.clone())
            .unwrap_or_default();
        let seq = self.sessions.len() + 1;
        format!("{}-fork-{}-{}", base, seq, rand_suffix())
    }

    /// session 稳定 id → 当前索引(找不到 = 已关闭/回收)。分支状态机每步用它定位目标 tab。
    fn index_of(&self, id: u64) -> Option<usize> {
        self.sessions.iter().position(|s| s.id == id)
    }

    /// 开启"复制 claude 会话"流程:claude tab → 返回初始 `Probe` 状态(主循环逐帧 step_branch 推进);
    /// 非 claude(复验失败)→ 降级复制 shell 并返回 None。**不阻塞**:只抓 baseline + 起始状态。
    /// `name` = 用户在弹窗里定的新名(透传到 spawn 标题与 `/branch <name>`)。
    pub fn begin_branch(&mut self, tab: usize, name: String) -> Option<BranchFlow> {
        if !self.is_claude_tab(tab) {
            let _ = self.clone_session(tab); // 复验:已不是 claude → 降级复制 shell
            return None;
        }
        let s = self.sessions.get_mut(tab)?;
        s.drain(); // 先排空,baseline 才反映当前已到的全部输出(否则旧 "Session ID" 滞留会被误当新 id)
        let src_id = s.id;
        let baseline = session_ids(&s.screen_text());
        crate::dbg::log(&format!("branch: begin src_id={src_id} name={name:?} baseline={baseline:?}"));
        let now = Instant::now();
        Some(BranchFlow::Probe {
            src_id,
            name,
            baseline,
            esc_sent: false,
            status_sent: false,
            act_at: now,
            deadline: now, // 占位,status 发出后才真正设
        })
    }

    /// 推进分支状态机一小步(非阻塞)。主循环每帧在 drain_all 之后调用,读到的是最新 parser 状态。
    /// 所有目标 tab 都按 id 重解析索引,消失即安全 Failed。
    pub fn step_branch(&mut self, flow: &mut BranchFlow) -> BranchStep {
        let now = Instant::now();
        match flow {
            BranchFlow::Probe {
                src_id,
                name,
                baseline,
                esc_sent,
                status_sent,
                act_at,
                deadline,
            } => {
                if now < *act_at {
                    return BranchStep::Pending;
                }
                let Some(idx) = self.index_of(*src_id) else {
                    return BranchStep::Failed("源 tab 已关闭,已取消分支。".into());
                };
                if !*esc_sent {
                    self.sessions[idx].write_input(b"\x1b"); // 清输入(最坏丢草稿,绝不误发)
                    *esc_sent = true;
                    *act_at = now + Duration::from_millis(120);
                    return BranchStep::Pending;
                }
                if !*status_sent {
                    self.sessions[idx].write_input(b"/status\r");
                    *status_sent = true;
                    *deadline = now + Duration::from_millis(2500);
                    *act_at = now + Duration::from_millis(50);
                    return BranchStep::Pending;
                }
                if now > *deadline {
                    self.sessions[idx].write_input(b"\x1b"); // 关掉可能弹出的面板
                    crate::dbg::log("branch: probe TIMEOUT");
                    return BranchStep::Failed(
                        "未能读取 session id(/status 解析超时),已取消。可重试。".into(),
                    );
                }
                let text = self.sessions[idx].screen_text();
                if looks_like_status_panel(&text) {
                    if let Some(id) = session_ids(&text)
                        .into_iter()
                        .rev()
                        .find(|id| !baseline.contains(id))
                    {
                        self.sessions[idx].write_input(b"\x1b"); // 关 /status 面板
                        let model = parse_model(&text); // 让 fork 继承源会话当前模型(含 1M)
                        let title = std::mem::take(name); // 用户定的名 → tab 标题
                        crate::dbg::log(&format!("branch: parsed id={id} model={model:?} name={title:?}"));
                        match self.spawn_claude_resume(idx, &id, model.as_deref(), &title) {
                            Ok(new_idx) if new_idx != usize::MAX => {
                                let new_id = self.sessions[new_idx].id;
                                crate::dbg::log(&format!("branch: spawned resume tab idx={new_idx}, enter WaitReady"));
                                *flow = BranchFlow::WaitReady {
                                    new_id,
                                    name: title,
                                    next_probe: now + Duration::from_millis(400),
                                    deadline: now + Duration::from_secs(15), // API 慢时给足加载时间(非阻塞,放宽无代价)
                                };
                                return BranchStep::Pending;
                            }
                            Ok(_) => return BranchStep::Failed("源 tab 不存在,已取消。".into()),
                            Err(e) => {
                                crate::dbg::log(&format!("branch: spawn_claude_resume ERR={e}"));
                                return BranchStep::Failed(format!("启动 claude --resume 失败:{e}"))
                            }
                        }
                    }
                }
                *act_at = now + Duration::from_millis(50);
                BranchStep::Pending
            }
            BranchFlow::WaitReady {
                new_id,
                name,
                next_probe,
                deadline,
            } => {
                let Some(idx) = self.index_of(*new_id) else {
                    return BranchStep::Failed("新 tab 已关闭,分支中止。".into());
                };
                if now > *deadline {
                    crate::dbg::log("branch: wait_ready TIMEOUT(未自动 /branch)");
                    return BranchStep::Failed(
                        "新 claude 加载超时,未自动 /branch,可在新 tab 手动输入 /branch。".into(),
                    );
                }
                // claude 只有在输入框就绪时才会回应 /status 弹面板 → 面板出现=确认就绪
                if looks_like_status_panel(&self.sessions[idx].screen_text()) {
                    crate::dbg::log("branch: WaitReady 面板出现,就绪→CloseStatus");
                    *flow = BranchFlow::CloseStatus {
                        new_id: *new_id,
                        name: std::mem::take(name),
                        attempts: 0,
                        act_at: now,
                    };
                    return BranchStep::Pending;
                }
                if now >= *next_probe {
                    self.sessions[idx].write_input(b"/status\r"); // 加载中途注入会被丢弃,故定时补发
                    *next_probe = now + Duration::from_millis(700);
                }
                BranchStep::Pending
            }
            BranchFlow::CloseStatus {
                new_id,
                name,
                attempts,
                act_at,
            } => {
                if now < *act_at {
                    return BranchStep::Pending;
                }
                let Some(idx) = self.index_of(*new_id) else {
                    return BranchStep::Failed("新 tab 已关闭,分支中止。".into());
                };
                // 面板已收 或 重试用尽(best-effort)→ 进入逐字输入 `/branch <name>`
                if !looks_like_status_panel(&self.sessions[idx].screen_text()) || *attempts >= 3 {
                    let nm = name.trim();
                    // nm 为空(理论不至于)退化为裸 /branch,claude 自动命名
                    let cmd = if nm.is_empty() {
                        "/branch".to_string()
                    } else {
                        format!("/branch {nm}")
                    };
                    let chars: Vec<char> = cmd.chars().filter(|c| !c.is_control()).collect();
                    *flow = BranchFlow::BranchType {
                        new_id: *new_id,
                        chars,
                        pos: 0,
                        next_at: now + Duration::from_millis(120),
                    };
                    return BranchStep::Pending;
                }
                self.sessions[idx].write_input(b"\x1b");
                *attempts += 1;
                *act_at = now + Duration::from_millis(150);
                BranchStep::Pending
            }
            BranchFlow::BranchType {
                new_id,
                chars,
                pos,
                next_at,
            } => {
                if now < *next_at {
                    return BranchStep::Pending;
                }
                let Some(idx) = self.index_of(*new_id) else {
                    return BranchStep::Failed("新 tab 已关闭,分支中止。".into());
                };
                if *pos < chars.len() {
                    let mut buf = [0u8; 4];
                    let s = chars[*pos].encode_utf8(&mut buf);
                    self.sessions[idx].write_input(s.as_bytes());
                    *pos += 1;
                    // 输完最后一字后停顿 450ms 再回车(让自动补全面板消散),其余每字 35ms
                    *next_at = now
                        + if *pos == chars.len() {
                            Duration::from_millis(450)
                        } else {
                            Duration::from_millis(35)
                        };
                    return BranchStep::Pending;
                }
                self.sessions[idx].write_input(b"\r"); // 单独回车提交 `/branch <name>`
                crate::dbg::log("branch: /branch <name> 提交完成,进入整屏重绘");
                // 给 claude 一点时间渲染 /branch 结果,再做 resize 抖动重绘
                *flow = BranchFlow::Repaint {
                    new_id: *new_id,
                    shrunk: false,
                    at: now + Duration::from_millis(900),
                };
                BranchStep::Pending
            }
            BranchFlow::Repaint {
                new_id,
                shrunk,
                at,
            } => {
                if now < *at {
                    return BranchStep::Pending;
                }
                let Some(idx) = self.index_of(*new_id) else {
                    return BranchStep::Failed("新 tab 已关闭,分支中止。".into());
                };
                let (rows, cols) = (self.rows, self.cols);
                if !*shrunk {
                    // 缩 1 行触发 SIGWINCH(改行不强制重新折行,扰动比改列小)
                    self.sessions[idx].resize(rows.saturating_sub(1).max(2), cols);
                    *shrunk = true;
                    *at = now + Duration::from_millis(200);
                    return BranchStep::Pending;
                }
                self.sessions[idx].resize(rows, cols); // 复原 → 第二次 SIGWINCH → claude 整屏重画干净一帧
                crate::dbg::log("branch: repaint nudge done,流程结束");
                BranchStep::Done
            }
        }
    }

    /// 指定 tab 是否在跑 claude(进程树探测;ps 不可用 → false 保守降级)。
    pub fn is_claude_tab(&self, idx: usize) -> bool {
        self.sessions
            .get(idx)
            .and_then(|s| s.pid())
            .map(detect::claude_running)
            .unwrap_or(false)
    }

    /// 指定 tab 是否"正在执行"(近 500ms 有持续 PTY 输出);用于确认弹窗的忙态提示。
    pub fn is_busy(&self, idx: usize) -> bool {
        self.sessions
            .get(idx)
            .map(|s| s.idle_for() < Duration::from_millis(500))
            .unwrap_or(false)
    }

    /// 关闭指定 tab(右键"删除")。返回关闭后是否还剩 session。
    pub fn close_at(&mut self, idx: usize) -> bool {
        if idx >= self.sessions.len() {
            return !self.sessions.is_empty();
        }
        let mut s = self.sessions.remove(idx);
        s.kill();
        if self.active > idx || (self.active == idx && self.active > 0) {
            self.active -= 1;
        }
        if self.active >= self.sessions.len() && !self.sessions.is_empty() {
            self.active = self.sessions.len() - 1;
        }
        !self.sessions.is_empty()
    }

    pub fn active_mut(&mut self) -> Option<&mut Session> {
        self.sessions.get_mut(self.active)
    }

    pub fn active_ref(&self) -> Option<&Session> {
        self.sessions.get(self.active)
    }

    pub fn switch_to(&mut self, idx: usize) {
        if idx < self.sessions.len() {
            self.active = idx;
        }
    }

    pub fn next(&mut self) {
        if !self.sessions.is_empty() {
            self.active = (self.active + 1) % self.sessions.len();
        }
    }

    pub fn prev(&mut self) {
        if !self.sessions.is_empty() {
            self.active = (self.active + self.sessions.len() - 1) % self.sessions.len();
        }
    }

    pub fn close_active(&mut self) {
        if self.sessions.is_empty() {
            return;
        }
        let mut s = self.sessions.remove(self.active);
        s.kill();
        if self.active >= self.sessions.len() && !self.sessions.is_empty() {
            self.active = self.sessions.len() - 1;
        }
    }

    pub fn rename_active(&mut self, name: String) {
        if let Some(s) = self.active_mut() {
            s.title = name;
        }
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.rows = rows;
        self.cols = cols;
        for s in &mut self.sessions {
            s.resize(rows, cols);
        }
    }

    /// 排空所有 session(非当前的也要排空,否则后台 channel 堆积)。
    pub fn drain_all(&mut self) -> bool {
        let mut got = false;
        for s in &mut self.sessions {
            if s.drain() {
                got = true;
            }
        }
        got
    }

    /// 回收已退出的 session,修正 active 索引。返回是否删除过(调用方据此置 dirty 重绘)。
    /// 判定用 channel Disconnected(EOF 后才断,保证残留输出已 drain),不用 try_wait,
    /// 以免子进程退出前最后一批输出还在路上就把 session 删掉。
    pub fn reap(&mut self) -> bool {
        let mut removed = false;
        let mut i = 0;
        while i < self.sessions.len() {
            if !self.sessions[i].is_connected() {
                let mut dead = self.sessions.remove(i);
                dead.kill();
                removed = true;
                if self.active > i {
                    self.active -= 1;
                }
                // active == i: 删除后该位现在指向下一个,索引不变
                // 不自增 i:remove 后元素前移
            } else {
                i += 1;
            }
        }
        if self.active >= self.sessions.len() && !self.sessions.is_empty() {
            self.active = self.sessions.len() - 1;
        }
        removed
    }

    pub fn kill_all(&mut self) {
        for s in &mut self.sessions {
            s.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 用 /bin/echo 当 "shell":spawn 成功即返回,进程秒退,测试无副作用残留。
    fn mgr() -> Manager {
        Manager::new(24, 80, "/tmp".into(), "/bin/echo".into(), 100, vec!["claude".into()])
    }

    #[test]
    fn resume_invocation_appends_resume_id() {
        let id = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
        let (p, a) = resume_invocation(
            &["claude".into(), "--permission-mode".into(), "acceptEdits".into()],
            id,
            None,
        );
        assert_eq!(p, "claude");
        assert_eq!(a, vec!["--permission-mode", "acceptEdits", "--resume", id]);
        // 默认 ["claude"] + model → 追加 --model
        let (p2, a2) = resume_invocation(&["claude".into()], id, Some("claude-opus-4-8[1m]"));
        assert_eq!(p2, "claude");
        assert_eq!(a2, vec!["--resume", id, "--model", "claude-opus-4-8[1m]"]);
        // 配置已含 --model → 不重复追加(显式配置优先)
        let (_p3, a3) = resume_invocation(
            &["claude".into(), "--model".into(), "sonnet".into()],
            id,
            Some("claude-opus-4-8[1m]"),
        );
        assert_eq!(a3, vec!["--model", "sonnet", "--resume", id]);
        // 连写 --model=x 形式也算"已含",不重复追加
        let (_p4, a4) = resume_invocation(
            &["claude".into(), "--model=sonnet".into()],
            id,
            Some("claude-opus-4-8[1m]"),
        );
        assert_eq!(a4, vec!["--model=sonnet", "--resume", id]);
    }

    #[test]
    fn parse_model_from_status() {
        // 1M 全名 → 原样取
        assert_eq!(
            parse_model("Version: 2.1.181\nModel:          claude-opus-4-8[1m]\ncwd: /x\n").as_deref(),
            Some("claude-opus-4-8[1m]")
        );
        // 别名带括号补充 → 去掉括号
        assert_eq!(
            parse_model("Model: opus (claude-opus-4-8)\n").as_deref(),
            Some("opus")
        );
        // 无 Model 行 / 占位(以 / 开头)→ None
        assert!(parse_model("Session ID: x\ncwd: /y\n").is_none());
        assert!(parse_model("Model: /unknown\n").is_none());
        // 严格 "Model:" 前缀:"Model has changed: …" 不误命中(否则拼出非法 --model)
        assert!(parse_model("Model has changed: use opus\n").is_none());
        // 多个候选时取面板那行(底部);倒序扫,取最后一个 Model: 行
        let multi = "Model: oldmention\n...\nModel: claude-opus-4-8[1m]\ncwd: /x\n";
        assert_eq!(parse_model(multi).as_deref(), Some("claude-opus-4-8[1m]"));
    }

    #[test]
    fn session_ids_parsing_and_baseline() {
        let b = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
        let a = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
        // 真实 /status 文本片段(多空格 + version 行干扰)→ 同行约束只取 Session ID 行的 uuid
        let txt = format!(
            "Version:          2.1.179\n  Session name:     /rename to add a name\n  \
             Session ID:       {b}\n  cwd: /tmp\n"
        );
        assert_eq!(session_ids(&txt), vec![b.to_string()]);
        // 没有 Session ID 行 / 行内无 uuid → 空
        assert!(session_ids("Version: 2.1.179\ncwd: /tmp\n").is_empty());
        assert!(session_ids("Session ID: (none)\n").is_empty());
        // version 的点分数字不是 uuid,不误匹配
        assert!(find_uuid("2.1.179 not-a-uuid").is_none());
        // baseline 过滤:旧屏含 A,注入后出现 B → 取新出现的 B(绝不取旧 A)
        let after = format!("Session ID: {a}\n...\nSession ID: {b}\n");
        let baseline = [a.to_string()];
        let fresh = session_ids(&after).into_iter().rev().find(|id| !baseline.contains(id));
        assert_eq!(fresh.as_deref(), Some(b));
    }

    #[test]
    fn status_panel_signature() {
        // 真 /status 面板:Session ID + 面板专有字段 → true
        assert!(looks_like_status_panel(
            "Version: 2.1.179\nSession name: x\nSession ID: bbbb\ncwd: /tmp\n"
        ));
        // 聊天里偶发提到 "Session ID: <uuid>" 但无面板字段 → false(不会被误读)
        assert!(!looks_like_status_panel(
            "assistant: the Session ID: aaaaaaaa-... is shown by /status\n"
        ));
        assert!(!looks_like_status_panel("just some output\n"));
    }

    #[test]
    fn clone_adds_tab_and_focuses() {
        // 注:clone_session 现用「实时 cwd」(lsof),但测试的假 shell /bin/echo 秒退,
        // 死进程的 cwd 不确定 → 不断言具体 cwd;只验 manager 控制得了的部分:加 tab/标题/聚焦。
        let mut m = mgr();
        m.spawn_session("a", "/bin/echo", &[]).unwrap();
        assert_eq!(m.sessions.len(), 1);
        m.clone_session(0).unwrap();
        assert_eq!(m.sessions.len(), 2);
        assert!(!m.sessions[1].cwd.is_empty()); // cwd 已设(实时或回退启动 cwd)
        assert!(m.sessions[1].title.contains("副本"));
        assert_eq!(m.active, 1); // 克隆后聚焦新 tab
    }

    #[test]
    fn rand_suffix_in_range() {
        for _ in 0..200 {
            assert!(rand_suffix() < 10000);
        }
    }

    #[test]
    fn begin_branch_non_claude_degrades_to_clone() {
        // /bin/echo 不是 claude(进程也秒退)→ is_claude_tab=false → 不进分支流程,降级复制 shell
        let mut m = mgr();
        m.spawn_session("a", "/bin/echo", &[]).unwrap();
        let flow = m.begin_branch(0, "a-fork-2-1".into());
        assert!(flow.is_none());
        assert_eq!(m.sessions.len(), 2); // 降级 clone_session 加了一个 tab
    }

    #[test]
    fn step_branch_aborts_when_source_gone() {
        // 源 tab 的 id 不存在(已关/回收)→ step 必须安全 Failed,绝不注入到错误 tab
        let mut m = mgr();
        let mut flow = BranchFlow::Probe {
            src_id: 9_999_999,
            name: "x".into(),
            baseline: vec![],
            esc_sent: false,
            status_sent: false,
            act_at: Instant::now() - Duration::from_millis(1),
            deadline: Instant::now(),
        };
        assert!(matches!(m.step_branch(&mut flow), BranchStep::Failed(_)));
        // 后续阶段目标 tab 消失同样 Failed
        let mut wr = BranchFlow::WaitReady {
            new_id: 9_999_999,
            name: "x".into(),
            next_probe: Instant::now(),
            deadline: Instant::now() + Duration::from_secs(9),
        };
        assert!(matches!(m.step_branch(&mut wr), BranchStep::Failed(_)));
    }

    #[test]
    fn step_branch_probe_throttles_before_act_at() {
        // act_at 在未来 → 本帧不动作,返回 Pending(节流,确保非阻塞逐帧推进)
        let mut m = mgr();
        let mut flow = BranchFlow::Probe {
            src_id: 1,
            name: "x".into(),
            baseline: vec![],
            esc_sent: false,
            status_sent: false,
            act_at: Instant::now() + Duration::from_secs(5),
            deadline: Instant::now(),
        };
        assert!(matches!(m.step_branch(&mut flow), BranchStep::Pending));
    }

    #[test]
    fn close_at_fixes_active_index() {
        let mut m = mgr();
        for t in ["a", "b", "c"] {
            m.spawn_session(t, "/bin/echo", &[]).unwrap();
        }
        m.active = 2;
        assert!(m.close_at(0)); // 删第一个,active 应 2→1
        assert_eq!(m.sessions.len(), 2);
        assert_eq!(m.active, 1);
    }
}
