#!/usr/bin/env bash
# Run ordinary and slow integration tests, then the heavy models' claims
# (SLOW in crates/ink-cli/tests/cli/models.rs). Known wrong answers stay ignored.
# usage: benchmarks/run.sh [NN ...]   (default: the whole slow set; NN: those benchmarks, slow or not)
set -euo pipefail
cd "$(dirname "$0")/.."
# A run takes several GB: where systemd runs user scopes it is capped at
# 16 GB (a run over it is killed, not the machine's other work), and where
# flock is, runs that share the lock file (INK_HEAVY_LOCK) go one at a
# time.
run=()
cap=(systemd-run --user --scope -q -p MemoryMax=16G -p MemorySwapMax=0)
if command -v systemd-run >/dev/null && "${cap[@]}" true 2>/dev/null; then
  run=("${cap[@]}")
fi
lock="${INK_HEAVY_LOCK:-${XDG_CACHE_HOME:-$HOME/.cache}/ink-heavy.lock}"
if command -v flock >/dev/null && mkdir -p "$(dirname "$lock")" 2>/dev/null; then
  run=(flock "$lock" "${run[@]}")
fi
failed=0
# Always the whole workspace: `-p ink-cli` alone turns `slow` off in the other crates, so cargo compiles them again.
run_tests() { ${run[@]+"${run[@]}"} cargo test --profile fast --features slow --no-fail-fast --workspace "$@"; }
cli() { run_tests --test cli "$@"; }
if [ $# -eq 0 ]; then
  run_tests --test '*' || failed=1
  models=slow  # SLOW in crates/ink-cli/tests/cli/models.rs, as the test reads it
else
  tests=(); files=()
  for n in "$@"; do
    match=(benchmarks/"$n"-*.ink)
    if [ ! -e "${match[0]}" ]; then
      echo "benchmarks/run.sh: no benchmark $n (benchmarks/$n-*.ink): the numbers are in benchmarks/README.md" >&2
      exit 2
    fi
    tests+=("benchmarks::b$n"); files+=("${match[@]}")
  done
  cli -- "${tests[@]}" || failed=1
  models="${files[*]}"
fi
INK_MODELS="$models" cli -- models:: || failed=1
exit $failed  # both parts run, so every failure is reported
