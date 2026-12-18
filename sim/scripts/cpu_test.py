#!/usr/bin/env python3
"""The sim's CPU tests (cpu-test.sh): which test programs a change runs, and running them.

usage: cpu-test.sh [--quick] [--all] [--contract] [--slow]
  (none)      the everyday tests; with SIM_TEST_SINCE set, only those its change reaches
  --quick     the same (the public CI's name for it)
  --all       every everyday test, whatever SIM_TEST_SINCE says
  --contract  the kernel's contract: every target compiled, and the fast tests that pin what the
              kernel's measures give (what a change to the kernel alone runs)
  --slow      every test, the slow ones too (`cfg_attr(not(feature = "slow"), ignore = ...)`),
              one program at a time

What a change runs (SIM_TEST_SINCE, the commit the change is measured from):
  - nothing here, only the kernel's (or anything else upstream): the contract;
  - a file here outside one crate (Cargo.lock, examples/, benchmarks/, docs/, this script): all;
  - crates: those crates and every crate that depends on them (read from each Cargo.toml), and
    of ink-ext's tests only those on the changed side (FEM or DYNAMICS below).

The programs are built once, then run SIM_JOBS at a time, the longest first (as they last ran).
On up to four cores one program gets all cores. Otherwise two share them evenly to keep the cores
busy through each other's tail (one at a time: 492 s, two: 442 s). See Budget for how each uses
its share. TEST_THREADS and RAYON_NUM_THREADS, when set, are taken as they are.
A program prints as it ends; one still running says so every 30 s; one that uses under 0.1 s of
CPU (with every process it started) in SIM_STALL_TIMEOUT seconds (default 120) is stopped and
fails, as is one still running at SIM_BINARY_TIMEOUT (default 1800 s on 16 or more cores,
scaled inversely below 16; 0 never, nor with --slow): a cap, not a check of speed.
"""
from __future__ import annotations

import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

SIM = Path(__file__).resolve().parents[1]
WRITING = os.environ.get("SIM_TEST_IGNORE", "").split()
SLOW_FEATURES = "ink-ext/slow,ink-dynamics/slow"

# The three sides ink-ext's tests split along: the FEM solver and what is built on it, the
# motion solver and what is built on it, and the LBM flow solver. A crate on none runs all sides.
FEM = {"ink-fem", "ink-sim", "ink-study", "ink-topology"}
DYNAMICS = {"ink-carried", "ink-dynamics", "ink-effort"}
FLOW = {"ink-gpu-readback", "ink-lbm", "ink-flow"}
ALL_SIDES = (FEM, DYNAMICS, FLOW)
EXT = "ink-ext"
# ink-ext's test programs, by side; one not named runs for any.
EXT_SIDE = {"sim": FEM, "missed_beside_seen": FEM, "topology": FEM, "dynamics": DYNAMICS, "flow": FLOW}
# Test binaries that require a hardware GPU (run by ./gpu-test.sh, not cpu-test.sh).
GPU_ONLY = {
    ("ink-lbm", "device_lost"),
    ("ink-lbm", "regressions"),
    ("ink-lbm", "turbulence"),
    ("ink-lbm", "validation"),
    ("ink-ext", "flow"),
}
# Per-program test filters on CPU-only runs so cpu-test.sh exercises pure-CPU flow unit tests
# without spending 20-40 minutes stepping GPU lattices on software lavapipe (gpu-test.sh runs all).
CPU_FILTERS = {
    ("ink-lbm", "ink_lbm"): ["--skip", "tests::"],
    ("ink-flow", "ink_flow"): [
        "--skip", "a_bore_whose_four_times_cells_close_it_is_banded_from_three_sizes",
        "--skip", "a_claim_on_a_flows_drag_holds_only_across_its_band",
        "--skip", "a_claim_on_a_flows_field_is_not_decided_without_a_band",
        "--skip", "a_claim_on_a_flows_largest_speed_holds_only_across_its_band",
        "--skip", "a_cubes_band_covers_its_drag_at_placements_it_did_not_run",
        "--skip", "a_largest_speed_without_its_band_or_a_settled_flow_decides_nothing",
        "--skip", "a_size_one_placement_answered_at_is_no_mean_to_ink_flow_or_a_claim",
        "--skip", "a_summary_does_not_supply_a_later_probes_field_means",
        "--skip", "the_heat_crosses_periodic_faces_as_the_flow_does",
        "--skip", "the_heats_flow_keeps_each_passages_measured_flow",
    ],
}
# The cli program's tests by side, the longest name that starts theirs deciding; the rest (models::,
# docs::, withheld::, ...) and those named None here (studies loaded from a motion) run for any.
CLI_SIDE = {
    "dynamics::": DYNAMICS,
    "dynamics::study_loads::": None,
    "flow::": FLOW,
    "units::": FLOW,
    "studies::": FEM,
    "studies::thermal::": None,
    "studies::queries::": None,
    "topology::": FEM,
    "benchmarks::": FEM,
    "receipt::": FEM,
    "cache::": FEM,
}
# The contract: what a kernel change can break here, fast. Every crate but ink-study (its tests
# are FEM studies the sim's own cover) and ink-lbm (GPU solver; ink-flow unit tests and cli cover
# the language contract), ink-ext's dynamics, and of its cli the modules that pin
# models, claims and the cache.
CONTRACT_SKIP = {"ink-study", "ink-lbm"}
CONTRACT_EXT = {"dynamics"}
CONTRACT_CLI = ["models::", "require::", "receipt::", "cache::", "docs::", "help::"]
# Threads a test of a program starts beside libtest's own (missed_beside_seen's `each`).
INNER = {"missed_beside_seen": 4}
# Programs whose tests run the `ink` binary.
CHILDREN = {"cli"}


