# mtmux

极简命令行多路复用器:**多 session + 底部 tab 栏**,配合 Ghostty(或任意带 tab 的终端)顶部原生 tab 凑成**二级 tab**——
顶部切项目、底部切会话。单进程、不 detach(终端 tab 开着即存活)。

随附 **`mtmux-claude-tree`**:树状查看所有 Claude Code 会话并一键跳转;以及"复制 claude 会话"——把**被点 tab 的当前会话**精确分支到新 tab(经 `/status` 探测会话 id + 自动 `/branch`),方便并行推进同一对话的不同分支。

![使用演示](docs/demo.gif)

## 快速开始(直接使用,无需 Rust)

下载对应架构的**预编译发行包**,解压后跑包内 `install.sh` 即可——全程不需要 cargo/rust。

### 前置要求

- **macOS**(进程探测用 `ps`/`lsof`,为 macOS 编写)。
- **真终端**:Ghostty / Terminal.app / iTerm2 等;不能在非 tty 环境跑。
- 终端需把 **Option 当 Meta**(否则 Alt 快捷键无效):Ghostty 设 `macos-option-as-alt = true`;Terminal.app 勾「将 Option 用作 Meta 键」。
- **python3 ≥ 3.11**(可选):仅 `mtmux-claude-tree` 需要(读配置依赖标准库 `tomllib`)。
- **claude**(Claude Code CLI,可选):用到"复制 claude 会话"和 `mtmux-claude-tree` 跳转时需要。

### 安装

按 CPU 架构选包(`uname -m` 查看:`arm64` → Apple Silicon,`x86_64` → Intel):

- `mtmux-<版本>-darwin-arm64.zip`(Apple Silicon)
- `mtmux-<版本>-darwin-x86_64.zip`(Intel)

```bash
unzip mtmux-<版本>-darwin-<架构>.zip
cd mtmux-<版本>-darwin-<架构>
./install.sh                              # 装到 ~/.local/bin
INSTALL_DIR=/usr/local/bin ./install.sh   # 自定义安装目录
```

包内 `install.sh` 只做拷贝(不编译):把 `mtmux` 二进制与 `mtmux-claude-tree` 装到同一目录,去掉
macOS 下载隔离属性(避免 Gatekeeper 拦截),并在 `~/.config/mtmux/config.toml` 不存在时拷一份默认配置
(不覆盖已有)。确保安装目录在 `PATH` 中。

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
| `Alt+f` | **复制 claude 会话(分支)**:跑 claude → 确认框 → 注入 `/status` 取精确会话 → 新 tab resume 它 → 自动 `/branch` 分叉;**非 claude → 降级复制 shell** |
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

## 复制 claude 会话(分支)

目的:从**被点 tab 的当前会话**精确分支出一个**子会话**(在 mtmux-claude-tree 里显示为父→子),用来并行推进同一对话的不同走向。

按 `Alt+f`(或右键菜单"复制 claude 会话")时,若该 tab 在跑 claude:

1. **先弹确认框**(不直接动会话):说明"将向该会话发送 `/status` 探测 session id —— 会清掉未发送草稿、面板会闪一下"。
   若该 tab **正在执行**,确认框会多一行 `⚠ claude 正在执行` 提示。`Y`/`Enter` 确认,`N`/`Esc` 取消。
2. 确认后:mtmux 向该 tab 注入 `/status` 读出它**当前**的 session id(精确、跟随你在 claude 内的 `/resume` 切换),
   再新开一个 tab 跑 `<claude 命令> --resume <id>`。
3. **新 tab 的 claude 加载完后,mtmux 自动注入 `/branch`** → claude 写入父子链接、分叉出子会话并切过去(原 tab 不动)。**全自动,无需你手动操作。**
4. 若读不到 id(/status 解析超时)→ 弹错误提示并取消,**不会创建错 tab**。

非 claude tab 的 `Alt+f` → 直接复制 shell。

> **为什么这样设计(都已实测)**:claude 不对外暴露"每进程当前会话",`--continue`(按目录最近)会在同目录多 tab 时认错、
> `--fork-session` 只做无链接平铺拷贝。唯一精确的途径是**问被点 tab 自己的 `/status`** —— 它给当前 id、跟随 `/resume`、按 tab 隔离,
> 所以**同目录开多个 claude tab 也不会认错**。父子分支由 claude 的 `/branch` 创建(mtmux 在新 tab 加载完后自动注入)。

> 代价:① 探测需向源会话注入 `/status`(已用确认框把关 + 注入前发 `Esc` 清输入,最坏只丢未发草稿、绝不误发消息);
> ② 整个过程**短暂卡顿**(探测 ≤2.5s + 等新 tab 加载 ≤4s,多数 1-3s),期间界面冻结属正常。

claude 启动命令读自配置 `[claude].command`,与 `mtmux-claude-tree` 跳转共用同一份。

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

## 从源码构建 / 开发

开发或自行编译需要额外装 **Rust / cargo**(使用者无需)。

```bash
git clone <repo> && cd mtmux
./install.sh                              # cargo build --release + 装到 ~/.local/bin
INSTALL_DIR=/usr/local/bin ./install.sh   # 自定义安装目录
```

仓库根的 `install.sh` 会先 `cargo build --release` 再安装——与发行包内那份「纯拷贝」的 `install.sh` 不是同一个。

### 打发行包

`./publish.sh` 按架构分别(交叉)编译并打 zip,产物落 `dist/`:

- `dist/mtmux-<版本>-darwin-arm64.zip`(Apple Silicon)
- `dist/mtmux-<版本>-darwin-x86_64.zip`(Intel)

每个 zip 内含对应架构的 `mtmux` 二进制 / `mtmux-claude-tree` / `config.toml.example` / `README.md` / 纯拷贝版 `install.sh`。
在任一 Mac 上都能出两份(脚本自动 `rustup target add`;某架构装不上或编不过会跳过并告警,不影响其它架构出包)。
使用者拿到 zip 后解压 → `cd` 进目录 → `./install.sh`,全程不需要 cargo。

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
