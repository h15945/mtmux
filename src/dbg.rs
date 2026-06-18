// 调试日志:仅当 MTMUX_DEBUG=/path 时把分支流程每步追加进该文件(默认关、零影响)。
// 临时排障用;定位后可移除或保留为隐藏开关。
use std::io::Write;

pub fn log(msg: &str) {
    if let Ok(path) = std::env::var("MTMUX_DEBUG") {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = writeln!(f, "{msg}");
        }
    }
}
