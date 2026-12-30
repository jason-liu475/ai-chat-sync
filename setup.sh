#!/bin/sh
# User-level installation for macOS and Unix. Never evaluate user-supplied strings.
set -eu
umask 077
unset CDPATH

# Match the CLI locale fallback, including Finder launches without LANG.
locale=${LC_ALL:-${LC_MESSAGES:-${LANGUAGE:-${LANG:-}}}}
if [ "$(uname -s)" = Darwin ] && [ -x /usr/bin/defaults ]; then
    apple=$(/usr/bin/defaults read -g AppleLanguages 2>/dev/null |
        LC_ALL=C awk '{ gsub(/[()",]/," "); if (NF) { print $1; exit } }')
    [ -z "$apple" ] || locale=$apple
fi
case $locale in
    [zZ][hH]|[zZ][hH][-_.:@]*) language=zh ;;
    *) language=en ;;
esac

say() {
    if [ "$language" = zh ]; then printf '%s\n' "$1"
    else printf '%s\n' "$2"
    fi
}
die() { say "setup.sh: $1" "setup.sh: $2" >&2; exit 1; }

# Read --lang before reporting errors or printing help, even when the flag is last.
override=
select_language() {
    while [ "$#" -gt 0 ]; do
        case $1 in
            --lang)
                [ "$#" -gt 1 ] || die '--lang 缺少参数。' 'Missing value for --lang.'
                shift
                choice=$1 ;;
            --lang=*) choice=${1#--lang=} ;;
            *) shift; continue ;;
        esac
        [ -z "$override" ] || die '--lang 只能指定一次。' 'Specify --lang only once.'
        case $choice in
            zh|en) language=$choice ;;
            auto) ;;
            *) die '--lang 可选 auto、zh 或 en。' 'Use --lang auto, zh or en.' ;;
        esac
        override=$choice
        shift
    done
}
select_language "$@"
base=$(cd -P "$(dirname "$0")" && pwd -P)
desktop=yes
if [ -f "$base/CLI-ONLY.txt" ]; then desktop=no; fi

usage() {
    if [ "$language" = en ]; then
        cat <<'USAGE'
Usage
  sh ./setup.sh --install-only
  sh ./setup.sh --all-projects --client codex
  sh ./setup.sh --all-projects --configure-git
  sh ./setup.sh --project 'photo backup' --source inbox --preview-only
  sh ./setup.sh                         # Upgrade and keep existing settings

  --lang auto|zh|en   Language for this installation. Defaults to the system language
  --bin-dir DIR       Executable directory, default ~/.local/bin
  --root DIR          Archive directory, default ~/.ai-chat-sync
  --install-only      Install the CLI without initialization or scanning
  --preview-only      Generate configuration without scanning, registration or startup
  --configure-git     Open the repository wizard after installation
  --client NAME       manual (default), codex, claude or both
  --autostart         Start syncing at login on macOS or Linux with user systemd

First-time setup only
  --all-projects      Allow all authorized projects. Mutually exclusive with --project
  --project NAME      Limit access to a project. May be repeated
  --source NAME       codex, claude, cursor, gemini, opencode or inbox. May be repeated
  --remote URL        Dedicated private Git repository address without credentials
  --key-file FILE     Recovery key exported from another device
  --interval SECONDS  Sync interval, default 300 seconds

Installation scans local files only. If a repository is configured, sync, MCP or automatic startup will connect to it.
USAGE
        return
    fi
    cat <<'USAGE'
用法
  sh ./setup.sh --install-only
  sh ./setup.sh --all-projects --client codex
  sh ./setup.sh --all-projects --configure-git
  sh ./setup.sh --project 'photo backup' --source inbox --preview-only
  sh ./setup.sh                         # 保留现有配置升级

  --lang auto|zh|en   本次安装使用的语言，默认跟随系统
  --bin-dir DIR       程序目录，默认 ~/.local/bin
  --root DIR          本机资料库，默认 ~/.ai-chat-sync
  --install-only      只安装命令行，不初始化或扫描
  --preview-only      生成配置后退出，不扫描、不注册、不设自启
  --configure-git     安装或升级后打开桌面客户端，新建或连接私有仓库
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
need() { command -v "$1" >/dev/null 2>&1 || die "请先安装 $1" "Install $1 first."; }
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
        die '需要 sha256sum、shasum 或 sha256。' 'Install sha256sum, shasum or sha256.'
    fi
    printf '%s\n' "${line%% *}" | tr 'A-F' 'a-f'
}

