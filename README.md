# mtmux

**简体中文** | [English](README_EN.md)

Claude 专用的多 session 管理器:以多 tab 的方式管理 session,并附带一个 Claude 会话树(session tree)工具。

![使用演示](docs/demo.gif)

## 快速开始

下载对应架构的**预编译发行包**,解压后跑包内 `install.sh` 即可——全程不需要 cargo/rust。

### 前置要求

- **macOS**。
- **python3 ≥ 3.11**(可选):使用会话树工具 `mtmux-claude-tree` 时需要。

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

## 启动

在终端(Ghostty / Terminal.app 等)中输入:

```bash
mtmux                 # 首个 session 在当前目录起 $SHELL
mtmux claude          # 首个 session 直接跑 claude
MTMUX_CWD=/path mtmux  # 指定起始目录
```

## 鼠标

- 点 tab 切换、点 `+` 新建、右键 tab 出菜单、滚轮回看;鼠标也会转发给当前 session(如 claude 的鼠标操作)。
- **复制文本**:鼠标上报开着时**按住 Shift 拖选**即可复制;或按 **`Alt+m`** 关闭鼠标上报(底栏显 `[MOUSE OFF]`)后直接拖选,用完再按 `Alt+m` 恢复。

## 快捷键

> 终端需把 **Option 当 Meta**,否则 Alt 快捷键无效:Ghostty 设 `macos-option-as-alt = true`;Terminal.app 勾「将 Option 用作 Meta 键」。

快捷键可在配置文件中自定义,见「配置」节。

| 键 | 作用 |
|---|---|
| `Alt+q` | **退出**(唯一退出键) |
| `Alt+t` | 新建 session(起 shell) |
| `Alt+w` | 关闭当前 session(关到 0 个则退出) |
| `Alt+1`…`Alt+9` | 切到第 N 个 session |
| `Alt+h` / `Alt+l` | 上一个 / 下一个 session |
| `Alt+,` | 重命名当前 session(打字 → Enter 确认 / Esc 取消) |
| `Alt+d` | **复制 shell**:在当前 tab 的实时目录新开 shell |
| `Alt+f` | **复制 claude 会话(分支)**:基于当前 claude 会话分支出新 session,并开一个新 tab |
| `Alt+m` | **鼠标开关**:关掉鼠标上报以便用终端原生选区复制文本(底栏显 `[MOUSE OFF]`);再按恢复 |
| 其它键 | 转发给当前 session(含 `Ctrl+q`——它不是退出键) |


## 复制 claude 会话(分支)

按 `Alt+f`(或右键菜单"复制 claude 会话"):基于当前 claude 会话分支出一个新 session,并开一个新 tab。

- **前提**:当前 tab 正处于 claude 会话中。
- **原理**:读取 `/status` 获取 session 信息,再调用 `/branch` 创建新 session。
- **限制**:`/status` 可能打断 claude 当前输出,建议在 session 空闲时操作;操作时会给出提示,跟着提示走即可。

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

- **快捷键** `[keys]`:quit / new_tab / close_tab / prev_tab / next_tab / rename_tab / clone_shell / clone_claude / toggle_mouse,
  值为 `"mod+key"`(mod = alt/ctrl/shift 可叠加;key = 单字符 / comma / period / space);
  `switch_mod` 决定切 tab 的修饰键(默认 alt → `alt+1..9`)。clone_shell/clone_claude 设为空串 `""` = 禁用该快捷键(只走右键菜单)。
- **`[general]`**:`scroll_lines`(滚轮一格几行)、`scrollback`(回看缓冲行数)、`shell`(默认 shell)。
- **`[theme]`**:tab 栏 / 提示 / 菜单配色;取值 命名色 / `idx:N` / `#RRGGBB`,留空 = 保持默认。
- **`[claude] command`**:claude 启动命令,**数组**形式(一个 token 一个元素,**不要写 alias 名**)。
  例:`command = ["claude", "--permission-mode", "acceptEdits"]`。默认 `["claude"]`。

> 改配置需**重启 mtmux** 生效(无热重载)。
