#!/bin/sh
# Smoke-test a native Linux CLI package without reading the user's archive.
set -eu
test "$#" -eq 1
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export HOME="$work/home"
mkdir "$HOME" "$work/pkg"
tar -xzf "$1" -C "$work/pkg"
cd "$work/pkg"
test -s LICENSE
test -s THIRD-PARTY-NOTICES.txt
test -f CLI-ONLY.txt
test ! -e ai-chat-sync-ui.sh
test -x ai-chat-sync
for lang in en zh; do
    sh ./setup.sh --lang "$lang" --help > "$work/help"
    grep -Fq 'repo --help' "$work/help"
    if grep -Fq -- '--configure-git' "$work/help"; then exit 1; fi
    if sh ./setup.sh --lang "$lang" --all-projects --configure-git > "$work/out" 2>&1; then
        exit 1
    fi
    grep -Fq 'repo --help' "$work/out"
    test ! -e "$HOME/.local"
    test ! -e "$HOME/.ai-chat-sync"
done
sh ./setup.sh --install-only > "$work/out"
grep -Fq 'repo --help' "$work/out"
if grep -q ' ui$' "$work/out"; then exit 1; fi
"$HOME/.local/bin/ai-chat-sync" repo --help > /dev/null
echo 'Headless package, bilingual installer and repo commands passed.'
