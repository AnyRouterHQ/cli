#!/usr/bin/env bash
# tx.sh <run-dir> <cmd> [args]: drive anyr in its own tmux server (socket verify-<run id>).
#   start [anyr args…]   launch anyr in a 110x34 pane with the run's env
#   keys <tmux keys…>    send keys (Enter, Escape, l, m, q, C-c …)
#   wait <text> [secs]   block until the screen contains text (default 15 s)
#   shot <name>          save the screen to <run>/evidence/<name>.txt and print it
#   alive                exit 0 while the anyr pane is still running
#   stop                 kill only this run's tmux server
set -uo pipefail
run="${1:?run dir}"; cmd="${2:?cmd}"; shift 2
. "$run/env.sh"
sock="verify-$(basename "$run")"; T="tmux -L $sock"
case "$cmd" in
  start) $T new-session -d -s v -x 110 -y 34 -e "PATH=$PATH" -e "HOME=$HOME" -e "ANYROUTER_HOME=$ANYROUTER_HOME" -e TERM=xterm-256color -e NO_COLOR=1 -e ANYR_NO_UPDATE=1 -e ANYR_NO_CATALOG=1 -e ANYR_TELEMETRY=0 -e DO_NOT_TRACK=1 "$ANYR_BIN $*; echo EXIT=\$? > $run/evidence/exit-code.txt; sleep 30" ;;
  keys) $T send-keys -t v "$@" ;;
  wait) want="$1"; n=$(( ${2:-15} * 4 ))
        for _ in $(seq "$n"); do $T capture-pane -p -t v 2>/dev/null | grep -qF -- "$want" && exit 0; sleep 0.25; done
        echo "wait: '$want' never appeared; last screen:" >&2; $T capture-pane -p -t v >&2; exit 1 ;;
  shot) $T capture-pane -p -t v | tee "$run/evidence/$1.txt" ;;
  alive) $T list-panes -t v -F '#{pane_dead}' 2>/dev/null | grep -q 0 ;;
  stop) $T kill-server 2>/dev/null; true ;;
  *) echo "unknown cmd $cmd" >&2; exit 2 ;;
esac