[ -n "${HOME:-}" ] || die '请设置 HOME。' 'Set HOME first.'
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
        --help|-h)
            if [ "$desktop" = yes ]; then
                usage
            else
                usage | sed '/--configure-git/d'
                say '命令行版请运行 ai-chat-sync repo --help 查看仓库操作。' 'CLI package. Run ai-chat-sync repo --help for repository commands.'
            fi
            exit 0 ;;
        --lang) shift; left=$((left - 1)) ;;
        --lang=*) ;;
        --preview-only) preview=yes ;;
        --install-only) install_only=yes ;;
        --configure-git)
            [ "$desktop" = yes ] || die '此命令行包不支持 --configure-git。请省略该选项，安装后运行 ai-chat-sync repo --help。' 'This CLI package does not support --configure-git. Omit it, then run ai-chat-sync repo --help after installation.'
            configure_git=yes ;;
        --autostart|--auto-start) autostart=yes ;;
        --all-projects)
            [ -z "$scope" ] || die '项目范围重复或冲突。' 'Duplicate or conflicting project options.'
            scope=all
            set -- "$@" "$opt" ;;
        --bin-dir|--root|--client|--project|--source|--remote|--key-file|--interval)
            [ "$left" -gt 0 ] && [ -n "$1" ] || die "$opt 缺少参数。" "Missing value for $opt."
            value=$1
            shift
            left=$((left - 1))
            case $value in --*) die "$opt 缺少参数。" "Missing value for $opt." ;; esac
            case $opt in
                --bin-dir) bin=$value; continue ;;
                --root) root=$value; continue ;;
                --client) client=$value; continue ;;
                --project)
                    [ "$scope" != all ] || die '项目范围冲突。' 'Conflicting project options.'
                    [ "$value" != '*' ] || die '允许全部项目请显式使用 --all-projects。' 'Use --all-projects to allow all projects.'
                    scope=list ;;
                --key-file) [ -f "$value" ] && [ -r "$value" ] || die '无法读取恢复密钥。' 'Cannot read the recovery key.' ;;
                --remote) need git ;;
            esac
            set -- "$@" "$opt=$value" ;;
        *) die '不支持该选项。用 --help 查看用法。' 'Unsupported option. Run --help for usage.' ;;
    esac
done

if [ "$install_only" = yes ]; then
    [ "$#" -eq 0 ] && [ "$preview" = no ] || die '只安装命令行时不能初始化或预览。' '--install-only cannot be combined with initialization or preview options.'
fi
if [ "$install_only" = yes ] || [ "$preview" = yes ]; then
    [ "$configure_git" = no ] || die '仅安装或预览模式不能打开会话仓库向导。' '--install-only and --preview-only cannot open the repository wizard.'
    [ "$autostart" = no ] && [ "$client" = manual ] || die '该模式不能注册客户端或登录自启。' 'This mode cannot register clients or enable automatic startup.'
fi
case $client in
    manual) ;;
    codex) need codex ;;
    claude) need claude ;;
    both) need codex; need claude ;;
    *) die '客户端可选 manual、codex、claude 或 both。' 'Choose manual, codex, claude or both for --client.' ;;
