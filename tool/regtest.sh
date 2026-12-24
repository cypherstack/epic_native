#!/usr/bin/env bash
# Runs packages/epic_native/test/regtest_test.dart against a private EPIC
# chain: the epic node in usernet mode with its test miner, and an
# epic-wallet command line wallet that owns the mined coins and runs a
# foreign API listener. The wallet is built from the revision
# rust/Cargo.toml pins and the node from the revision rust/Cargo.lock holds
# for the node crates, each with the Rust version its own repository names.
#
#   tool/regtest.sh [epic repository] [epic-wallet repository]
#
# Each argument is a URL or a local clone to fetch the pinned revision from.
# Without arguments they come from github.com/EpicCash/epic and
# github.com/cypherstack/epic-wallet. Everything lives under
# $EPIC_REGTEST_DIR (default: a temp dir) and the processes are stopped at
# exit. A directory that is used again keeps its builds and its chain. The
# node and the wallet run with HOME inside that directory, so ~/.epic is not
# touched. Needs cargo with rustup, cmake, clang, git, python3, curl and a
# Dart SDK on PATH, and the ports 23413 to 23415 on 127.0.0.1.
#
# With EPIC_LEGACY_LIB set to flutter_libepiccash's native library for this
# host, test/legacy_interop_test.dart also pays between this package and
# that library. With EPIC_LEGACY_FIXTURE_OUT set as well,
# tool/legacy_fixture.dart then writes the wallet with history of
# test/fixtures to that directory.
# To replace the stand-in with a separate local Epicbox server, set
# EPIC_REGTEST_EPICBOX_PORT to its listening port. Use a private relay
# with federation disabled and the address 127.0.0.1 on that port, no TLS.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd -P)
crate=$root/packages/epic_native/rust
work=${EPIC_REGTEST_DIR:-$(mktemp -d)}
export GIT_SSH_COMMAND=/bin/false
mkdir -p "$work/home" "$work/node" "$work/miner" "$work/src"

wallet_rev=$(grep -o 'cypherstack/epic-wallet", rev = "[0-9a-f]\{40\}"' "$crate/Cargo.toml" \
  | head -n 1 | grep -o '[0-9a-f]\{40\}')
node_rev=$(grep -o 'EpicCash/epic.git?branch=master#[0-9a-f]\{40\}' "$crate/Cargo.lock" \
  | head -n 1 | grep -o '[0-9a-f]\{40\}$')
# Checks revision $2 of $1 out under $work/src from $3.
fetch() {
  local dir=$work/src/$1
  [ -d "$dir/.git" ] || git init -q "$dir"
  git -C "$dir" cat-file -e "$2^{commit}" 2>/dev/null || git -C "$dir" fetch -q "$3" "$2"
  git -C "$dir" checkout -q --detach "$2"
}
fetch epic "$node_rev" "${1:-https://github.com/EpicCash/epic}"
fetch epic-wallet "$wallet_rev" "${2:-https://github.com/cypherstack/epic-wallet}"
# The node's test miner solves Cuckatoo only, and no setting of this
# revision has a private chain ask for that alone: only_randomx is the one
# policy the configuration can choose, so here it asks for Cuckatoo.
policy=$work/src/epic/core/src/core/block/feijoada.rs
sed -i '/pub fn only_randomx() -> Self {/,/^\t}/ {
  s/insert(PoWType::RandomX, 100)/insert(PoWType::RandomX, 0)/
  s/insert(PoWType::Cuckatoo, 0)/insert(PoWType::Cuckatoo, 100)/
}' "$policy"
sed -n '/pub fn only_randomx() -> Self {/,/^\t}/p' "$policy" | grep -q 'insert(PoWType::Cuckatoo, 100)'

echo "== building epic (node) $node_rev and epic-wallet (cli) $wallet_rev"
(cd "$work/src/epic" && cargo build -q --release --locked --bin epic --target-dir "$work/target-node" 2>"$work/build-node.log")
(cd "$work/src/epic-wallet" && cargo build -q --release --locked --bin epic-wallet --target-dir "$work/target-wallet" 2>"$work/build-wallet.log")
node=$work/target-node/release/epic
cli=$work/target-wallet/release/epic-wallet

# exec inside the subshells, so these pids are the binaries themselves.
pids=()
cleanup() { for p in "${pids[@]:-}"; do kill "$p" 2>/dev/null || true; done; }
trap cleanup EXIT

