#!/usr/bin/env bash
# 安装 mtmux(Rust 二进制)+ mtmux-claude-tree(脚本)到同一目录,统一维护。
#
#   ./install.sh                 # 装到 ~/.local/bin
#   INSTALL_DIR=/usr/local/bin ./install.sh   # 自定义目录
#
# 依赖:cargo(编译 mtmux)、python3(运行 mtmux-claude-tree;读 [claude].command 需 py3.11+ 的 tomllib)。
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INSTALL_DIR="${INSTALL_DIR:-$HOME/.local/bin}"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/mtmux"

echo "==> 安装目录: $INSTALL_DIR"
mkdir -p "$INSTALL_DIR"

# 1. 编译并安装 mtmux 二进制
echo "==> 编译 mtmux (cargo build --release)"
( cd "$HERE" && cargo build --release )
install -m 0755 "$HERE/target/release/mtmux" "$INSTALL_DIR/mtmux"
echo "    已装 $INSTALL_DIR/mtmux"

# 2. 安装 mtmux-claude-tree 脚本
install -m 0755 "$HERE/bin/mtmux-claude-tree" "$INSTALL_DIR/mtmux-claude-tree"
echo "    已装 $INSTALL_DIR/mtmux-claude-tree"

# 3. 配置:不存在才拷示例(绝不覆盖用户已有配置)
if [ ! -e "$CONFIG_DIR/config.toml" ]; then
  mkdir -p "$CONFIG_DIR"
  cp "$HERE/config.toml.example" "$CONFIG_DIR/config.toml"
  echo "==> 已生成默认配置 $CONFIG_DIR/config.toml(按需改 [claude].command 等)"
else
  echo "==> 配置已存在,未改动: $CONFIG_DIR/config.toml"
fi

# 4. PATH 提示
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) echo "⚠️  $INSTALL_DIR 不在 PATH,请加入 shell rc:  export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
esac

# 5. 旧脚本提示(改名前叫 claude-tree;不自动删,交用户决定)
if [ -e "$HOME/.local/bin/claude-tree" ]; then
  echo "⚠️  检测到旧脚本 ~/.local/bin/claude-tree(已更名为 mtmux-claude-tree),建议手动删除:"
  echo "    rm ~/.local/bin/claude-tree"
fi

echo "==> 完成。mtmux / mtmux-claude-tree 已就绪。"
