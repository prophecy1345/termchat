#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
out=$PWD/docs/demo
cargo build --release --locked -p termchat -p termchat-relay
export PATH="${CARGO_TARGET_DIR:-$PWD/target}/release:$PATH"

tmp=$(mktemp -d /tmp/termchat.XXXXXXXX)
export HOME="$tmp"
cd "$tmp"
unset TMUX TERMCHAT_HOME XDG_CONFIG_HOME ENV BASH_ENV NO_COLOR
export SHELL=/bin/bash PS1='$ ' LANG=en_US.UTF-8
export password='demo-only-6R8!jQ9z'
mux() { tmux -S "$HOME/socket" -f /dev/null "$@"; }
cleanup() {
    mux kill-server 2>/dev/null || :
    kill "$relay" 2>/dev/null || :
    wait "$relay" || :
    rm -rf "${tmp:?}"
}

addr=127.0.0.1:$((20000 + $$ % 30000))
termchat-relay --listen "$addr" >relay.log 2>&1 &
relay=$!
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
sleep .4
kill -0 "$relay" || { cat relay.log; exit 1; }

cli() { printf '%s\n' "$password" | TERMCHAT_HOME="$HOME/$name" termchat "$@" --password-stdin; }
for name in alice bob; do
    cli init --nickname "$name" --relay "ws://$addr"
done
name=alice
invite=$(cli invite)
name=bob
cli add "$invite"

mux new-session -d -x 114 -y 30 'TERMCHAT_HOME=$HOME/alice exec termchat'
mux set status off
mux set -as terminal-features ',*:RGB'
# Only one process can own Bob's profile. Switch to the daemon after Ctrl+Q.
cat > bob.sh <<'BOB'
export TERMCHAT_HOME="$HOME/bob"
termchat || exit 1
printf '%s\n' "$password" | termchat daemon --password-stdin >daemon.log 2>&1 &
export BASH_SILENCE_DEPRECATION_WARNING=1 PS1='$ '
exec bash --norc
BOB
mux split-window -h 'exec sh bob.sh'

wait_for() {
    for i in $(seq 1 100); do
        mux capture-pane -pt "$1" | grep -Fq "$2" && return
        sleep .1
    done
    echo "Timed out waiting for $2" >&2
    exit 1
}
for pane in 0 1; do
    wait_for "$pane" locked
    mux send-keys -t "$pane" "$password" Enter
done
wait_for 0 'Ctrl+Y'
mux send-keys -t 0 C-y
wait_for 1 'accepted your request'
for pane in 0 1; do
    mux send-keys -t "$pane" C-f
    wait_for "$pane" "Compare with"
    mux capture-pane -pt "$pane" | awk '$2 ~ /^[0-9]+$/ {print $2,$3,$4,$5}' > "number$pane"
done
test "$(wc -w <number0)" -eq 12
cmp number0 number1
for pane in 0 1; do
    mux send-keys -t "$pane" v C-p b
    wait_for "$pane" 'Save to'
    mux send-keys -t "$pane" "$tmp/$pane.bak" Tab C-g Tab Tab Tab Enter
    wait_for "$pane" 'Backup written'
    test -s "$tmp/$pane.bak"
    mux send-keys -t "$pane" Escape
done
mux select-pane -t 0
# Insert the one-time approval code shown in Alice's chat.
cat > code.sh <<'CODE'
code=$(tmux capture-pane -pt 0 | awk '/To approve, send: yes/ {print $5}')
tmux send-keys -t 0 -l "$code"
CODE
mux bind y run-shell 'sh code.sh'
vhs "$out/demo.tape"
mux capture-pane -pt 1 >result
grep -qx yes result
grep -Fq '$ termchat ask alice "deploy to prod?" && echo yes' result
test "$(wc -c <demo.gif)" -le 3000000
mv demo.gif "$out/"