tip() {
  curl -s -m 5 -X POST http://127.0.0.1:23413/v2/foreign -H 'content-type: application/json' \
    -d '{"jsonrpc":"2.0","method":"get_tip","id":1,"params":[]}' \
    | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["result"]["Ok"]["height"])' 2>/dev/null || echo none
}

echo "== usernet node with the test miner (foreign API on 127.0.0.1:23413)"
if [ ! -f "$work/node/epic-server.toml" ]; then
  (cd "$work/node" && HOME="$work/home" "$node" --usernet server config >/dev/null)
  # A node without peers counts as synced only when it wants none, and the
  # command line wallet's listener answers the miner only for a synced node.
  sed -i.bak \
    -e "s|^db_root = .*|db_root = \"$work/node/chain_data\"|" \
    -e "s|^foundation_path = .*|foundation_path = \"$work/src/epic/debian/foundation_floonet.json\"|" \
    -e 's|^skip_sync_wait = false|skip_sync_wait = true|' \
    -e 's|^run_tui = true|run_tui = false|' \
    -e 's|^only_randomx = false|only_randomx = true|' \
    -e 's|^run_test_miner = false|run_test_miner = true|' \
    -e 's|^#test_miner_wallet_url = .*|test_miner_wallet_url = "http://127.0.0.1:23415"|' \
    -e 's|^host = "0.0.0.0"|host = "127.0.0.1"|' \
    -e 's|^\(seeding_type = .*\)|\1\npeer_min_preferred_outbound_count = 0|' \
    -e 's|^log_to_stdout = true|log_to_stdout = false|' \
    -e 's|^log_to_file = false|log_to_file = true|' \
    -e "s|^log_file_path = .*|log_file_path = \"$work/node/epic-server.log\"|" \
    -e 's|^api_secret_path = |#api_secret_path = |' \
    -e 's|^foreign_api_secret_path = |#foreign_api_secret_path = |' \
    "$work/node/epic-server.toml"
fi
(cd "$work/node" && HOME="$work/home" exec "$node" --usernet server run >"$work/node/stdout.log" 2>&1) &
pids+=($!)
for _ in $(seq 1 60); do [ "$(tip)" != none ] && break; sleep 1; done
[ "$(tip)" != none ] || { echo "the node did not start, see $work/node" >&2; exit 1; }

echo "== miner wallet and listener (foreign API on 127.0.0.1:23415)"
# The command line wallet reads its configuration from the directory it
# runs in.
if [ ! -f "$work/miner/epic-wallet.toml" ]; then
  (cd "$work/miner" && HOME="$work/home" "$cli" --usernet --top_level_dir "$work/miner" -p regtest init >/dev/null 2>&1)
  sed -i.bak \
    -e 's|^node_api_secret_path = |#node_api_secret_path = |' \
    -e 's|^use_tor_listener = true|use_tor_listener = false|' \
    "$work/miner/epic-wallet.toml"
fi
(cd "$work/miner" && HOME="$work/home" exec "$cli" --usernet --offline_mode -p regtest \
  listen -m http -n >"$work/miner-listen.log" 2>&1) &
pids+=($!)

echo "== waiting for 20 mined blocks"
for _ in $(seq 1 180); do [ "$(tip)" -ge 20 ] && break; sleep 2; done
echo "tip: $(tip)"

echo "== regtest_test.dart and legacy_interop_test.dart"
cd "$root/packages/epic_native"
EPIC_REGTEST_NODE_URL=http://127.0.0.1:23413
EPIC_REGTEST_PEER_URL=http://127.0.0.1:23415
EPIC_REGTEST_CLI=$cli
EPIC_REGTEST_CLI_DIR=$work/miner
EPIC_REGTEST_CLI_HOME=$work/home
EPIC_REGTEST_CLI_PASSWORD=regtest
export EPIC_REGTEST_NODE_URL EPIC_REGTEST_PEER_URL EPIC_REGTEST_CLI EPIC_REGTEST_CLI_DIR
export EPIC_REGTEST_CLI_HOME EPIC_REGTEST_CLI_PASSWORD
# One file at a time: both pay from the one command line wallet.
dart test --concurrency=1 test/regtest_test.dart test/legacy_interop_test.dart
if [ -n "${EPIC_LEGACY_LIB:-}" ] && [ -n "${EPIC_LEGACY_FIXTURE_OUT:-}" ]; then
  echo "== legacy fixture with history in $EPIC_LEGACY_FIXTURE_OUT"
  dart tool/legacy_fixture.dart "$EPIC_LEGACY_LIB" history "$EPIC_LEGACY_FIXTURE_OUT"
fi
