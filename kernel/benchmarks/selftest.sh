#!/usr/bin/env bash
# The slow models' runner, checked with a fake cargo and systemd-run:
# benchmarks/run.sh runs uncapped where it cannot cap, and runs both its
# parts whichever fails. Seconds.
#
# usage: benchmarks/selftest.sh   (RUN_SH=PATH: another benchmarks/run.sh to check)
set -u
unset INK_MODELS
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
wrong=0
expect() { # pass|fail LABEL COMMAND...: COMMAND, in a subshell of its own, must pass or fail
  local want=$1 label=$2 got; shift 2
  if ( "$@" ) > "$T/out" 2>&1; then got=pass; else got=fail; fi
  if [ "$got" = "$want" ]; then echo "ok    $label"; else echo "WRONG $label: wanted $want, got $got"; sed 's/^/      /' "$T/out"; wrong=$((wrong + 1)); fi
}
mkdir -p "$T/bin"

# benchmarks/run.sh (RUN_SH, default beside this file)
RUN_SH="${RUN_SH:-$(dirname "$(readlink -f "$0")")/run.sh}"
if [ -f "$RUN_SH" ]; then
  B="$T/bench"; mkdir -p "$B/benchmarks"; cp "$RUN_SH" "$B/benchmarks/run.sh"
  printf '#!/bin/sh\nexit 1\n' > "$T/bin/systemd-run"; chmod +x "$T/bin/systemd-run"
  cat > "$T/bin/cargo" <<'SH'
#!/bin/sh
echo "INK_MODELS=${INK_MODELS:-} $*" >> "$RAN"
case " $* " in *" $FAIL "*) exit 101 ;; esac
SH
  chmod +x "$T/bin/cargo"
  run() {
    : > "$T/ran"
    env PATH="$T/bin:$PATH" XDG_CACHE_HOME="$T" RAN="$T/ran" FAIL="$1" bash "$B/benchmarks/run.sh" "${@:2}"
  }
  bothrun() { # Fail either cargo invocation and check that both still ran with the right selection.
    ! run "$1" && diff -u - "$T/ran" <<'EOF'
INK_MODELS= test --profile fast --features slow --no-fail-fast --workspace --test *
INK_MODELS=slow test --profile fast --features slow --no-fail-fast -p ink-cli --test cli -- models::
EOF
  }
  expect pass "slow models: no cap runs uncapped" run none
  expect pass "slow models: failing integration tests still let the models run, and fail the run" bothrun --workspace
  expect pass "slow models: failing models fail the run" bothrun models::
  numbered() {
    touch "$B/benchmarks/06-example.ink"
    run none 06 && diff -u - "$T/ran" <<'EOF'
INK_MODELS= test --profile fast --features slow --no-fail-fast -p ink-cli --test cli -- benchmarks::b06
INK_MODELS=benchmarks/06-example.ink test --profile fast --features slow --no-fail-fast -p ink-cli --test cli -- models::
EOF
  }
  expect pass "numbered benchmarks: run the selected tests and models with slow enabled" numbered
else
  echo "WRONG no benchmarks/run.sh at $RUN_SH"; wrong=$((wrong + 1))
fi

[ $wrong = 0 ] && echo "slow models' self-test: ok" || { echo "slow models' self-test: FAILED ($wrong wrong)"; exit 1; }
