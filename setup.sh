#!/bin/sh
# User-level installation for macOS and Unix. Never evaluate user-supplied strings.
set -eu
umask 077
unset CDPATH

usage() {
    cat <<'USAGE'
用法
  sh ./setup.sh --install-only
  sh ./setup.sh --all-projects --client codex
  sh ./setup.sh --all-projects --configure-git
  sh ./setup.sh --project '照片 备份' --source inbox --preview-only
  sh ./setup.sh                         # 保留现有配置升级

  --bin-dir DIR       程序目录，默认 ~/.local/bin
  --root DIR          本机资料库，默认 ~/.ai-chat-sync
  --install-only      只安装命令行，不初始化或扫描
  --preview-only      生成配置后退出，不扫描、不注册、不设自启
  --configure-git     安装或升级后打开会话仓库页面，新建或连接私有仓库
  --client NAME       manual（默认）、codex、claude、both
  --autostart         注册用户登录自启，需 macOS 或 Linux 用户级 systemd

以下选项仅用于首次初始化
  --all-projects      允许所有已授权项目，与 --project 二选一
  --project NAME      限定项目，可重复
  --source NAME       codex、claude、cursor、gemini、opencode 或 inbox，可重复
  --remote URL        专用私有 Git 仓库，地址中不要包含令牌
  --key-file FILE     其他设备导出的恢复密钥
  --interval SECONDS  自动同步间隔，默认 300 秒

安装过程只执行本机扫描。配置仓库后，运行 sync、启动 MCP 或登录自启会开启远端同步。
USAGE
}
die() { printf '%s\n' "setup.sh: $*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "请先安装 $1"; }
quote_path() {
    printf "'%s'" "$(printf '%s\n' "$1" | sed "s/'/'\\\\''/g")"
}
digest() {
    if command -v sha256sum >/dev/null 2>&1; then
        line=$(sha256sum < "$1") || return 1
    elif command -v shasum >/dev/null 2>&1; then
        line=$(shasum -a 256 < "$1") || return 1
    elif command -v sha256 >/dev/null 2>&1; then
        line=$(sha256 -q < "$1") || return 1
    else
        die '需要 sha256sum、shasum 或 sha256。'
    fi
    printf '%s\n' "${line%% *}" | tr 'A-F' 'a-f'
}

: "${HOME:?请设置 HOME}"
bin=$HOME/.local/bin
root=$HOME/.ai-chat-sync
client=manual
preview=no
install_only=no
autostart=no
configure_git=no
scope=

# Keep only init flags at the tail of "$@", preserving repeated options and spaces.
left=$#
while [ "$left" -gt 0 ]; do
    opt=$1
    shift
    left=$((left - 1))
    case $opt in
        --help|-h) usage; exit 0 ;;
        --preview-only) preview=yes ;;
        --install-only) install_only=yes ;;
        --configure-git) configure_git=yes ;;
        --autostart|--auto-start) autostart=yes ;;
        --all-projects)
            [ -z "$scope" ] || die '项目范围重复或冲突。'
            scope=all
            set -- "$@" "$opt" ;;
        --bin-dir|--root|--client|--project|--source|--remote|--key-file|--interval)
            [ "$left" -gt 0 ] && [ -n "$1" ] || die "$opt 缺少参数。"
            value=$1
            shift
            left=$((left - 1))
            case $value in --*) die "$opt 缺少参数。" ;; esac
            case $opt in
                --bin-dir) bin=$value; continue ;;
                --root) root=$value; continue ;;
                --client) client=$value; continue ;;
                --project)
                    [ "$scope" != all ] || die '项目范围冲突。'
                    [ "$value" != '*' ] || die '允许全部项目请显式使用 --all-projects。'
                    scope=list ;;
                --key-file) [ -f "$value" ] && [ -r "$value" ] || die '无法读取恢复密钥。' ;;
                --remote) need git ;;
            esac
            set -- "$@" "$opt=$value" ;;
        *) die '不支持该选项。用 --help 查看用法。' ;;
    esac
done

if [ "$install_only" = yes ]; then
    [ "$#" -eq 0 ] && [ "$preview" = no ] || die '只安装命令行时不能初始化或预览。'
fi
if [ "$install_only" = yes ] || [ "$preview" = yes ]; then
    [ "$configure_git" = no ] || die '仅安装或预览模式不能打开会话仓库向导。'
    [ "$autostart" = no ] && [ "$client" = manual ] || die '该模式不能注册客户端或登录自启。'
fi
case $client in
    manual) ;;
    codex) need codex ;;
    claude) need claude ;;
    both) need codex; need claude ;;
    *) die '客户端可选 manual、codex、claude 或 both。' ;;
