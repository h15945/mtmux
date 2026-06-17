// 管理多个 session:增删、切换、重命名、尺寸传播、回收已退出的。
use anyhow::Result;

use crate::detect;
use crate::session::Session;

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

    /// 复制指定 tab 的 claude 会话:在实时 cwd 下跑 `claude_command + ["--continue","--fork-session"]`。
    /// `--continue` 取该目录最近活跃会话(跟随用户在 claude 内的同目录 `/resume` 切换),
    /// `--fork-session` 复刻成新 session id,原会话不动。
    pub fn clone_claude(&mut self, idx: usize) -> Result<()> {
        let Some(cwd) = self.live_cwd(idx, true) else {
            return Ok(());
        };
        let title = format!("{} claude", self.sessions[idx].title);
        // claude_command 配置层保证非空,仍做防御:首元素为程序,其余 + 续接/分叉参数为 args
        let prog = self
            .claude_command
            .first()
            .cloned()
            .unwrap_or_else(|| "claude".to_string());
        let mut args: Vec<String> = self.claude_command.iter().skip(1).cloned().collect();
        args.push("--continue".to_string());
        args.push("--fork-session".to_string());
        let s = Session::spawn(title, &prog, &args, &cwd, self.rows, self.cols, self.scrollback)?;
        self.sessions.push(s);
        self.active = self.sessions.len() - 1;
        Ok(())
    }

    /// 指定 tab 是否在跑 claude(进程树探测;ps 不可用 → false 保守降级)。
    pub fn is_claude_tab(&self, idx: usize) -> bool {
        self.sessions
            .get(idx)
            .and_then(|s| s.pid())
            .map(detect::claude_running)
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
