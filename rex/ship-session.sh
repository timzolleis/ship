#!/bin/sh
# The first terminal of a new workspace's rex session (ship.lua's ship_new):
# make and provision the worktree where you can watch it, open the dev and
# shell windows beside this one, then become the agent.
#   ship-session.sh new <project> <branch> <agent command...>
# A failed `ship create` leaves a shell here: fix the cause and run the same
# command again — it resumes.
set -u
[ "$1" = new ] || { echo "usage: ship-session.sh new <project> <branch> <agent...>" >&2; exit 2; }
project=$2 branch=$3
shift 3
# A full path: the login shell's PATH can find an older ship first.
ship=${SHIP_BIN:-$HOME/.local/bin/ship}

if ! "$ship" create "$project" "$branch" --no-editor; then
	echo "  Fix it, then run: ship create $project $branch"
	exec "${SHELL:-/bin/sh}" -l
fi

path=$("$ship" ls "$project" --json --no-pr |
	jq -r --arg b "$branch" 'first(.[] | select(.branch == $b) | .path) // empty')
if [ -z "$path" ]; then
	echo "  ship create finished but ship ls has no $project/$branch"
	exec "${SHELL:-/bin/sh}" -l
fi

cd "$path" || exit 1
rex window new dev --cwd "$path" --focus=false --keep-open -- "$ship" up >/dev/null
rex window new shell --cwd "$path" --focus=false >/dev/null
exec "$@"
