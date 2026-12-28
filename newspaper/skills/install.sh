#!/bin/sh
# Link the newspaper-profile skill into a coding tool, so it can be called from anywhere.
# usage: install.sh [claude|codex|all] [--project DIR]
#   Without --project the skill is installed for your user; with it, for that project only.
#   The skill is linked, not copied: it finds the parser next to itself and follows updates of this repository.
set -eu
src=$(cd "$(dirname "$0")/newspaper-profile" && pwd -P)
tool=${1:-all}
base=$HOME
if [ "${2:-}" = --project ]; then base=${3:?--project needs a folder}; fi

link() {
    mkdir -p "$1"
    if [ -e "$1/newspaper-profile" ] && [ ! -L "$1/newspaper-profile" ]; then
        echo "$1/newspaper-profile exists and is not a link: left alone" >&2
        return 1
    fi
    ln -sfn "$src" "$1/newspaper-profile"
    echo "linked $1/newspaper-profile -> $src"
}

case $tool in
    claude) link "$base/.claude/skills" ;;
    codex) link "$base/.agents/skills" ;;
    all) link "$base/.claude/skills"; link "$base/.agents/skills" ;;
    *) echo "usage: install.sh [claude|codex|all] [--project DIR]" >&2; exit 2 ;;
esac
