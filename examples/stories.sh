#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
if [ -z "${STUDIO_BIN:-}" ]; then
  cargo build --locked --bin studio
  STUDIO_BIN=target/debug/studio
fi
node examples/stories.mjs "$@"
for name in narrated documentary; do
  "$STUDIO_BIN" export "author/$name.ts" --out "target/stories/$name.mp4" --json
done
