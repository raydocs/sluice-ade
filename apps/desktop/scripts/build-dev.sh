#!/bin/sh
set -eu

# Keep the verified Mac framework across checkouts and cargo clean. Respect isolated build caches.
if [ "$(uname -s)" = Darwin ]; then
    export CEF_PATH="${CEF_PATH:-${HOME:?}/.cache/nexus-cef}"
fi
exec cargo build --locked -p nexus-desktop-gpui --bin sluice-desktop "$@"
