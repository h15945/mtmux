// 一个 session = 一个 PTY + 一个 vt100 引擎 + 一个读线程。
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Instant;

use anyhow::Result;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

/// 进程内单调自增的 session 标识源。索引会因增删/回收漂移,id 不会 —— 非阻塞分支流程靠 id 锁定目标 tab。
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub struct Session {
    /// 稳定标识(spawn 时分配,终生不变);分支状态机用它而非索引定位 tab,避免被 reap/关 tab 漂移误伤。
    pub id: u64,
    pub title: String,
    pub parser: vt100::Parser,
    /// 当前回看偏移(0 = 贴底,实时)
    pub scrollback: usize,
    /// 启动时的工作目录(供"克隆该 tab"在同目录新开 session)
    pub cwd: String,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    rx: Receiver<Vec<u8>>,
    alive: bool,
    /// 最近一次收到 PTY 输出的时刻(用于"是否正在执行"的忙态判断)
    last_output: Instant,
}

impl Session {
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        title: impl Into<String>,
        prog: &str,
        args: &[String],
        cwd: &str,
        rows: u16,
        cols: u16,
        scrollback: usize,
    ) -> Result<Session> {
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let mut cmd = CommandBuilder::new(prog);
        for a in args {
            cmd.arg(a);
        }
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        let child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave); // 父进程关闭 slave,子进程退出可正确收到 EOF

        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Session {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            title: title.into(),
            parser: vt100::Parser::new(rows, cols, scrollback),
            scrollback: 0,
            cwd: cwd.to_string(),
            master: pair.master,
            writer,
            child,
            rx,
            alive: true,
            last_output: Instant::now(),
        })
    }

    /// 排空读 channel 喂给 parser;返回是否有新数据(用于决定重绘)。
    pub fn drain(&mut self) -> bool {
        let mut got = false;
        loop {
            match self.rx.try_recv() {
                Ok(data) => {
                    self.parser.process(&data);
                    self.last_output = Instant::now();
                    got = true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.alive = false;
                    break;
                }
            }
        }
        got
    }

    pub fn write_input(&mut self, bytes: &[u8]) {
        if self.scrollback != 0 {
            self.scrollback = 0;
            self.parser.screen_mut().set_scrollback(0); // 有输入 -> 回到底部
        }
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.parser.screen_mut().set_size(rows, cols);
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    pub fn scroll_up(&mut self, n: usize) {
        let cur = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(cur.saturating_add(n)); // vt100 内部再 clamp 到上限
        self.scrollback = self.parser.screen().scrollback();
    }

    pub fn scroll_down(&mut self, n: usize) {
        let cur = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(cur.saturating_sub(n));
        self.scrollback = self.parser.screen().scrollback();
    }

    /// app 当前订阅的鼠标协议模式(None/Press/PressRelease/ButtonMotion/AnyMotion)。
    /// 调用方据此按事件类型过滤要转发的鼠标事件(见 input::should_forward_mouse)。
    pub fn mouse_mode(&self) -> vt100::MouseProtocolMode {
        self.parser.screen().mouse_protocol_mode()
    }

    /// app 是否用 SGR 编码鼠标(我们只发 SGR-1006 序列;非 SGR 则不转发,滚轮走自身 scrollback)。
    pub fn mouse_is_sgr(&self) -> bool {
        matches!(
            self.parser.screen().mouse_protocol_encoding(),
            vt100::MouseProtocolEncoding::Sgr
        )
    }

    /// reader channel 是否还连着。EOF(read 返回 0)= 所有 PTY 写端关闭后才断,
    /// 此时 channel 里残留输出已被 drain 排空 —— 用它判回收,避免丢子进程退出前最后一批输出。
    pub fn is_connected(&self) -> bool {
        self.alive
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
    }

    /// 子进程 PID(供 detect 探测进程树 / 取实时 cwd)。
    pub fn pid(&self) -> Option<u32> {
        self.child.process_id()
    }

    /// 距上次收到 PTY 输出多久(忙态判断:很短=正在产出)。
    pub fn idle_for(&self) -> std::time::Duration {
        self.last_output.elapsed()
    }

    /// 当前屏幕纯文本(供注入 /status 后解析 Session ID)。
    pub fn screen_text(&self) -> String {
        self.parser.screen().contents()
    }

    /// app 是否开启了 bracketed paste(DECSET 2004)。开启则粘贴应包 `\e[200~…\e[201~` 转发,
    /// claude 才会当成"一次粘贴"完整接收(不逐行提交、不误判为命令)。
    pub fn bracketed_paste(&self) -> bool {
        self.parser.screen().bracketed_paste()
    }
}
