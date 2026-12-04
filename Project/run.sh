#!/usr/bin/env bash
# Launch the Rust WorkshopDL-Linux app from its project folder.
set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$PROJECT_DIR/.." && pwd)"
BIN="$ROOT/target/release/workshopdl-linux"

needs_rebuild=0
if [ ! -x "$BIN" ] || [ "${WORKSHOPDL_REBUILD:-0}" = "1" ]; then
    needs_rebuild=1
elif [ -d "$ROOT/src" ] && [ -n "$(find "$ROOT/src" "$ROOT/assets" "$ROOT/Cargo.toml" "$ROOT/Cargo.lock" -newer "$BIN" 2>/dev/null | head -n 1)" ]; then
    needs_rebuild=1
fi

if [ "$needs_rebuild" = "1" ]; then
    if [ -f "$HOME/.cargo/env" ]; then
        # shellcheck disable=SC1091
        source "$HOME/.cargo/env"
    fi
    (cd "$ROOT" && cargo build --release)
fi

export WORKSHOPDL_PROJECT_DIR="$PROJECT_DIR"
exec "$BIN" "$@"
