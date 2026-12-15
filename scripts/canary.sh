#!/bin/sh
# canary.sh: the monthly warrant canary for relay.termchat.app (ADR-081,
# docs/canary.md). Run once a day; it asks only while this month's canary
# is not signed yet.
#
# Needs: a `termchat daemon --allow-sign` for the canary identity in
# TERMCHAT_HOME, CANARY_TO (the operator, a verified contact of it) and
# CANARY_REPO (a clone of the repository that can push to main).
#
# The operator gets the full text in chat and answers `yes CODE` or
# `no CODE`. Yes: signed, committed, pushed; the site publishes it.
# No: nothing this month, and no more questions until the next one.
# No answer within 23 hours: asked again on the next run.
set -eu
: "${TERMCHAT_HOME:?}" "${CANARY_TO:?}" "${CANARY_REPO:?}"
export TERMCHAT_HOME

month=$(date -u +%Y-%m)
file="$CANARY_REPO/site/public/canary.txt"
declined="$TERMCHAT_HOME/canary-declined-$month"

git -C "$CANARY_REPO" pull -q --ff-only
git -C "$CANARY_REPO" fetch -q --tags
grep -q "^Date: $month-" "$file" 2>/dev/null && exit 0
[ -e "$declined" ] && exit 0

# The relay names its version in the WebSocket handshake (ADR-010).
version=$(curl -s --http1.1 --max-time 10 -o /dev/null -D - \
    -H 'Connection: Upgrade' -H 'Upgrade: websocket' \
    -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' \
    https://relay.termchat.app/ | tr -d '\r' | awk -F': ' 'tolower($1) == "x-termchat-version" { print $2 }')
[ -n "$version" ] || { echo "canary: the relay did not give its version" >&2; exit 1; }
commit=$(git -C "$CANARY_REPO" rev-parse "v$version^{commit}")

y=$(date -u +%Y)
m=$(date -u +%m)
m=${m#0}
if [ "$m" -eq 12 ]; then y=$((y + 1)); m=1; else m=$((m + 1)); fi
next=$(printf '%04d-%02d-07' "$y" "$m")

text="relay.termchat.app warrant canary

Date: $(date -u +%Y-%m-%d)
Next update: by $next

As of the date above, the operator of relay.termchat.app has not received:
1. a warrant, subpoena or court order for data of relay.termchat.app or its users;
2. a gag order or national security letter about relay.termchat.app;
3. a request or order to change the relay's code, its builds or the apps' builds;
4. a request to hand over a signing key or a server key.

The relay runs termchat.app $version, built from tag v$version.
Latest release commit: $commit

If this file is older than its \"Next update\" date, or the signature does not
verify, assume one of the above has happened."

rc=0
termchat ask "$CANARY_TO" "Time to renew the relay canary. Answer yes only if all four lines below are still true; no means it is not renewed this month.

$text" --timeout 1380m || rc=$?
case $rc in
    0) ;;
    1) : > "$declined"; exit 0 ;;
    4) exit 0 ;;
    *) exit "$rc" ;;
esac

printf '%s\n' "$text" | termchat sign > "$file.new"
termchat verify "$file.new" > /dev/null || [ $? -eq 6 ]
mv "$file.new" "$file"
git -C "$CANARY_REPO" add site/public/canary.txt
git -C "$CANARY_REPO" commit -q -m "chore(site): warrant canary $month"
git -C "$CANARY_REPO" push -q
termchat send "$CANARY_TO" "Signed and pushed. https://termchat.app/canary.txt updates in a few minutes."
