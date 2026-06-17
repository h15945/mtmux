// 进程探测(macOS):判断某 tab 的进程下是否在跑 claude、取其实时 cwd。
// claude 不对外暴露"当前 session id"(进程 cwd=/、不长开 jsonl),故 mtmux 只做两件事:
//   1. 判断 tab 在不在 claude 会话(进程树里有无 comm basename == "claude");
//   2. 取 tab 的实时 cwd(shell 前台跑 claude 时其 cwd = claude 启动目录),供 --continue 定位。
// 纯解析逻辑(parse_*)与 shell-out(ps/lsof)分离,前者可单测;ps/lsof 不可用时一律保守降级。
use std::collections::{HashMap, HashSet};
use std::process::{Command, Output};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// 在子线程跑命令并 drain 输出,主线程最多等 `ms`,超时返回 None。把可能卡住的 ps/lsof
/// (坏挂载/NFS)拦在事件循环外:卡住时主线程立即按策略保守降级、绝不冻结 UI。
/// 注:超时只解绑主线程的等待——孤儿子线程/子进程会驻留到命令自己返回(坏挂载下可能很久),
/// 其 send 落到已 drop 的 rx 上静默失败。对个人工具的偶发场景可接受;彻底收口需可 kill 的 Child。
fn output_timeout(prog: &str, args: &[&str], ms: u64) -> Option<Output> {
    let prog = prog.to_string();
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(Command::new(&prog).args(&args).output());
    });
    match rx.recv_timeout(Duration::from_millis(ms)) {
        Ok(Ok(out)) => Some(out),
        _ => None, // 超时 / 启动失败 → None
    }
}

/// 解析 `ps -axo pid=,ppid=,comm=` 输出:root_pid 自身或其后代里是否有 comm basename == "claude"。
/// 包含 root 自身——clone_claude 出的 tab 直接以 claude 为子进程,其 session.pid() 即 claude。
fn parse_has_claude(ps_out: &str, root_pid: u32) -> bool {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut comm: HashMap<u32, String> = HashMap::new();
    for line in ps_out.lines() {
        let mut parts = line.split_whitespace();
        let (Some(pid), Some(ppid)) = (parts.next(), parts.next()) else {
            continue;
        };
        let (Ok(pid), Ok(ppid)) = (pid.parse::<u32>(), ppid.parse::<u32>()) else {
            continue;
        };
        // comm 可能含空格(路径罕见含空格),把剩余 token 拼回
        let name = parts.collect::<Vec<_>>().join(" ");
        let base = name.rsplit('/').next().unwrap_or(&name).to_string();
        children.entry(ppid).or_default().push(pid);
        comm.insert(pid, base);
    }
    // 从 root_pid 向下 DFS
    let mut stack = vec![root_pid];
    let mut seen = HashSet::new();
    while let Some(p) = stack.pop() {
        if !seen.insert(p) {
            continue;
        }
        if comm.get(&p).map(|n| n == "claude").unwrap_or(false) {
            return true;
        }
        if let Some(ks) = children.get(&p) {
            stack.extend(ks);
        }
    }
    false
}

/// 解析 `lsof -p <pid> -d cwd -Fn` 输出:取第一条以 'n' 开头且为绝对路径的行(cwd 路径)。
fn parse_lsof_cwd(lsof_out: &str) -> Option<String> {
    for line in lsof_out.lines() {
        if let Some(rest) = line.strip_prefix('n') {
            if rest.starts_with('/') {
                return Some(rest.to_string());
            }
        }
    }
    None
}

/// root_pid(tab 的直接子进程)自身或后代里是否在跑 claude。ps 不可用/超时 → false(保守:降级复制 shell)。
/// 注:认 `claude` 进程名(本机为原生 Mach-O 可执行,comm == "claude");不去匹配 node 等
/// 间接名,以免对无关 node 进程误判(见 audit 文档"已知假设")。
pub fn claude_running(root_pid: u32) -> bool {
    match output_timeout("ps", &["-axo", "pid=,ppid=,comm="], 1000) {
        Some(o) if o.status.success() => {
            parse_has_claude(&String::from_utf8_lossy(&o.stdout), root_pid)
        }
        _ => false,
    }
}

/// 取进程实时 cwd。lsof 常因权限对部分 fd 报警告并以非零退出,故不看 status、只解析 stdout。
/// 超时/失败 → None(调用方回退到 session 的启动 cwd)。
pub fn effective_cwd(pid: u32) -> Option<String> {
    let out = output_timeout("lsof", &["-p", &pid.to_string(), "-d", "cwd", "-Fn"], 1000)?;
    parse_lsof_cwd(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_claude_direct_child() {
        // 100=shell(zsh),200=其子 claude
        let ps = "100 1 /bin/zsh\n200 100 /Users/me/.local/bin/claude\n300 1 /usr/bin/ssh\n";
        assert!(parse_has_claude(ps, 100));
    }

    #[test]
    fn has_claude_grandchild() {
        let ps = "100 1 /bin/zsh\n200 100 /bin/sh\n201 200 claude\n";
        assert!(parse_has_claude(ps, 100));
    }

    #[test]
    fn root_itself_is_claude() {
        // clone_claude 出的 tab:root 进程直接是 claude
        let ps = "500 1 /Users/me/.local/bin/claude\n";
        assert!(parse_has_claude(ps, 500));
    }

    #[test]
    fn no_claude_when_only_shell() {
        let ps = "100 1 /bin/zsh\n200 100 vim\n300 1 claude\n"; // 300 不是 100 的后代
        assert!(!parse_has_claude(ps, 100));
    }

    #[test]
    fn not_matched_by_substring() {
        // "claude-tree" / "myclaude" 的 basename 不等于 "claude",不应误判
        let ps = "100 1 /bin/zsh\n200 100 /Users/me/.local/bin/claude-tree\n201 100 myclaude\n";
        assert!(!parse_has_claude(ps, 100));
    }

    #[test]
    fn lsof_cwd_extracted() {
        let out = "p1234\nfcwd\nn/Users/me/data/app/ma_dev\n";
        assert_eq!(parse_lsof_cwd(out), Some("/Users/me/data/app/ma_dev".to_string()));
    }

    #[test]
    fn lsof_cwd_none_when_absent() {
        assert_eq!(parse_lsof_cwd("p1234\nfcwd\n"), None);
        assert_eq!(parse_lsof_cwd(""), None);
    }
}
