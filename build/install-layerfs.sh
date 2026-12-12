#!/bin/sh
# Linux host mode. Keep the compiler, sources and binaries local to this checkout.
set -eu
root=$(git rev-parse --show-toplevel)/target/layerfs
rev=1a8d46c24de70d217fa95e510c85beb2575ecfc6
mkdir -p "$root/bin"
export RUSTUP_HOME="$root/rustup"
rustup toolchain install 1.85.1 --profile minimal --no-self-update
if [ ! -d "$root/source" ]; then
    git clone --depth 1 --branch v2.0.0 https://github.com/Ephemeral-AI-Lab/layerfs.git "$root/source"
fi
cd "$root/source"
test "$(git rev-parse HEAD)" = "$rev"
test -z "$(git status --porcelain)"
export CARGO_TARGET_DIR="$root/source/target"
cargo +1.85.1 build --locked --release -p layerfs-cli -p layerfs-daemon -p layerfs-sandbox \
    --bin layerfs --bin layerfs-daemon --bin layerfs-sandbox-helper
for name in layerfs layerfs-daemon layerfs-sandbox-helper; do
    ln -sfn "../source/target/release/$name" "$root/bin/$name"
done
"$root/bin/layerfs" --version --json | jq -e --arg rev "$rev" 'select(.version == "2.0.0" and .commit == $rev and .dirty == false)'
