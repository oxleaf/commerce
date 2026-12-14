#!/bin/sh
# Runs commerce's checks against core's `main` in ../oxleaf instead of the published `oxleaf`
# (R-01): the same check as CI's `core-main` job. Cargo.lock is restored afterwards, so the
# committed lockfile keeps the published versions.
set -eu
cd "$(dirname "$0")/.."
core="$(cd ../oxleaf/crates/oxleaf && pwd)"
patch="patch.crates-io.oxleaf.path=\"$core\""
cp Cargo.lock Cargo.lock.published
trap 'mv Cargo.lock.published Cargo.lock' EXIT
cargo clippy --workspace --all-targets --config "$patch" -- -D warnings
cargo test --workspace --config "$patch" "$@"