def log(msg: str) -> None:
    print(f"[sim] {msg}", flush=True)


# --- which programs ---------------------------------------------------------------------------


def crates(sim: Path = SIM) -> dict[str, set[str]]:
    """Each crate here by name, and the crates here it depends on (by path, any kind of dependency)."""
    dirs: dict[Path, str] = {}
    manifests: dict[str, dict] = {}
    for m in sorted(sim.glob("*/Cargo.toml")):
        data = tomllib.loads(m.read_text())
        if "package" in data:
            dirs[m.parent.resolve()] = data["package"]["name"]
            manifests[data["package"]["name"]] = (m.parent, data)
    out: dict[str, set[str]] = {}
    for name, (d, data) in manifests.items():
        deps: set[str] = set()
        tables = [data.get(k, {}) for k in ("dependencies", "dev-dependencies", "build-dependencies")]
        tables += [t.get(k, {}) for t in data.get("target", {}).values() for k in ("dependencies", "dev-dependencies")]
        for table in tables:
            for spec in table.values():
                if isinstance(spec, dict) and "path" in spec:
                    dep = dirs.get((d / spec["path"]).resolve())
                    if dep:
                        deps.add(dep)
        out[name] = deps
    return out


def dependents(graph: dict[str, set[str]], changed: set[str]) -> set[str]:
    """The changed crates and every crate that depends on one, directly or through another."""
    out = set(changed)
    grew = True
    while grew:
        grew = False
        for name, deps in graph.items():
            if name not in out and deps & out:
                out.add(name)
                grew = True
    return out


def cli_side(test: str) -> set[str] | None:
    """The side a cli test is on (None: either)."""
    named = [p for p in CLI_SIDE if test.startswith(p)]
    return CLI_SIDE[max(named, key=len)] if named else None


