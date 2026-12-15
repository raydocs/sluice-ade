# Shortcuts for the commands in README.md and CONTRIBUTING.md.
# Run `just --list` to see them.

[private]
default:
    @just --list

# Build, check or test one package with Subrosa where verified, otherwise Cargo.
[positional-arguments]
dev action package:
    #!/bin/sh
    set -eu
    case "$1" in
        build|check|test) ;;
        *) echo 'Usage: just dev <build|check|test> <package>' >&2; exit 2 ;;
    esac
    tool=cargo
    package=$2
    set -- "$1" --locked -p "$package"
    case "$1:$package" in
        *:sluice-bridge|*:nexus-agents|*:nexus-credentials|*:nexus-providers|\
        build:nexus-desktop-record|check:nexus-desktop-updates)
            if [ -z "${CARGO_BUILD_TARGET:-}" ] && command -v sr >/dev/null &&
                [ "$(rustc --print host-tuple)" = x86_64-unknown-linux-gnu ] &&
                [ "$(sr --version)" = 'subrosa 0.2.0 (02146cb950750e4c58e775708b0b5304ec02d020)' ]; then
                tool=sr
                if [ "$1" = test ]; then set -- "$@" --verify-reuse; fi
            fi
            ;;
    esac
    echo "$tool $*" >&2
    exec "$tool" "$@"

# Run the desktop app in the fast profile, for the edit loop.
run:
    cargo run -p nexus-desktop-gpui --bin sluice-desktop --locked --profile fast

# Run the desktop app in release, to judge how it feels.
release:
    cargo run -p nexus-desktop-gpui --bin sluice-desktop --locked --release

# Format the Rust code.
fmt:
    cargo fmt

# The checks to run before you push: format, clippy, and the desktop app's architecture ratchet.
check:
    cargo fmt --check
    cargo clippy --locked --all-targets
    python3 apps/desktop/scripts/architecture_check.py

# The Rust tests, then the kit's and the phone app's tests (needs `npm ci` once).
test:
    cargo test --locked
    npm test

# Lint the Markdown with the repository's .markdownlint.jsonc. Third-party license texts stay as written.
lint-md:
    npx -y markdownlint-cli2 "**/*.md" "!**/node_modules/**" "!vendor/**" "!target/**" "!apps/desktop/licenses/**"
