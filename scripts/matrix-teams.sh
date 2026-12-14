#!/usr/bin/env bash
# A team's polls, end to end: two Flowsta Vault test instances, each with its
# own throwaway staging identity (the Vault repo beside this one, its test
# binary built), and two ProofPoll test instances, each talking to one of
# them. One person starts a team with the other and adds this app to it; the
# run then creates a poll, votes, writes what the team's agreement does not
# allow, and removes a member.
#
# ProofPoll must be built as a registered staging app that says what it lets
# people do in a team:
#   PROOFPOLL_TEST_CLIENT_ID=<its client id> scripts/build-test-binary.sh
# Such an app is registered once with `SETUP=1 scripts/matrix-teams.sh`,
# which prints its client id and stops. The run reads the id from
# PROOFPOLL_TEST_CLIENT_ID; the default below is the one registered for this
# repo's own runs, so build with the same:
#   PROOFPOLL_TEST_CLIENT_ID=flowsta_app_bc1f862b92899fff0e38bf1970568063e796b9cebcb4d124a9468960b7998d9c scripts/build-test-binary.sh
# Usage: scripts/matrix-teams.sh [log dir]
set -u
cd "$(dirname "$0")/.."
PP="$PWD"
VAULT_REPO="${VAULT_REPO:-$PP/../flowsta-vault}"
LOGS="${1:-$HOME/.cache/proofpoll-matrix/teams-$(date -u +%m%d-%H%M)}"; mkdir -p "$LOGS"
ORIGIN=https://ourtest.flowsta.com
# The staging test app the team run is built as (a test value, never production's).
CLIENT_ID="${PROOFPOLL_TEST_CLIENT_ID:-flowsta_app_bc1f862b92899fff0e38bf1970568063e796b9cebcb4d124a9468960b7998d9c}"
SETUP="${SETUP:-}"
[ -n "$CLIENT_ID" ] || [ -n "$SETUP" ] || { echo "set PROOFPOLL_TEST_CLIENT_ID (the app this build was made as), or SETUP=1 to register one"; exit 1; }

stop_all() {
  for pid in $(pgrep -x proofpoll); do case "$(readlink /proc/$pid/exe 2>/dev/null)" in "$PP"/src-tauri/target/debug/proofpoll) kill -TERM $pid;; esac; done
  for pid in $(pgrep -x flowsta-vault); do case "$(readlink /proc/$pid/exe 2>/dev/null)" in */flowsta-vault/src-tauri/target/debug/flowsta-vault) kill -TERM $pid;; esac; done
  sleep 8
  for d in pp-ta pp-tb; do for pid in $(pgrep -f "proofpoll-test-$d/"); do [ "$pid" != "$$" ] && kill -9 $pid 2>/dev/null; done; done
  for d in pp-tva pp-tvb; do for pid in $(pgrep -f "flowsta-vault-$d/"); do [ "$pid" != "$$" ] && kill -9 $pid 2>/dev/null; done; done
}
trap stop_all EXIT
answering() { for p in 27777 27778 27779; do curl -s -m 2 "http://127.0.0.1:$p/dev/status" | grep -q '"harness":true' && echo $p; done; }
wait_harness() { for i in $(seq 1 "${2:-60}"); do curl -s -m 2 "http://127.0.0.1:$1/dev/status" | grep -q '"harness":true' && return 0; sleep 2; done; echo "  (the harness on $1 never answered)"; return 1; }

stop_all
for d in pp-tva pp-tvb; do
  rm -rf "$HOME/.local/share/flowsta-vault-$d"; mkdir -p "$HOME/.local/share/flowsta-vault-$d"
  # The test Vaults never lock themselves: their windows get no mouse or keys here.
  printf '{"auto_lock_minutes":0}\n' > "$HOME/.local/share/flowsta-vault-$d/settings.json"
done
rm -rf "$HOME/.local/share/proofpoll-test-pp-ta" "$HOME/.local/share/proofpoll-test-pp-tb"

# 1. Two Vault test instances, one after the other so each port is known.
BEFORE="$(answering)"
(cd "$VAULT_REPO" && NO_AT_BRIDGE=1 dbus-run-session -- scripts/run-test-instance.sh pp-tva; echo "== this Vault ended with status $? at $(date -u +%H:%M:%S)") > "$LOGS/vault-a.log" 2>&1 &
VA=""; for i in $(seq 1 40); do for p in $(answering); do case " $BEFORE " in *" $p "*) ;; *) VA=$p;; esac; done; [ -n "$VA" ] && break; sleep 3; done
[ -n "$VA" ] || { echo "the first Vault test instance never answered"; exit 1; }
(cd "$VAULT_REPO" && NO_AT_BRIDGE=1 dbus-run-session -- scripts/run-test-instance.sh pp-tvb; echo "== this Vault ended with status $? at $(date -u +%H:%M:%S)") > "$LOGS/vault-b.log" 2>&1 &
VB=""; for i in $(seq 1 40); do for p in $(answering); do case " $BEFORE $VA " in *" $p "*) ;; *) VB=$p;; esac; done; [ -n "$VB" ] && break; sleep 3; done
[ -n "$VB" ] || { echo "the second Vault test instance never answered"; exit 1; }
echo "== Vault test instances on $VA and $VB"

if [ -n "$SETUP" ]; then
  VAULT_A="http://127.0.0.1:$VA" VAULT_B="http://127.0.0.1:$VB" ORIGIN="$ORIGIN" node scripts/matrix-teams.mjs --setup 2>&1 | tee "$LOGS/setup.log"
  exit 0
fi

# 2. Two ProofPoll test instances, each with its own Vault. Never two in the
# same second: they race for the accessibility bus.
dbus-run-session -- scripts/run-test-instance.sh pp-ta 140 28811 "$VA" > "$LOGS/pp-ta.log" 2>&1 &
wait_harness 28811 90 || exit 1
sleep 5
dbus-run-session -- scripts/run-test-instance.sh pp-tb 150 28812 "$VB" > "$LOGS/pp-tb.log" 2>&1 &
wait_harness 28812 90 || exit 1

rc=0
VAULT_A="http://127.0.0.1:$VA" VAULT_B="http://127.0.0.1:$VB" PP_A=http://127.0.0.1:28811 PP_B=http://127.0.0.1:28812 ORIGIN="$ORIGIN" CLIENT_ID="$CLIENT_ID" \
  node scripts/matrix-teams.mjs > "$LOGS/leg-teams.log" 2>&1 || rc=1
grep -E "✓|✗|RESULT" "$LOGS/leg-teams.log" | sed 's/^/  /'

stop_all; trap - EXIT
for d in pp-ta pp-tb; do
  f="$HOME/.local/share/proofpoll-test-$d/xdg/com.proofpoll.app/logs/proofpoll.log"; [ -f "$f" ] && cp "$f" "$LOGS/$d-app.log"
done
echo "== logs in $LOGS"
exit $rc
