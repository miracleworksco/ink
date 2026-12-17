#!/usr/bin/env bash
# Flow's full GPU test suite (ink-gpu-readback, ink-lbm, ink-flow, and
# ink-ext's flow integration & CLI tests). Run on a machine with a Vulkan or
# Metal GPU.
set -euo pipefail
cd "$(dirname "$0")"
PROFILE="${INK_TEST_PROFILE:-fast}"
run() { echo "== $*"; cargo test --profile "$PROFILE" "$@"; }
run -p ink-gpu-readback
run -p ink-lbm
run -p ink-flow
run -p ink-ext --test flow
run -p ink-ext --test cli -- flow:: units:: withheld::