@dataclass
class Scope:
    """What to run: the crates whose test programs run (`crates`), of ink-ext's tests those on
    `sides` (FEM, DYNAMICS), and with `contract` the contract's programs besides."""

    mode: str
    crates: set[str]
    sides: list[set[str]] = field(default_factory=lambda: list(ALL_SIDES))
    contract: bool = False
    why: str = ""
    every: set[str] = field(default_factory=set)  # every crate here, to name the contract's

    def runs(self, crate: str, target: str) -> bool:
        """Whether a program runs (some of its tests, for ink-ext's cli)."""
        if (crate, target) in GPU_ONLY:
            return False
        if crate != EXT:
            return crate in self.crates or (self.contract and crate not in CONTRACT_SKIP)
        mine = EXT in self.crates
        if target == "cli":
            return mine or self.contract
        if target in EXT_SIDE:
            return (mine and EXT_SIDE[target] in self.sides) or (self.contract and target in CONTRACT_EXT)
        return mine or self.contract

    def keeps(self, test: str) -> bool:
        """Whether ink-ext's cli program runs a test of its."""
        s = cli_side(test)
        mine = EXT in self.crates and (s is None or s in self.sides)
        return mine or (self.contract and test.split("::", 1)[0] + "::" in CONTRACT_CLI)

    def describe(self) -> str:
        parts = sorted(c for c in self.crates | (self.every - CONTRACT_SKIP if self.contract else set()) if c != EXT)
        if EXT in self.crates or self.contract:
            if EXT in self.crates and len(self.sides) == len(ALL_SIDES):
                parts.append(EXT)
            else:
                names = ["fem" if s is FEM else ("dynamics" if s is DYNAMICS else "flow") for s in self.sides] if EXT in self.crates else []
                parts.append(f"{EXT}({'+'.join(names + (['contract'] if self.contract else []))})")
        return f"{self.mode}{f' ({self.why})' if self.why else ''} -> testing {', '.join(parts)}"


def everything(graph: dict[str, set[str]], why: str = "") -> Scope:
    return Scope("all", set(graph), why=why)


def contract(graph: dict[str, set[str]]) -> Scope:
    return Scope("contract", set(), sides=[], contract=True, every=set(graph))


def scope(graph: dict[str, set[str]], paths: list[str], sim_rel: str) -> Scope:
    """What a change to `paths` (relative to the repository's root) runs; `sim_rel` is this
    workspace's folder there."""
    paths = [p for p in paths if p.rsplit("/", 1)[-1] not in WRITING]
    prefix = sim_rel.rstrip("/") + "/" if sim_rel not in ("", ".") else ""
    here = [p[len(prefix):] for p in paths if p.startswith(prefix)]
    upstream = len(here) < len(paths)
    if not here:
        s = contract(graph)
        s.why = "nothing here changed" if not paths else "only upstream changed"
        return s
    changed: set[str] = set()
    for p in here:
        top = p.split("/", 1)[0]
        if "/" not in p or top not in graph:
            return everything(graph, f"{p} is no one crate's")
        changed.add(top)  # a crate's folder is its name (the workspace's members are ink-*)
    closure = dependents(graph, changed)
    hit = closure - {EXT}
    if EXT in changed or hit - FEM - DYNAMICS - FLOW:
        sides = list(ALL_SIDES)
    else:
        sides = [s for s in ALL_SIDES if hit & s]
    why = "changed " + " ".join(sorted(changed)) + (" and upstream" if upstream else "")
    return Scope("crates+contract" if upstream else "crates", closure, sides, upstream, why, set(graph))


def git_changed(since: str) -> list[str]:
    root = subprocess.run(["git", "rev-parse", "--show-toplevel"], cwd=SIM, check=True, capture_output=True, text=True).stdout.strip()

    def lines(*args: str) -> list[str]:
        out = subprocess.run(["git", "-C", root, *args], check=True, capture_output=True, text=True).stdout
        return [p for p in out.split("\0") if p]

    paths = set(lines("diff", "--name-only", "--no-renames", "-z", since))
    paths.update(lines("ls-files", "--others", "--exclude-standard", "-z"))
    return sorted(paths)


def sim_rel() -> str:
    root = Path(subprocess.run(["git", "rev-parse", "--show-toplevel"], cwd=SIM, check=True, capture_output=True, text=True).stdout.strip())
    return SIM.relative_to(root.resolve()).as_posix()


# --- threads ----------------------------------------------------------------------------------


