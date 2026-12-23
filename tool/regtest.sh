#!/usr/bin/env bash
# Runs packages/epic_native/test/regtest_test.dart against a
# private EPIC chain: epic-node in usernet mode with its test miner, and an
# epic-wallet command line wallet that owns the mined coins and runs a foreign
# API listener. The node and the wallet are built from the revisions that
# rust/Cargo.toml pins, with the Rust version the library is built with.
#
#   tool/regtest.sh [epic-node repository] [epic-wallet repository]
#
# Each argument is a URL or a local clone to fetch the pinned revision from.
# Without arguments both come from github.com/cypherstack. Everything lives
# under $EPIC_REGTEST_DIR (default: a temp dir) and the processes are stopped
# at exit. The node and the wallet run with HOME inside that directory, so
# ~/.epic is not touched. Needs cargo, git, python3, curl and a Dart SDK on
# PATH.
#
# With EPIC_LEGACY_LIB set to flutter_libepic's native library for this host,
# test/legacy_interop_test.dart also pays between this package and that
# library. With EPIC_LEGACY_FIXTURE_OUT set as well, tool/legacy_fixture.dart
# then writes the wallet with history of test/fixtures to that directory.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd -P)
crate=$root/packages/epic_native/rust
work=${EPIC_REGTEST_DIR:-$(mktemp -d)}
export GIT_SSH_COMMAND=/bin/false
RUSTUP_TOOLCHAIN=$(sed -n 's/^channel = "\(.*\)"/\1/p' "$crate/rust-toolchain.toml")
export RUSTUP_TOOLCHAIN
mkdir -p "$work/home" "$work/node" "$work/walletA" "$work/src"

# The revision a repository is pinned to in the crate's manifest.
pinned() {
  grep -o "cypherstack/$1\", rev = \"[0-9a-f]*\"" "$crate/Cargo.toml" | head -n 1 | grep -o '[0-9a-f]\{40\}'
}
# Checks the pinned revision of $1 out under $work/src from $2.
fetch() {
  local name=$1 from=$2 rev dir=$work/src/$1
  rev=$(pinned "$name")
  [ -d "$dir/.git" ] || git init -q "$dir"
  git -C "$dir" cat-file -e "$rev^{commit}" 2>/dev/null || git -C "$dir" fetch -q "$from" "$rev"
  git -C "$dir" checkout -q --detach "$rev"
  # The locked traitobject 0.1.0 does not compile with current Rust.
  (cd "$dir" && cargo update -q -p traitobject --precise 0.1.1)
}
fetch epic-node "${1:-https://github.com/cypherstack/epic-node}"
fetch epic-wallet "${2:-https://github.com/cypherstack/epic-wallet}"
# This epic-node revision ignores skip_sync_wait: a node without peers that
# are past the genesis block waits for them forever, and its test miner
# waits for the sync. Let the miner of this private chain start at once.
sed -i 's/while self\.sync_state\.is_syncing() {/while false {/' \
  "$work/src/epic-node/servers/src/mining/test_miner.rs"
grep -q 'while false {' "$work/src/epic-node/servers/src/mining/test_miner.rs"

echo "== building epic (node) and epic-wallet (cli) with Rust $RUSTUP_TOOLCHAIN"
(cd "$work/src/epic-node" && cargo build -q --release --bin epic --target-dir "$work/target-node" 2>"$work/build-node.log")
(cd "$work/src/epic-wallet" && cargo build -q --release --bin epic-wallet --target-dir "$work/target-wallet" 2>"$work/build-wallet.log")
node=$work/target-node/release/epic
cli=$work/target-wallet/release/epic-wallet
unset RUSTUP_TOOLCHAIN

# exec inside the subshells, so these pids are the binaries themselves.
pids=()
cleanup() { for p in "${pids[@]:-}"; do kill "$p" 2>/dev/null || true; done; }
trap cleanup EXIT

echo "== usernet node with the test miner (foreign API on 127.0.0.1:23413)"
(cd "$work/node" && HOME="$work/home" "$node" --usernet server config >/dev/null)
sed -i.bak \
  -e "s|^db_root = .*|db_root = \"$work/node/chain_data\"|" \
  -e 's|^run_tui = true|run_tui = false|' \
  -e 's|^run_test_miner = false|run_test_miner = true|' \
  -e 's|^#test_miner_wallet_url = .*|test_miner_wallet_url = "http://127.0.0.1:23415"|' \
  -e 's|^log_to_stdout = true|log_to_stdout = false|' \
  -e "s|^log_file_path = .*|log_file_path = \"$work/node/epic-server.log\"|" \
  -e 's|^api_secret_path = |#api_secret_path = |' \
  -e 's|^foreign_api_secret_path = |#foreign_api_secret_path = |' \
  "$work/node/epic-server.toml"

echo "== miner wallet and listener (foreign API on 127.0.0.1:23415)"
(cd "$work" && HOME="$work/home" "$cli" --usernet --top_level_dir "$work/walletA" -p regtest init >/dev/null 2>&1)
sed -i.bak -e 's|^node_api_secret_path = |#node_api_secret_path = |' "$work/walletA/epic-wallet.toml"
(cd "$work/walletA" && HOME="$work/home" exec "$cli" --usernet --top_level_dir "$work/walletA" -p regtest \
  listen -m http -n >"$work/walletA-listen.log" 2>&1) &
pids+=($!)

(cd "$work/node" && HOME="$work/home" exec "$node" --usernet server run >"$work/node/stdout.log" 2>&1) &
pids+=($!)

tip() {
  curl -s -m 5 -X POST http://127.0.0.1:23413/v2/foreign -H 'content-type: application/json' \
    -d '{"jsonrpc":"2.0","method":"get_tip","id":1,"params":[]}' \
    | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["result"]["Ok"]["height"])' 2>/dev/null || echo 0
}
echo "== waiting for 20 mined blocks"
for _ in $(seq 1 180); do [ "$(tip)" -ge 20 ] && break; sleep 2; done
echo "tip: $(tip)"

echo "== regtest_test.dart and legacy_interop_test.dart"
cd "$root/packages/epic_native"
EPIC_REGTEST_NODE_URL=http://127.0.0.1:23413
EPIC_REGTEST_PEER_URL=http://127.0.0.1:23415
EPIC_REGTEST_CLI=$cli
EPIC_REGTEST_CLI_DIR=$work/walletA
EPIC_REGTEST_CLI_HOME=$work/home
EPIC_REGTEST_CLI_PASSWORD=regtest
export EPIC_REGTEST_NODE_URL EPIC_REGTEST_PEER_URL EPIC_REGTEST_CLI EPIC_REGTEST_CLI_DIR
export EPIC_REGTEST_CLI_HOME EPIC_REGTEST_CLI_PASSWORD
dart test test/regtest_test.dart test/legacy_interop_test.dart
if [ -n "${EPIC_LEGACY_LIB:-}" ] && [ -n "${EPIC_LEGACY_FIXTURE_OUT:-}" ]; then
  echo "== legacy fixture with history in $EPIC_LEGACY_FIXTURE_OUT"
  dart tool/legacy_fixture.dart "$EPIC_LEGACY_LIB" history "$EPIC_LEGACY_FIXTURE_OUT"
fi
