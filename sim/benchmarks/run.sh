#!/usr/bin/env bash
# ext's benchmarks: each file's own
# claims by the model rule (ink-ext/tests/cli/models.rs, given the file in
# INK_MODELS), then
# its key queries against the hand calculations; pass/fail and wall time per
# file, as the kernel's benchmarks/run.sh reports. First the simulation
# benchmarks' key answers that are tests (bNN_ in
# ink-ext/tests/cli/benchmarks.rs, the slow ones ignored by cargo test).
# usage: benchmarks/run.sh [PATTERN]   (e.g. benchmarks/run.sh 13)
#   INK_EXT=/path/to/ink   ext's binary (default: target/fast/ink; INK is the kernel's)
set -u
here="$(cd "$(dirname "$0")" && pwd)"
export INK_EXT="${INK_EXT:-$here/../target/fast/ink}"
export INK="$INK_EXT"
[ -x "$INK" ] || { echo "no ink binary at $INK: cargo build --profile fast in $here/.., or set INK_EXT"; exit 1; }
cd "$here"
pattern="${1:-}"
out="$(mktemp -d)"; trap 'rm -rf "$out"' EXIT
pv() { python3 -c "import json,sys,math; d=json.load(sys.stdin); print($1)"; }
py() { python3 -c "import json,sys,math; d=json.load(sys.stdin); sys.exit(0 if ($1) else 1)"; }
# A solve's {columns, rows} probes as records (as benchmarks/run.sh reads
# them): one probe's field, probe INDEX KEY [COMPONENT].
TABLE='def rec(t):
    out = []
    for row in t["rows"]:
        r = {}
        for c, v in zip(t["columns"], row):
            *up, k = c.split("."); o = r
            for u in up: o = o.setdefault(u, {})
            o[k] = v
        out.append(r)
    return out
d = json.load(sys.stdin)
for k, x in list(d.items()):
    if isinstance(x, dict) and set(x) == {"columns", "rows"}: d[k] = rec(x)'
probe() { python3 -c "import json,sys
$TABLE
p=d['probes'][$1]['$2']; print(p if '${3:-}'=='' else p[${3:-0}])"; }
near() { python3 -c "import sys; v,r,t=map(float,sys.argv[1:]); sys.exit(0 if abs(v-r)<=t*abs(r) else 1)" "$1" "$2" "$3"; }
pass=0; fail=0
tests=("benchmarks::b${pattern}")
if (cd .. && cargo test -q --profile fast -p ink-ext --test cli -- --include-ignored "${tests[@]}"); then
  pass=$((pass + 1)); echo "PASS  ${tests[*]}"
else
  fail=$((fail + 1)); echo "FAIL  ${tests[*]}"
fi
for f in [0-9][0-9]-*.ink; do
  [ -n "$pattern" ] && [[ ! "$f" =~ ^$pattern ]] && continue
  t0=$(date +%s)
  if ! m=$(cd .. && INK_MODELS="benchmarks/$f" cargo test -q --profile fast -p ink-ext --test cli -- --exact models::every_model_passes_the_model_rule 2>&1); then
    echo "FAIL  $f: $(echo "$m" | grep -v '^ *$' | tail -5 | tr '\n' ';')"; fail=$((fail + 1)); continue
  fi
  ok=0; detail=""
  case "$f" in
    27-*) # straight bore: dp vs Hagen-Poiseuille (8 cells per radius: +4.2%, the ports' entry and exit losses; docs/FLOW.md), mass conserved;
          # the U-bend / straight dp ratio within 3% of 2.018. By hand only (minutes): the conjugate heat run
      r=$("$INK" flow "$f" --name straight-oil)
      u=$("$INK" flow "$f" --name ubend-oil)
      dp=$(echo "$r" | pv "next(p['pressure_mpa'] * 1e6 for p in d['results']['ports'] if p['name'] == 'in')")
      du=$(echo "$u" | pv "next(p['pressure_mpa'] * 1e6 for p in d['results']['ports'] if p['name'] == 'in')")
      mb=$(echo "$r" | pv "abs(sum(p['flow_in_mm3_s'] for p in d['results']['ports'])) / 2000")
      detail="straight dp $dp Pa (Hagen-Poiseuille 1527.9, header 1590.9), mass imbalance $mb; U-bend dp $du Pa (ratio 2.018); heat by hand"
      near "$dp" 1527.9 0.10 && near "$du" "$(python3 -c "print(2.018 * $dp)")" 0.03 && python3 -c "import sys; sys.exit(0 if $mb < 1e-3 else 1)" \
        && echo "$r" | py "d['solver']['converged']" && echo "$u" | py "d['solver']['converged']" && ok=1 ;;
    38-*) # a bore fed turbulent at Reynolds 5300: the inlet's flow its speed x section (0.5%), mass conserved,
          # u_tau / U_b from the wall force within 20% of El Khoury's DNS 0.06832 (docs/FLOW.md)
      r=$("$INK" flow "$f" --name pipe)
      q=$(echo "$r" | pv "next(p['flow_in_mm3_s'] / (1060 * p['section']['area_mm2']) for p in d['results']['ports'] if p['name'] == 'in')")
      mb=$(echo "$r" | pv "abs(sum(p['flow_in_mm3_s'] for p in d['results']['ports'])) / next(p['flow_in_mm3_s'] for p in d['results']['ports'] if p['name'] == 'in')")
      ut=$(echo "$r" | pv "math.sqrt(d['results']['force_on_solid_n'][0] / (math.pi * 5e-3 * 39.5e-3) / 998) / 1.06")
      detail="inlet flow / speed x section $q, mass imbalance $mb, u_tau / U_b $ut (DNS 0.06832)"
      near "$q" 1 0.005 && python3 -c "import sys; sys.exit(0 if $mb < 1e-3 else 1)" && near "$ut" 0.06832 0.20 && ok=1 ;;
    39-*) # an oil manifold driven by pressure: each port flow's band holds icoFoam's range over three meshes, mass conserved
      r=$("$INK" flow "$f" --name split)
      ref="[('feed', 5710.9, 5713.4), ('out1', -717.3, -697.3), ('out2', -1716.7, -1702.4), ('out3', -3299.4, -3291.5)]"
      rows="[(lo, hi, b) for n, lo, hi in $ref for b in d['band']['rows'] if b['of'] == 'results.ports.%s.flow_in_mm3_s' % n]"
      detail=$(echo "$r" | pv "' '.join('%.0f [%.0f, %.0f] (%.0f to %.0f)' % (b['mean'], b['low'], b['high'], lo, hi) for lo, hi, b in $rows)")
      echo "$r" | py "len($rows) == 4 and all(b['low'] is not None and b['low'] <= lo and hi <= b['high'] for lo, hi, b in $rows)" \
        && echo "$r" | py "abs(sum(p['flow_in_mm3_s'] for p in d['results']['ports'])) < 1e-3 * d['results']['ports'][0]['flow_in_mm3_s']" \
        && echo "$r" | py "d['solver']['converged']" && ok=1 ;;
    *) ok=1 ;;
  esac
  if [ "$ok" = 1 ]; then pass=$((pass + 1)); printf 'PASS  %-28s %5ss  %s\n' "$f" "$(( $(date +%s) - t0 ))" "$detail"
  else fail=$((fail + 1)); printf 'FAIL  %-28s %5ss  %s\n' "$f" "$(( $(date +%s) - t0 ))" "$detail"; fi
done
echo "$pass passed, $fail failed"
[ "$fail" = 0 ] && [ "$pass" -gt 0 ]