def cores() -> int:
    try:
        return len(os.sched_getaffinity(0))
    except AttributeError:
        return os.cpu_count() or 4


@dataclass
class Budget:
    """Threads: `jobs` programs at once, each given an even share of the cores. rayon's pool is the
    process's, shared by all its tests at once (a pool of 2 for 8 tests left ink-dynamics 121 s on
    4 of 16 cores, a pool of 16 53 s), so a program's pool is its share and as many tests run as
    the share holds. Not more: two programs each with a pool of every core took ink-study's plug
    448 s, not 66, and the sim's tests past 600 s, not 300 to 600 (16 cores, 2026-12-06).
    `rayon` and `tests` are the caller's, when given."""

    jobs: int
    n: int  # cores
    rayon: int | None = None
    tests: int | None = None

    def plan(self, target: str) -> tuple[int, int]:
        """Tests at once, and rayon threads, for a program."""
        share = max(1, self.n // self.jobs)
        if target in CHILDREN:
            # Its tests run `ink`, each a process with a pool of its own: the share split among them.
            tests = self.tests or max(1, share // 2)
            return tests, self.rayon or max(1, share // tests)
        return self.tests or max(1, share // INNER.get(target, 1)), self.rayon or share


def budget(n: int, slow: bool, env: dict[str, str]) -> Budget:
    rayon = int(env["RAYON_NUM_THREADS"]) if env.get("RAYON_NUM_THREADS") else None
    tests = int(env["TEST_THREADS"]) if env.get("TEST_THREADS") else None
    if slow:
        # Memory, not cores, bounds the slow set: one program, two tests at a time (16 GB peak, 2026-11-24).
        return Budget(1, n, rayon, tests or 2)
    default_jobs = 1 if n <= 4 else 2
    return Budget(max(1, int(env.get("SIM_JOBS") or default_jobs)), n, rayon, tests)


def binary_timeout(n: int, slow: bool, env: dict[str, str]) -> float:
    return 0.0 if slow else float(env.get("SIM_BINARY_TIMEOUT") or 1800 * max(1, 16 / n))


# --- running ----------------------------------------------------------------------------------


@dataclass
class Program:
    crate: str
    target: str
    kind: str
    cwd: str
    exe: str
    args: list[str] = field(default_factory=list)  # test filters

    @property
    def name(self) -> str:
        return self.crate if self.kind == "lib" else f"{self.crate}::{self.target}"


def build(args: list[str]) -> list[Program]:
    """Builds every test program (cargo's output streaming as it goes) and lists them."""
    t0 = time.time()
    cmd = ["cargo", "test", "--locked", "--no-run", "--workspace", "--all-targets", "--message-format=json-render-diagnostics", *args]
    log(" ".join(cmd[:6] + args))
    p = subprocess.Popen(cmd, cwd=SIM, stdout=subprocess.PIPE, text=True)
    out = []
    names = {}
    for m in SIM.glob("*/Cargo.toml"):
        data = tomllib.loads(m.read_text())
        if "package" in data:
            names[m.parent.resolve()] = data["package"]["name"]
    for line in p.stdout:
        try:
            m = json.loads(line)
        except json.JSONDecodeError:
            print(line, end="", flush=True)
            continue
        if m.get("reason") == "compiler-artifact" and m.get("executable") and m["profile"]["test"]:
            d = Path(m["manifest_path"]).parent
            kind = m["target"]["kind"][0]
            out.append(Program(names.get(d.resolve(), d.name), m["target"]["name"], kind, str(d), m["executable"]))
    if p.wait() != 0:
        sys.exit(f"[sim] build failed ({time.time() - t0:.0f}s)")
    log(f"built {len(out)} test programs in {time.time() - t0:.0f}s")
    return out


def filters(p: Program, s: Scope) -> list[str]:
    """The cli program's filters: its tests the scope keeps, by name (none, where it keeps all)."""
    out = subprocess.run([p.exe, "--list", "--format", "terse"], cwd=p.cwd, check=True, capture_output=True, text=True).stdout
    tests = [ln[: -len(": test")] for ln in out.splitlines() if ln.endswith(": test")]
    keep = [t for t in tests if s.keeps(t)]
    return [] if len(keep) == len(tests) else ["--exact", *keep]


def tree_cpu(pid: int) -> float | None:
    """CPU seconds a process and every process under it have used (its children's that ended
    included); None where unavailable."""
    tick = os.sysconf("SC_CLK_TCK") if hasattr(os, "sysconf") else 100
    stats: dict[int, tuple[int, float]] = {}
    try:
        if sys.platform == "darwin":
            # BSD ps -S includes exited children. TIME is minutes:seconds.hundredths.
            rows = subprocess.check_output(["ps", "-AS", "-o", "pid=,ppid=,time="], text=True)
            for row in rows.splitlines():
                child, parent, elapsed = row.split()
                minutes, seconds = elapsed.split(":")
                stats[int(child)] = (int(parent), 60 * int(minutes) + float(seconds))
            entries = []
        else:
            entries = os.listdir("/proc")
    except (OSError, subprocess.CalledProcessError):
        return None
    for e in entries:
        if not e.isdigit():
            continue
        try:
            with open(f"/proc/{e}/stat") as f:
                s = f.read()
        except OSError:
            continue
        rest = s[s.rfind(")") + 2 :].split()
        # fields after the name: state ppid ... utime(14) stime(15) cutime(16) cstime(17)
        stats[int(e)] = (int(rest[1]), sum(int(x) for x in rest[11:15]) / tick)
    if pid not in stats:
        return None
    total, todo = 0.0, [pid]
    kids: dict[int, list[int]] = {}
    for p, (pp, _) in stats.items():
        kids.setdefault(pp, []).append(p)
    while todo:
        p = todo.pop()
        total += stats[p][1]
        todo += kids.get(p, [])
    return total


@dataclass
class Run:
    prog: Program
    threads: int
    proc: subprocess.Popen
    out: object
    start: float
    cpu: float = 0.0
    moved: float = 0.0  # when its CPU last grew
    killed: str = ""


def summary(text: str) -> str:
    lines = [ln for ln in text.splitlines() if ln.startswith("test result:")]
    return lines[-1] if lines else ""


def order(progs: list[Program], times: dict[str, float]) -> list[Program]:
    """The longest first (as they last ran), so two at a time end together; those never timed
    first of all."""
    return sorted(progs, key=lambda p: -times.get(p.name, float("inf")))


def load_times(path: Path | None) -> dict[str, float]:
    try:
        return json.loads(path.read_text()) if path else {}
    except (OSError, ValueError):
        return {}


def run(progs: list[Program], b: Budget, slow: bool, env: dict[str, str], times_file: Path | None = None) -> list[str]:
    """Runs the programs, `b.jobs` at a time, the longest first; the names of those that failed."""
    stall = float(env.get("SIM_STALL_TIMEOUT") or 120)
    cap = binary_timeout(b.n, slow, env)
    beat = float(env.get("SIM_HEARTBEAT") or 30)
    every = float(env.get("SIM_SAMPLE") or 5)  # how often CPU is read
    times = load_times(times_file)
    todo = order(progs, times)
    running: list[Run] = []
    failed: list[str] = []
    def stop_on_term(_signum, _frame):
        raise SystemExit(128 + signal.SIGTERM)

    old_term = signal.signal(signal.SIGTERM, stop_on_term)
    beaten = sampled = time.time()
    try:
        while todo or running:
            while todo and len(running) < b.jobs:
                p = todo.pop(0)
                threads, rayon = b.plan(p.target)
                out = tempfile.TemporaryFile("w+", errors="replace")
                proc = subprocess.Popen([p.exe, f"--test-threads={threads}", *p.args], cwd=p.cwd, stdout=out, stderr=subprocess.STDOUT,
                                        env={**env, "RAYON_NUM_THREADS": str(rayon)}, start_new_session=True)
                now = time.time()
                running.append(Run(p, threads, proc, out, now, moved=now))
                some = f", {len(p.args) - 1} of its tests" if p.args else ""
                log(f"start {p.name} ({threads} tests at once, {rayon} rayon threads{some})")
            time.sleep(0.05 if every < 1 else 0.2)
            now = time.time()
            for r in [r for r in running if r.proc.poll() is not None]:
                running.remove(r)
                dt = now - r.start
                r.out.seek(0)
                text = r.out.read()
                r.out.close()
                if r.proc.returncode == 0 and not r.killed:
                    if not r.prog.args:
                        times[r.prog.name] = round(dt, 1)
                    log(f"ok    {r.prog.name} {dt:.1f}s  {summary(text)}")
                else:
                    print(f"\n===== {r.prog.name} ({r.prog.exe}) =====\n{text}", flush=True)
                    log(f"FAIL  {r.prog.name} {dt:.1f}s  {r.killed or summary(text) or f'exit {r.proc.returncode}'}")
                    failed.append(r.prog.name)
            if now - sampled >= every:
                sampled = now
                for r in running:
                    cpu = tree_cpu(r.proc.pid)
                    if cpu is not None and cpu - r.cpu >= 0.1:
                        r.cpu, r.moved = cpu, now
                    if r.killed:
                        continue
                    if cpu is not None and stall and now - r.moved >= stall:
                        r.killed = (f"stalled: under 0.1 s of CPU in {stall:g} s, so stopped (a test hung, or waits on something; "
                                    "libtest names a test running over 60 s above)")
                    elif cap and now - r.start >= cap:
                        r.killed = f"still running at SIM_BINARY_TIMEOUT ({cap:g} s), so stopped"
                    if r.killed:
                        try:
                            os.killpg(r.proc.pid, signal.SIGKILL)
                        except ProcessLookupError:
                            pass
            if not running:
                beaten = now
            elif now - beaten >= beat:
                beaten = now
                log("running " + ", ".join(f"{r.prog.name} {now - r.start:.0f}s (cpu {r.cpu:.0f}s)" for r in running))
    finally:
        signal.signal(signal.SIGTERM, old_term)
        for r in running:
            try:
                os.killpg(r.proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                r.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                pass
            r.out.close()
    if times_file:
        try:
            times_file.write_text(json.dumps(times, indent=0, sort_keys=True))
        except OSError:
            pass
    return failed


def main(argv: list[str]) -> int:
    flags = set(argv)
    unknown = flags - {"--quick", "--all", "--contract", "--slow"}
    if unknown or ("--slow" in flags and "--contract" in flags):
        print(__doc__, file=sys.stderr)
        return 2
    slow = "--slow" in flags
    env = dict(os.environ)
    graph = crates()
    since = env.get("SIM_TEST_SINCE", "").strip()
    if "--contract" in flags:
        s = contract(graph)
    elif slow or "--all" in flags or not since:
        s = everything(graph, "slow" if slow else "")
    else:
        s = scope(graph, git_changed(since), sim_rel())
    n = cores()
    b = budget(n, slow, env)
    log(f"scope: {s.describe()}")
    log(f"{n} cores: {b.jobs} program(s) at once")
    t0 = time.time()
    progs = build(["--features", SLOW_FEATURES] if slow else [])
    chosen = [p for p in progs if s.runs(p.crate, p.target)]
    log(f"running {len(chosen)} of {len(progs)}: {', '.join(sorted(p.name for p in chosen))}")
    times_file = Path(chosen[0].exe).parent.parent / ("sim-test-times-slow.json" if slow else "sim-test-times.json") if chosen else None
    for p in chosen:
        if p.crate == EXT and p.target == "cli":
            p.args = filters(p, s)
        elif (p.crate, p.target) in CPU_FILTERS:
            p.args = list(CPU_FILTERS[(p.crate, p.target)])
    failed = run(chosen, b, slow, env, times_file)
    if failed:
        log(f"FAILED ({time.time() - t0:.0f}s): {' '.join(failed)}")
        return 1
    log(f"passed ({time.time() - t0:.0f}s)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