esac
case $bin in /*) ;; *) bin=$PWD/$bin ;; esac
case $root in /*) ;; *) root=$PWD/$root ;; esac
exe=$bin/ai-chat-sync
config=$root/config.json
[ ! -L "$bin" ] && [ ! -L "$exe" ] || die '安装目录和程序不能是符号链接。' 'The installation directory and executable cannot be symbolic links.'
[ ! -e "$exe" ] || [ -f "$exe" ] || die '目标程序路径已被占用。' 'The destination executable path is already in use.'
existing=no
if [ "$install_only" = no ]; then
    [ ! -L "$root" ] && [ ! -L "$config" ] || die '资料库及配置不能是符号链接。' 'The archive directory and config.json cannot be symbolic links.'
    if [ -f "$config" ]; then
        existing=yes
        [ "$#" -eq 0 ] || die '保留已有资料库。升级请省略初始化参数。' 'Existing archive preserved. Omit initialization options when upgrading.'
    else
        [ -n "$scope" ] || die '首次使用请选择 --all-projects、--project 或 --install-only。' 'On first use choose --all-projects, --project or --install-only.'
    fi
fi

src=$base/ai-chat-sync
if [ -f "$src" ]; then
    manifest=$base/SHA256.txt
    [ -f "$manifest" ] || die '安装包缺少 SHA256.txt。' 'The installation package is missing SHA256.txt.'
    expected=$(awk '
        { sub(/\r$/, "") }
        NR == 1 && (NF == 1 || (NF == 2 && $2 ~ /^\*?ai-chat-sync$/)) { hash = $1 }
        END { if (NR == 1) print tolower(hash) }
    ' "$manifest")
elif [ -f "$base/Cargo.toml" ] && [ -f "$base/target/release/ai-chat-sync" ]; then
    src=$base/target/release/ai-chat-sync
    expected=$(digest "$src")
else
    die '未找到程序，请解压完整安装包或先运行 cargo build --locked --release。' 'Executable not found. Extract the entire package or run cargo build --locked --release first.'
fi
[ "${#expected}" -eq 64 ] && [ "$(digest "$src")" = "$expected" ] || die '程序 SHA-256 校验失败。' 'SHA-256 verification failed for the executable.'
mkdir -p "$bin"

# Replace atomically on the same filesystem. Reject a foreign executable on first install.
if [ ! -f "$exe" ] || [ "$(digest "$exe")" != "$expected" ]; then
    [ ! -e "$exe" ] || [ "$existing" = yes ] || die '发现同名程序，请先核对或指定其他 --bin-dir。' 'An executable with the same name already exists. Check it or choose a different --bin-dir.'
    stage=$(mktemp "$bin/.ai-chat-sync.XXXXXXXX")
    trap 'if [ -n "$stage" ]; then rm -f "$stage"; fi' EXIT
    trap 'exit 1' HUP INT TERM
    cat "$src" > "$stage"
    chmod 700 "$stage"
    [ "$(digest "$stage")" = "$expected" ] || die '复制后 SHA-256 校验失败。' 'SHA-256 verification failed after copying.'
    "$stage" --version >/dev/null || die '程序无法运行，请检查系统、架构及执行权限。' 'Cannot start the packaged executable. Check your OS, CPU architecture and execute permissions.'
    mv -f "$stage" "$exe"
    stage=
fi
[ -x "$exe" ] || die '程序缺少执行权限。' 'The executable is missing execute permission.'
say "程序位置 $exe" "Installed $exe"
cli="$(quote_path "$exe") --root $(quote_path "$root")"
if [ -n "$override" ]; then cli="$cli --lang $override"; fi
if [ "$desktop" = yes ]; then
    say '打开桌面客户端，新建或连接私有仓库' 'Open the desktop client to create or connect a private repository'
    printf '  %s ui\n' "$cli"
else
    say '查看创建和连接私有仓库的命令' 'Show commands to create or connect a private repository'
    printf '  %s repo --help\n' "$cli"
fi
say '查看会话仓库地址' 'Show the repository address'
printf '  %s repo show\n' "$cli"
case :$PATH: in
    *:"$bin":*) ;;
    *) say "若要直接输入 ai-chat-sync，请将 $bin 加入 PATH。" "Add $bin to PATH to run ai-chat-sync by name." ;;
esac
[ "$install_only" = no ] || exit 0

run_cli() {
    if [ -n "$override" ]; then
        "$exe" --root "$root" --lang "$override" "$@"
    else
        "$exe" --root "$root" "$@"
    fi
}
if [ "$existing" = no ]; then
    run_cli init "$@"
fi
run_cli mcp-config
if [ "$preview" = yes ]; then
    say '预览完成，未执行扫描或上传。' 'Preview complete. No chats were scanned or uploaded.'
    exit 0
fi
run_cli sync --local-only
if [ "$autostart" = yes ]; then
    run_cli startup enable
fi
if [ "$client" = codex ] || [ "$client" = both ]; then
    if codex mcp get ai-chat-sync --json >/dev/null 2>&1; then
        say '已保留 Codex 的同名配置，请与上方命令及路径核对。' 'Kept the existing Codex configuration. Check the command and paths above.'
    else
        codex mcp add ai-chat-sync -- "$exe" --root "$root" mcp
    fi
fi
if [ "$client" = claude ] || [ "$client" = both ]; then
    if claude mcp get ai-chat-sync >/dev/null 2>&1; then
        say '已保留 Claude Code 的同名配置，请与上方命令及路径核对。' 'Kept the existing Claude Code configuration. Check the command and paths above.'
    else
        claude mcp add --scope user --transport stdio ai-chat-sync -- "$exe" --root "$root" mcp
    fi
fi
say '本机安装完成。已注册的客户端重启后生效。' 'Installation complete. Restart any registered clients to use the new configuration.'
if [ "$configure_git" = yes ]; then
    run_cli ui || die '安装已完成，未能打开会话仓库向导。可用上方命令重试。' 'Installed, but the repository wizard could not open. Retry with the ui command above.'
fi