esac
case $bin in /*) ;; *) bin=$PWD/$bin ;; esac
case $root in /*) ;; *) root=$PWD/$root ;; esac
exe=$bin/ai-chat-sync
config=$root/config.json
[ ! -L "$bin" ] && [ ! -L "$exe" ] || die '安装目录和程序不能是符号链接。'
[ ! -e "$exe" ] || [ -f "$exe" ] || die '目标程序路径已被占用。'
existing=no
if [ "$install_only" = no ]; then
    [ ! -L "$root" ] && [ ! -L "$config" ] || die '资料库及配置不能是符号链接。'
    if [ -f "$config" ]; then
        existing=yes
        [ "$#" -eq 0 ] || die '保留已有资料库。升级请省略初始化参数。'
    else
        [ -n "$scope" ] || die '首次使用请选择 --all-projects、--project 或 --install-only。'
    fi
fi

base=$(cd -P "$(dirname "$0")" && pwd -P)
src=$base/ai-chat-sync
if [ -f "$src" ]; then
    manifest=$base/SHA256.txt
    [ -f "$manifest" ] || die '安装包缺少 SHA256.txt。'
    expected=$(awk '
        { sub(/\r$/, "") }
        NR == 1 && (NF == 1 || (NF == 2 && $2 ~ /^\*?ai-chat-sync$/)) { hash = $1 }
        END { if (NR == 1) print tolower(hash) }
    ' "$manifest")
elif [ -f "$base/Cargo.toml" ] && [ -f "$base/target/release/ai-chat-sync" ]; then
    src=$base/target/release/ai-chat-sync
    expected=$(digest "$src")
else
    die '未找到程序，请解压完整安装包或先运行 cargo build --locked --release。'
fi
[ "${#expected}" -eq 64 ] && [ "$(digest "$src")" = "$expected" ] || die '程序 SHA-256 校验失败。'
mkdir -p "$bin"

# Replace atomically on the same filesystem. Reject a foreign executable on first install.
if [ ! -f "$exe" ] || [ "$(digest "$exe")" != "$expected" ]; then
    [ ! -e "$exe" ] || [ "$existing" = yes ] || die '发现同名程序，请先核对或指定其他 --bin-dir。'
    stage=$(mktemp "$bin/.ai-chat-sync.XXXXXXXX")
    trap 'if [ -n "$stage" ]; then rm -f "$stage"; fi' EXIT
    trap 'exit 1' HUP INT TERM
    cat "$src" > "$stage"
    chmod 700 "$stage"
    [ "$(digest "$stage")" = "$expected" ] || die '复制后 SHA-256 校验失败。'
    "$stage" --version >/dev/null || die '程序无法运行，请检查系统、架构及执行权限。'
    mv -f "$stage" "$exe"
    stage=
fi
[ -x "$exe" ] || die '程序缺少执行权限。'
printf '程序位置 %s\n' "$exe"
cli="$(quote_path "$exe") --root $(quote_path "$root")"
printf '打开会话仓库页面，新建或连接私有仓库\n  %s ui\n查看会话仓库地址\n  %s repo show\n' "$cli" "$cli"
case :$PATH: in *:"$bin":*) ;; *) printf '若要直接输入 ai-chat-sync，请将 %s 加入 PATH。\n' "$bin" ;; esac
[ "$install_only" = no ] || exit 0

if [ "$existing" = no ]; then
    "$exe" --root "$root" init "$@"
fi
"$exe" --root "$root" mcp-config
[ "$preview" = no ] || exit 0
"$exe" --root "$root" sync --local-only
if [ "$autostart" = yes ]; then
    "$exe" --root "$root" startup enable
fi
if [ "$client" = codex ] || [ "$client" = both ]; then
    if codex mcp get ai-chat-sync --json >/dev/null 2>&1; then
        printf '%s\n' '已保留 Codex 的同名配置，请与上方命令及路径核对。'
    else
        codex mcp add ai-chat-sync -- "$exe" --root "$root" mcp
    fi
fi
if [ "$client" = claude ] || [ "$client" = both ]; then
    if claude mcp get ai-chat-sync >/dev/null 2>&1; then
        printf '%s\n' '已保留 Claude Code 的同名配置，请与上方命令及路径核对。'
    else
        claude mcp add --scope user --transport stdio ai-chat-sync -- "$exe" --root "$root" mcp
    fi
fi
printf '%s\n' '本机安装完成。已注册的客户端重启后生效。'
if [ "$configure_git" = yes ]; then
    "$exe" --root "$root" ui || die '安装已完成，未能打开会话仓库向导。可用上方命令重试。'
fi
