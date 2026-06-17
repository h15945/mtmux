# mtmux

极简命令行多路复用器:**多 session + 底部 tab 栏**,配合 Ghostty(或任意带 tab 的终端)顶部原生 tab 凑成**二级 tab**——
顶部切项目、底部切会话。单进程、不 detach(终端 tab 开着即存活)。

随附 **`mtmux-claude-tree`**:树状查看所有 Claude Code 会话并一键跳转;以及"复制 claude 会话"——把当前 claude 对话**原生分叉**到新 tab,方便并行推进同一对话的不同分支。

## 前置要求

- **macOS**(进程探测用 `ps`/`lsof`,为 macOS 编写)。
- **真终端**:Ghostty / Terminal.app / iTerm2 等;不能在非 tty 环境跑。
- 终端需把 **Option 当 Meta**(否则 Alt 快捷键无效):Ghostty 设 `macos-option-as-alt = true`;Terminal.app 勾「将 Option 用作 Meta 键」。
- **Rust / cargo**:编译 mtmux 用。
- **python3 ≥ 3.11**:`mtmux-claude-tree` 用(读配置依赖标准库 `tomllib`)。
- 可选 **claude**(Claude Code CLI):用到"复制 claude 会话"和 `mtmux-claude-tree` 跳转时需要。

## 安装

```bash
cd path/to/mtmux
./install.sh                              # 装 mtmux + mtmux-claude-tree 到 ~/.local/bin
INSTALL_DIR=/usr/local/bin ./install.sh   # 自定义安装目录
```

`install.sh` 会编译 mtmux,把 `mtmux` 二进制与 `mtmux-claude-tree` 脚本装到同一目录,并在
`~/.config/mtmux/config.toml` 不存在时拷一份默认配置(不覆盖已有)。确保安装目录在 `PATH` 中。

## 启动

```bash
mtmux                 # 首个 session 在当前目录起 $SHELL
mtmux claude          # 首个 session 直接跑 claude
MTMUX_CWD=/path mtmux  # 指定起始目录
```

## 快捷键

| 键 | 作用 |
|---|---|
| `Alt+q` | **退出**(唯一退出键) |
| `Alt+t` | 新建 session(起 shell) |
| `Alt+w` | 关闭当前 session(关到 0 个则退出) |
| `Alt+1`…`Alt+9` | 切到第 N 个 session |
| `Alt+h` / `Alt+l` | 上一个 / 下一个 session |
| `Alt+,` | 重命名当前 session(打字 → Enter 确认 / Esc 取消) |
| `Alt+d` | **复制 shell**:在当前 tab 的实时目录新开 shell |
| `Alt+f` | **复制 claude 会话**:当前 tab 在跑 claude → 分叉到新 tab;**非 claude → 降级为复制 shell** |
| 其它键 | 转发给当前 session(含 `Ctrl+q`——它不是退出键) |

> 全局 Alt 键(`q/t/w/h/l/,/d/f/数字`)会被 mtmux 拦截,内层 app 收不到。
> 不想让 `Alt+d`/`Alt+f` 被占用,可在配置里改键或设为空串禁用(见下)。

## 鼠标

| 操作 | 作用 |
|---|---|
| 左键点底部 tab | 切到该 session |
| 左键点 tab 栏末尾的 `+` | **新建 session**(起 shell,等价 `Alt+t`) |
| 右键点底部 tab | 弹出该 tab 的上下文菜单:`改名 / 复制 shell / (复制 claude 会话) / 删除`——**"复制 claude 会话"仅 claude tab 才有** |
| 菜单内移动鼠标 | 高亮鼠标所指项 |
| 菜单内左键点项 | 执行该项;点菜单外 = 关闭菜单 |
| 会话区内滚轮 | claude 等开了鼠标的 app → 滚动**转发给 app**(如上下滚 claude 主内容);普通 shell → 滚 mtmux **自身回看缓冲** |
| 会话区内点击 / 拖动 | claude 等 TUI app → **转发给 app**(可点按钮/菜单项、拖选等);普通 shell 不响应 |
| **Shift + 拖动** | 走终端**原生选区**,选中/复制文本(绕过 mtmux 鼠标捕获) |

> mtmux 只在**底部 tab 栏**那一行拦截鼠标(切换/菜单);**会话区内**的鼠标默认交给当前 app
> 或用于自身滚动。想用终端原生选区复制文本时按住 **Shift** 再拖。

## 复制 claude 会话

按 `Alt+f`(或右键菜单)时,mtmux 检测该 tab 是否在跑 claude:

- 在 → 新 tab 跑 `<claude 命令> --continue --fork-session`:`--continue` 接续该目录最近活跃的会话
  (会自动跟随你在 claude 内对**同目录**会话的 `/resume` 切换),`--fork-session` 复刻成新会话 id,**原会话不动**。
- 不在 → 降级为复制 shell。

claude 启动命令读自配置 `[claude].command`,与 `mtmux-claude-tree` 跳转共用同一份。

> **注意**:同一目录同时开两个 claude tab 时,`--continue` 按目录取最近会话,可能分叉成另一个 tab 的会话
> (claude 不对外暴露"每进程当前会话",外部工具无法区分)。不同目录则各自独立、准确。

## mtmux-claude-tree(查看 / 跳转会话)

树状查看所有 Claude 会话(按 fork 父/子/孙关系缩进),可交互跳转:

```bash
mtmux-claude-tree           # 按项目分组,树状列出全部会话
mtmux-claude-tree -i        # 交互选择(↑↓/鼠标),回车进入(claude --resume)
mtmux-claude-tree -c        # 只看当前目录(加 -R 含子目录)
mtmux-claude-tree -f        # 只看含 fork 的树
mtmux-claude-tree -h        # 全部参数
```

跳转用的 claude 命令同样读 `[claude].command`(读不到则用 `claude`)。

## 配置

配置文件 `~/.config/mtmux/config.toml`(遵循 `$XDG_CONFIG_HOME`;`MTMUX_CONFIG` 可覆盖路径)。
**所有项可省略,省略=默认;解析出错不崩**(坏项打警告并回退默认)。完整模板见 `config.toml.example`。可配:

- **快捷键** `[keys]`:quit / new_tab / close_tab / prev_tab / next_tab / rename_tab / clone_shell / clone_claude,
  值为 `"mod+key"`(mod = alt/ctrl/shift 可叠加;key = 单字符 / comma / period / space);
  `switch_mod` 决定切 tab 的修饰键(默认 alt → `alt+1..9`)。clone_shell/clone_claude 设为空串 `""` = 禁用该快捷键(只走右键菜单)。
- **`[general]`**:`scroll_lines`(滚轮一格几行)、`scrollback`(回看缓冲行数)、`shell`(默认 shell)。
- **`[theme]`**:tab 栏 / 提示 / 菜单配色;取值 命名色 / `idx:N` / `#RRGGBB`,留空 = 保持默认。
- **`[claude] command`**:claude 启动命令,**数组**形式(一个 token 一个元素,**不要写 alias 名**)。
  例:`command = ["claude", "--permission-mode", "acceptEdits"]`。默认 `["claude"]`。

> 改配置需**重启 mtmux** 生效(无热重载)。
