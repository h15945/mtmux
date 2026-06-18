#!/usr/bin/env bash
# 打包面向「纯使用者」的发行包(无需 Rust)。**按架构分开编译,每个架构一个 zip。**
#   ./publish.sh
# 产物(macOS):
#   dist/mtmux-<版本>-darwin-arm64.zip    (Apple Silicon)
#   dist/mtmux-<版本>-darwin-x86_64.zip   (Intel)
# 每个 zip 内含 mtmux(对应架构二进制) / mtmux-claude-tree / config.toml.example / README.md / install.sh。
# 使用者解压后 `cd` 进目录运行 `./install.sh` 即可,全程不需要 cargo/rust。
#
# 交叉编译:在任一 Mac 上都能出两份(本脚本自动 `rustup target add`)。某架构 target 装不上/编不过
# 会跳过并告警,不影响其它架构出包。
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$HERE"

OS="$(uname -s | tr '[:upper:]' '[:lower:]')"      # darwin
VERSION="$(grep -E '^version' Cargo.toml | head -1 | sed -E 's/.*"(.*)".*/\1/')"
DIST="$HERE/dist"
mkdir -p "$DIST"

# 要打的目标:「rust 三元组|架构label(用于 zip 名)」。分开编译,各出一个 zip。
TARGETS=(
  "aarch64-apple-darwin|arm64"
  "x86_64-apple-darwin|x86_64"
)

# 生成使用者侧 install.sh(纯拷贝,无 cargo)。引号包裹 heredoc → 内容原样写出,不在此处展开。
write_installer() {  # $1 = 暂存目录
  cat > "$1/install.sh" <<'INSTALLER'
#!/usr/bin/env bash
# 安装 mtmux(预编译二进制)+ mtmux-claude-tree 到 ~/.local/bin。无需 Rust。
#   ./install.sh
#   INSTALL_DIR=/usr/local/bin ./install.sh    # 自定义目录
# 依赖:python3(仅 mtmux-claude-tree 需要;读 [claude].command 需 py3.11+ 的 tomllib)。
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INSTALL_DIR="${INSTALL_DIR:-$HOME/.local/bin}"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/mtmux"

echo "==> 安装目录: $INSTALL_DIR"
mkdir -p "$INSTALL_DIR"

# 1. 二进制:拷贝 + 去掉 macOS 下载隔离属性(避免 Gatekeeper 拦截;非下载来源时无害)
install -m 0755 "$HERE/mtmux" "$INSTALL_DIR/mtmux"
xattr -d com.apple.quarantine "$INSTALL_DIR/mtmux" 2>/dev/null || true
echo "    已装 $INSTALL_DIR/mtmux"

# 2. mtmux-claude-tree 脚本
install -m 0755 "$HERE/mtmux-claude-tree" "$INSTALL_DIR/mtmux-claude-tree"
echo "    已装 $INSTALL_DIR/mtmux-claude-tree"

# 3. 配置:不存在才拷示例(绝不覆盖用户已有配置)
if [ ! -e "$CONFIG_DIR/config.toml" ]; then
  mkdir -p "$CONFIG_DIR"
  cp "$HERE/config.toml.example" "$CONFIG_DIR/config.toml"
  echo "==> 已生成默认配置 $CONFIG_DIR/config.toml"
  echo "    建议改 [claude].command 为你的实际命令,如需 1M 上下文加 --model claude-opus-4-8[1m]"
else
  echo "==> 配置已存在,未改动: $CONFIG_DIR/config.toml"
fi

# 4. 依赖与 PATH 提示
command -v python3 >/dev/null 2>&1 || echo "⚠️  未检测到 python3,mtmux-claude-tree 将无法运行"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) echo "⚠️  $INSTALL_DIR 不在 PATH,请加入 shell rc:  export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
esac

echo "==> 完成。运行 mtmux 启动;mtmux-claude-tree 看会话分支树。"
INSTALLER
  chmod +x "$1/install.sh"
}

built=0
for entry in "${TARGETS[@]}"; do
  triple="${entry%%|*}"; arch="${entry##*|}"

  echo "==> [$arch] rustup target add $triple"
  if ! rustup target add "$triple" >/dev/null 2>&1; then
    echo "   ⚠️ 无法添加 target $triple(rustup 不可用或离线?),跳过 $arch"
    continue
  fi

  echo "==> [$arch] cargo build --release --target $triple"
  if ! cargo build --release --target "$triple"; then
    echo "   ⚠️ $arch 编译失败,跳过"
    continue
  fi

  STAGE="mtmux-${VERSION}-${OS}-${arch}"
  PKG="$DIST/$STAGE"
  rm -rf "$PKG" "$DIST/$STAGE.zip"
  mkdir -p "$PKG"
  install -m 0755 "target/$triple/release/mtmux" "$PKG/mtmux"
  install -m 0755 bin/mtmux-claude-tree           "$PKG/mtmux-claude-tree"
  cp config.toml.example                          "$PKG/config.toml.example"
  [ -f README.md ] && cp README.md                "$PKG/README.md"
  write_installer "$PKG"

  ( cd "$DIST" && zip -rq "$STAGE.zip" "$STAGE" )
  rm -rf "$PKG"
  echo "==> 产物: $DIST/$STAGE.zip"
  built=$((built + 1))
done

echo "==> 完成,共出 $built 个包(dist/)。使用者:解压 → cd 进目录 → ./install.sh"
