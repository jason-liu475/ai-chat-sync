#!/bin/sh
# Run on native Unix with: sh tests/unix-install.sh target/release/ai-chat-sync
set -eu
umask 077
unset CDPATH
src=${1:-target/release/ai-chat-sync}
here=$(cd -P "$(dirname "$0")/.." && pwd -P)
parent=$(cd -P "${TMPDIR:-/tmp}" && pwd -P)
tmp=$(mktemp -d "$parent/ai-chat-sync-test.XXXXXXXX")
case "$tmp" in "$parent"/ai-chat-sync-test.????????) ;; *) exit 1 ;; esac
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM
export HOME="$tmp/Café home"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share"
export CODEX_HOME="$HOME/.codex" CLAUDE_CONFIG_DIR="$HOME/.claude"
export PATH="$tmp/mocks:$PATH"
pkg="$tmp/Setup package"
mkdir -p "$HOME" "$pkg" "$tmp/mocks"
cp "$here/setup.sh" "$pkg/"
cat "$src" > "$pkg/ai-chat-sync"
bin="$HOME/.local/bin"
root="$HOME/.ai-chat-sync"
exe=$bin/ai-chat-sync
setup() { sh "$pkg/setup.sh" "$@" > "$tmp/out"; }
reject() {
    if setup "$@" 2>"$tmp/err"; then
        printf 'Expected installer to reject %s\n' "$*" >&2
        exit 1
    fi
}

# Never touch actual Git credentials or client settings.
cat > "$tmp/mocks/git" <<'GIT'
#!/bin/sh
touch "$HOME/git-called"
exit 1
GIT
cat > "$tmp/mocks/codex" <<'MCP'
#!/bin/sh
set -eu
file="$HOME/${0##*/}.args"
case "$1 $2" in
    'mcp get') test -f "$file" ;;
    'mcp add') test ! -f "$file"; printf '%s\n' "$@" > "$file" ;;
    *) exit 1 ;;
esac
MCP
cp "$tmp/mocks/codex" "$tmp/mocks/claude"
chmod 700 "$tmp/mocks"/*

setup --help --lang en
grep -Fxq 'Usage' "$tmp/out"
setup --lang=zh --help
grep -Fxq '用法' "$tmp/out"
setup --help
cp "$tmp/out" "$tmp/default-help"
setup --lang auto --help
cmp "$tmp/default-help" "$tmp/out"
if [ "$(uname -s)" = Linux ]; then
    LC_ALL='' LC_MESSAGES='' LANGUAGE='zh-Hant:en' LANG=C setup --help
    grep -Fxq '用法' "$tmp/out"
    LC_ALL=C LC_MESSAGES='' LANGUAGE=zh setup --help
    grep -Fxq 'Usage' "$tmp/out"
fi
reject --lang nope
reject --lang
reject --install-only --lang zh             # missing checksum
grep -Fq '缺少 SHA256' "$tmp/err"
reject --lang en --install-only
grep -Fq 'missing SHA256' "$tmp/err"
printf '%064d\n' 0 > "$pkg/SHA256.txt"
reject --install-only                      # wrong checksum
test ! -e "$exe"
hash_package() {
    if command -v sha256sum >/dev/null 2>&1; then
        hash=$(sha256sum < "$pkg/ai-chat-sync")
    elif command -v shasum >/dev/null 2>&1; then
        hash=$(shasum -a 256 < "$pkg/ai-chat-sync")
    else
        hash=$(sha256 -q < "$pkg/ai-chat-sync")
    fi
    hash=${hash%% *}
}
hash_package
printf '%s  ai-chat-sync\n' "$hash" > "$pkg/SHA256.txt"
reject
reject --all-projects --project denied
reject --all-projects --preview-only --client codex
reject --install-only --configure-git
reject --all-projects --preview-only --configure-git
reject --all-projects --source
setup --install-only
test -x "$exe"
test ! -e "$root"
cmp "$exe" "$pkg/ai-chat-sync"

printf '%s\r\n' "$hash" | tr 'a-f' 'A-F' > "$pkg/SHA256.txt"
setup --all-projects --source inbox --preview-only
grep -Fq "'$exe' --root '$root' ui" "$tmp/out"
grep -Fq "'$exe' --root '$root' repo show" "$tmp/out"
for dir in "$root" "$root/inbox"; do
    test "$(find "$dir" -prune -perm 0700 -print)" = "$dir"
done
for secret in "$root/config.json" "$root/vault.key"; do
    test "$(find "$secret" -perm 0600 -print)" = "$secret"
done
cp "$root/config.json" "$tmp/config.before"
cp "$root/vault.key" "$tmp/key.before"
mkdir -p "$root/inbox/manual/Photo backup"
printf '%s\n' '用户：本次归档' '助手：跨端导入成功' > "$root/inbox/manual/Photo backup/Chat history.txt"
reject --all-projects
setup --preview-only
"$exe" --root "$root" search '跨端导入' > "$tmp/hits"
if grep -q 'Photo backup' "$tmp/hits"; then exit 1; fi
printf 'old version\n' > "$exe"
setup --client both
setup --client both                       # idempotent, no duplicate client entries
cmp "$exe" "$pkg/ai-chat-sync"
cmp "$root/config.json" "$tmp/config.before"
cmp "$root/vault.key" "$tmp/key.before"
for cli in codex claude; do
    grep -Fxq "$exe" "$HOME/$cli.args"
    grep -Fxq "$root" "$HOME/$cli.args"
done
"$exe" --root "$root" search '跨端导入' > "$tmp/hits"
grep -q 'Photo backup' "$tmp/hits"

other="$tmp/Other device O'Brien"
"$exe" --root "$root" export-key "$tmp/recovery key"
setup --root "$other" --project 'First group' --bin-dir "$tmp/bin 2" --source inbox \
    --project 'Second group' --remote https://gitee.com/example/private.git --interval 42 \
    --key-file "$tmp/recovery key"
grep -q 'First group' "$other/config.json"
grep -q 'Second group' "$other/config.json"
"$tmp/bin 2/ai-chat-sync" --root "$other" export-key "$tmp/second key"
cmp "$tmp/recovery key" "$tmp/second key"
grep -Fq "'$tmp/bin 2/ai-chat-sync' --root '$tmp/Other device O'\''Brien' repo show" "$tmp/out"

# The fake binary cannot open the browser or contact the configured remote.
cat > "$pkg/ai-chat-sync" <<'MOCK'
#!/bin/sh
if [ "$1" = --version ]; then exit 0; fi
test "$1" = --root && test "$2" = "$TEST_ROOT" || exit 1
if [ "$3" = --lang ]; then printf '%s/' "$4" >> "$HOME/commands"; shift 2; fi
printf '%s\n' "$3" >> "$HOME/commands"
MOCK
hash_package
printf '%s\n' "$hash" > "$pkg/SHA256.txt"
export TEST_ROOT="$other"
setup --root "$other" --bin-dir "$tmp/bin 2"
setup --root "$other" --bin-dir "$tmp/bin 2" --configure-git
setup --root "$other" --lang en --bin-dir "$tmp/bin 2" --configure-git
printf '%s\n' mcp-config sync mcp-config sync ui en/mcp-config en/sync en/ui | cmp - "$HOME/commands"
test ! -e "$HOME/git-called"
printf '%s\n' 'Unix installation, upgrade, offline sync, search and mock MCP registration passed.'
