#!/usr/bin/env python3
"""The sim's CPU tests (cpu-test.sh): which test programs a change runs, and running them.

usage: cpu-test.sh [--quick] [--all] [--contract] [--slow]
  (none)      the everyday tests; with SIM_TEST_SINCE set, only those its change reaches
  --quick     the same (the public CI's name for it)
  --all       every everyday test, whatever SIM_TEST_SINCE says
  --contract  the kernel's contract: every target compiled, and the fast tests that pin what the
              kernel's measures give (what a change to the kernel alone runs)
  --slow      every test, the slow ones too (`cfg_attr(not(feature = "slow"), ignore = ...)`),
              sharing the cores as the everyday ones do; then ALONE_TESTS, one at a time

What a change runs (SIM_TEST_SINCE, the commit the change is measured from):
  - nothing here, only the kernel's (or anything else upstream): the contract;
  - a file here outside one crate (Cargo.lock, examples/, benchmarks/, docs/, this script): all;
  - crates: those crates and every crate that depends on them (read from each Cargo.toml), and
    of ink-ext's tests only those on the changed side (FEM or DYNAMICS below).

The programs are built once and run SIM_JOBS at a time, the longest ready programs first.
On large hosts the integration suites can start while Cargo finishes the last unit tests.
On up to four cores one program gets all cores. Otherwise two share them evenly, or four on
16 cores or more. A 16-core box runs five for the full everyday suite unless the caller sets
a thread count. Each gets its share of threads (rayon and lavapipe's LP_NUM_THREADS). A SOLO_TESTS
shard runs beside them from the start, lavapipe on half the cores. See Budget for how each uses its share.
TEST_THREADS, RAYON_NUM_THREADS and LP_NUM_THREADS, when set, are taken as they are.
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
from collections.abc import Iterator
from concurrent.futures import Future, ThreadPoolExecutor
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
EXT_SIDE = {"sim": FEM, "missed_beside_seen": FEM, "dynamics": DYNAMICS, "flow": FLOW}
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
    "magnetics::": FEM,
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
# Seed durations (seconds, 16 cores) for cold runs before `sim-test-times.json` exists, so the two
# longest programs start immediately instead of running behind short crates or stranding a tail.
# Unknown/new programs still default to infinity in `order()` so they run first.
DEFAULT_TIMES: dict[str, float] = {
    "ink-ext::cli": 260.0,
    "ink-ext::sim": 255.0,
    "ink-dynamics": 90.0,
    "ink-study::plug": 40.0,
    "ink-ext::missed_beside_seen": 36.0,
    "ink-fem": 8.0,
    "ink-lbm::cpu": 6.0,
    "ink-ext::dynamics": 4.0,
    "ink-topology": 2.0,
    "ink-sim": 2.0,
    "ink-effort::effort": 1.5,
    "ink-effort": 1.0,
    "ink-carried": 1.0,
    "ink-flow": 1.0,
    "ink-lbm": 1.0,
    "ink-gpu-readback": 1.0,
    "ink-study": 0.5,
    "ink-ext": 0.2,
    "ink-ext::ink": 0.2,
    "ink-ext::load_times": 0.2,
}
# Programs to split into LPT-balanced shards when running multiple jobs, so heavy tests start at
# t = 0 and no long program strands a tail on a few cores (ink-dynamics whole ran its last 70 s
# alone beside 12 idle cores, 2026-12-20).
SHARDS: dict[tuple[str, str], int] = {
    ("ink-ext", "cli"): 6,
    ("ink-ext", "sim"): 8,
    ("ink-ext", "missed_beside_seen"): 4,
    ("ink-dynamics", "ink_dynamics"): 3,
}
# Cold-run test weights (seconds, one test of four sharing four cores; the longest matching prefix
# wins), used only for LPT shard balancing; every kept test is still assigned to exactly one shard
# (zero tests skipped or duplicated). Read off a cold run of every test, 16 cores, 2026-12-20; the slow
# ones, each alone, 2026-12-27.
TEST_WEIGHTS: dict[str, float] = {
    # ink-ext::cli
    "docs::the_docs_open_with_models_that_run_and_show_what_ink_answers": 100.0,
    "dynamics::study_loads::a_studys_load_reads_the_models_reaction": 85.0,
    "dynamics::study_loads::a_motion_answers_no_better": 73.0,
    "dynamics::study_loads::": 4.5,
    "flow::a_profiled_inlet": 73.0,
    "flow::a_port_set_flush": 31.0,
    "flow::flow_labels_its_sampled": 21.0,
    "flow::": 5.0,
    "models::every_model_passes_the_model_rule": 63.0,
    "models::every_slow_model": 14.0,
    "studies::thermal::a_peak_its_step_counts": 49.0,
    "studies::thermal::a_study_loaded_from_the_model": 38.0,
    "studies::thermal::": 2.5,
    "studies::stress::a_wall_thinner_than_half_a_cell": 40.0,
    "studies::stress::a_probe_says_it_is_one_read": 36.0,
    "studies::stress::a_sharp_inside_corner_away": 24.0,
    "studies::stress::": 4.5,
    "studies::elastic::a_pinned_column": 27.0,
    "studies::elastic::": 2.5,
    "studies::loads::": 3.5,
    "topology::a_layout_says_where_its_part_buckles": 40.0,
    "benchmarks::b30_": 27.0,
    "benchmarks::b15_": 185.0,
    "benchmarks::b13_": 48.0,
    "benchmarks::b08_": 34.0,
    # ink-ext::sim
    "holds_and_lips::a_block_hold_reads_alike": 156.0,
    "holds_and_lips::a_thin_lips_face": 93.0,
    "holds_and_lips::a_holds_curved_piece": 21.0,
    "holds_and_lips::": 6.0,
    "classics::each_free_piece_keeps_its_own_modes": 142.0,
    "classics::a_free_ring_rings": 25.0,
    "classics::": 3.5,
    "clamps_and_hold_edges::a_hold_slab_within_one_sample": 127.0,
    "clamps_and_hold_edges::a_regions_faces_are_traced_whole_where_they_meet": 117.0,
    "clamps_and_hold_edges::a_pressure_on_a_clamps_face": 30.0,
    "clamps_and_hold_edges::a_contact_on_a_sloped_face": 24.0,
    "clamps_and_hold_edges::a_roller_at_a_corner": 24.0,
    "clamps_and_hold_edges::": 5.0,
    "margins_and_corners::a_laminate_s_stiff_layer": 117.0,
    "margins_and_corners::a_sharp_corner_load_passes": 100.0,
    "margins_and_corners::filleted_clamp_bracket": 44.0,
    "margins_and_corners::a_sharp_corner_no_load_passes": 26.0,
    "margins_and_corners::": 7.0,
    "buckling::a_pulled_bar_held_over_a_thin_slab": 97.0,
    "buckling::": 4.0,
    "materials::a_laminate_cell_is_bounded": 73.0,
    "materials::a_cell_not_of_one_material": 62.0,
    "materials::bonded_bars_off_every_grids_planes": 61.0,
    "materials::an_interface_a_cell_off": 26.0,
    "materials::": 5.5,
    "missed_material::a_hole_or_slit_cut_flush": 72.0,
    "missed_material::material_the_samples_miss_beside_a_face_they_see": 59.0,
    "missed_material::": 3.5,
    "hold_claims::thin_hold_slabs": 37.0,
    "hold_claims::": 4.5,
    "skins::material_past_a_seen_faces_band": 32.0,
    "skins::a_joined_skin_within_the_widest_band": 25.0,
    "skins::": 6.5,
    "load_bands::sharp_corner_hidden": 22.0,
    "load_bands::": 4.0,
    "yield_and_split_cells::": 4.5,
    "slivers::": 2.5,
    "hold_claims::a_held_claims_band_covers": 306.0,
    "gaps::many_gaps_drawn_at_random": 150.0,
    "missed_material::a_foil_the_samples_miss_tying_a_slot_is_told_whatever": 95.0,
    "missed_material::a_foil_the_samples_miss_tying_a_slot_is_told_at_every": 55.0,
    "buckling::a_thin_tube_pressed": 90.0,
    "skins::a_skin_under_a_curved_face_is_found": 55.0,
    "yield_and_split_cells::a_thin_fins_displacement": 45.0,
    "materials::no_placement_of_a_film": 40.0,
    # ink-ext::missed_beside_seen (slow; one test at a time, four solves)
    "a_layer_under_a_narrow_bar_is_told_at": 98.0,
    "a_rod_across_a_slot_is_told_at": 91.0,
    "a_tie_finer_than_the_walks_finest_readings_is_told_at": 46.0,
    "a_layer_the_sample_centres_lie_in_is_told_at": 41.0,
    "a_layer_under_a_bar_with_rounded_edges_is_told_at": 37.0,
    # ink-dynamics
    "answers::bounded_couplings::what_a_balances_masses": 36.0,
    "answers::bounded_couplings::two_stages": 21.0,
    "answers::bounded_couplings::": 6.0,
    "answers::bounded_couplings::mass_bands::": 1.5,
    "answers::bounded_couplings::stepped::": 1.0,
    "answers::couplings::planetary::": 12.0,
    "answers::couplings::frames::": 3.5,
    "answers::spin_band::": 2.5,
    "answers::bounded_drives::": 3.0,
    "answers::bounded::": 1.5,
    "answers::closed_loops::singularities::a_dead_point_refuses": 16.0,
    "answers::closed_loops::mechanisms::a_loops_claims_read": 15.0,
    "simulate::stick_tests::bands::": 3.0,
    "validation::simulate::the_masses_band_is_what": 12.0,
}
# Tests that fan out heavy child processes (the docs' flow steps a lattice on lavapipe: 230 s of CPU,
# 450 when the times below were taken). Each runs in a shard of its own beside the jobs, from the
# start, lavapipe on half the cores. lavapipe waits on its slowest thread at each step, so it does
# worse with more threads beside the jobs (cold, 16 cores, 2026-12-20; the run, warm): in a job's
# share of 4, 326 s; beside the jobs on 16 cores, 330 s (108 s warm), niced 343 s (110); on 8, 319 s
# (115). It was 372 s (119) in a job's share with lavapipe on every core.
SOLO_TESTS: set[str] = {
    "docs::the_docs_open_with_models_that_run_and_show_what_ink_answers",
}
# The slow tests that take 2 GB or more, by function, and what each takes alone (2026-12-27). A grid is solved only
# within 0.3 of the memory free as it starts, so beside others a claim's finest was refused on a 32 GB box (6.0 GB of
# 6.0, 2026-12-24): these run after the rest, one at a time on every core.
ALONE_TESTS: set[str] = {
    "a_hold_slab_claims_band_holds_its_truth_or_says_why",  # 12.6 GB
    "slow_models_pass_the_model_rule",  # 7.3 GB
    "a_peak_claim_near_its_reference_never_answers_against_it",  # 6.7 GB
    "a_peak_on_a_curve_its_cells_do_not_resolve_is_unknown_until_they_do",  # 5.5 GB
    "b21_gyroid_block_is_one_open_solid_of_sheet_stiffness",  # 3.8 GB
    "b12_truss_chords_and_midspan_match_the_pin_jointed_calc",  # 3.2 GB
    "b36_supports_match_beam_theory_and_mechanisms_are_named",  # 3.1 GB
    "a_thin_region_takes_the_whole_face_it_lies_under",  # 2.5 GB
    "a_bonded_rings_safety_factor_is_not_decided_across_its_curved_interface",  # 2.1 GB
    "b24_snap_fit_bends_by_the_hand_force_and_takes_it_to_press",  # 2.0 GB
    "the_snap_fit_passes_the_model_rule_alone",  # 2.0 GB
}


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
            # Its tests run `ink`, each a process with a pool of its own. Much of each runs on one
            # thread (reading, setting up, deciding claims), so as many as the share hold, two rayon
            # threads each: two at once of two kept the share 2.4 cores busy of 4, and the CPU set
            # took 338 s, not 360 (cold, 16 cores, 2026-12-20).
            tests = self.tests or share
            return tests, self.rayon or max(2, share // tests)
        return self.tests or max(1, share // INNER.get(target, 1)), self.rayon or share


def budget(n: int, alone: bool, env: dict[str, str], *, full_everyday: bool = False) -> Budget:
    rayon = int(env["RAYON_NUM_THREADS"]) if env.get("RAYON_NUM_THREADS") else None
    tests = int(env["TEST_THREADS"]) if env.get("TEST_THREADS") else None
    if alone:
        return Budget(1, n, rayon, tests or 1)
    default_jobs = 1 if n <= 4 else (4 if n >= 16 else 2)
    # On a 16-core box five programs started the CLI tests earlier and left fewer cores idle.
    # Peak memory grew by up to 5 GiB. Keep other hosts, smaller suites and slow runs as before.
    override = any(env.get(key) for key in ("RAYON_NUM_THREADS", "TEST_THREADS", "LP_NUM_THREADS"))
    if full_everyday and n == 16 and env.get("MW_IN_BOX") == "1" and not override:
        default_jobs = 5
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
    shard: str = ""
    est: float | None = None
    background: bool = False  # a SOLO_TESTS shard: beside the jobs

    @property
    def name(self) -> str:
        base = self.crate if self.kind == "lib" else f"{self.crate}::{self.target}"
        return f"{base}{self.shard}" if self.shard else base


def build(args: list[str], overlap: bool) -> Iterator[list[Program]]:
    """Yield at most two batches. Wait for Cargo's *non-test* ink before releasing the
    integration tests: the binary left on disk by an earlier build could be stale."""
    waiting = {("ink", False), ("cli", True), ("sim", True)} if overlap else set()
    released = 0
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
        if m.get("reason") == "compiler-artifact" and m.get("executable"):
            d = Path(m["manifest_path"]).parent
            kind = m["target"]["kind"][0]
            crate, target, test = names.get(d.resolve(), d.name), m["target"]["name"], m["profile"]["test"]
            if test:
                out.append(Program(crate, target, kind, str(d), m["executable"]))
            if waiting and crate == EXT:
                waiting.discard((target, test))
                if not waiting:
                    released = len(out)
                    log(f"{released} programs ready after {time.time() - t0:.1f}s, continuing build")
                    yield out
                    out = []
    if p.wait() != 0:
        sys.exit(f"[sim] build failed ({time.time() - t0:.0f}s)")
    log(f"built {released + len(out)} test programs in {time.time() - t0:.1f}s")
    yield out


def list_tests(p: Program) -> list[str]:
    """The tests a run of the program runs: an ignored one's weight would unbalance the shards."""
    def named(*which: str) -> list[str]:
        out = subprocess.run([p.exe, "--list", "--format", "terse", *which], cwd=p.cwd, check=True, capture_output=True, text=True).stdout
        return [ln[: -len(": test")] for ln in out.splitlines() if ln.endswith(": test")]

    ignored = set(named("--ignored"))
    return [t for t in named() if t not in ignored]


def is_alone(test: str) -> bool:
    return test.rsplit("::", 1)[-1] in ALONE_TESTS


def test_weight(test: str) -> float:
    named = [pref for pref in TEST_WEIGHTS if test.startswith(pref)]
    return TEST_WEIGHTS[max(named, key=len)] if named else 1.0


def partition_tests(tests: list[str], n_bins: int) -> list[tuple[str, float, list[str]]]:
    """Splits `tests` into disjoint LPT-balanced shards (solo heavy tests in their own shard),
    preserving every test exactly once."""
    if n_bins <= 1 or len(tests) < 2 * n_bins:
        return [("", sum(test_weight(t) for t in tests), list(tests))] if tests else []
    solo = [t for t in tests if t in SOLO_TESTS]
    rest = [t for t in tests if t not in SOLO_TESTS]
    out: list[tuple[str, float, list[str]]] = []
    for i, t in enumerate(sorted(solo)):
        tag = f"#solo{i + 1}" if len(solo) > 1 else "#docs" if t.startswith("docs::") else "#solo"
        out.append((tag, test_weight(t), [t]))
    bins_n = max(1, n_bins - len(solo))
    if rest:
        bins: list[tuple[float, list[str]]] = [(0.0, []) for _ in range(bins_n)]
        for t in sorted(rest, key=lambda x: (-test_weight(x), x)):
            w = test_weight(t)
            idx = min(range(bins_n), key=lambda i: (bins[i][0], len(bins[i][1]), i))
            bins[idx] = (bins[idx][0] + w, bins[idx][1] + [t])
        for i, (w, ts) in enumerate((b for b in bins if b[1]), 1):
            out.append((f"#{i}", w, ts))
    return out


def shard_programs(progs: list[Program], s: Scope, b: Budget, alone: list[Program] | None = None) -> list[Program]:
    """Replaces monolithic binaries in `SHARDS` with disjoint LPT-balanced shards when running
    multiple jobs. In the slow suite, collect the memory-heavy tests separately in `alone`."""
    out: list[Program] = []
    for p in progs:
        n_bins = SHARDS.get((p.crate, p.target), 1) if b.jobs >= 2 else 1
        cli = p.crate == EXT and p.target == "cli"
        if cli or n_bins > 1 or (alone is not None and p.crate == EXT):
            all_tests = list_tests(p)
            keep = [t for t in all_tests if not cli or s.keeps(t)]
            if alone is not None and p.crate == EXT:
                big = [t for t in keep if is_alone(t)]
                if big:
                    alone.append(Program(p.crate, p.target, p.kind, p.cwd, p.exe, ["--exact", *big], shard="#alone"))
                    keep = [t for t in keep if not is_alone(t)]
            if all_tests and not keep:
                continue  # --exact without names would run every test
            parts = partition_tests(keep, n_bins)
            if len(parts) > 1:
                threads, _ = b.plan(p.target)
                for tag, w, ts in parts:
                    t_par = max(1, min(len(ts), threads))
                    est = max(max(test_weight(t) for t in ts), w / t_par)
                    out.append(Program(p.crate, p.target, p.kind, p.cwd, p.exe, ["--exact", *ts], shard=tag, est=est,
                                       background=len(ts) == 1 and ts[0] in SOLO_TESTS))
                continue
            if len(keep) < len(all_tests):
                p.args = ["--exact", *keep]
        elif (p.crate, p.target) in CPU_FILTERS:
            p.args = list(CPU_FILTERS[(p.crate, p.target)])
        out.append(p)
    return out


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
    """Those beside the jobs first, then the longest (as they last ran), so two at a time end
    together; those never timed first of all."""
    return sorted(progs, key=lambda p: (not p.background, -times.get(p.name, p.est if p.est is not None else float("inf"))))


def load_times(path: Path | None) -> dict[str, float]:
    try:
        return json.loads(path.read_text()) if path else {}
    except (OSError, ValueError):
        return {}


def run(progs: list[Program], b: Budget, slow: bool, env: dict[str, str], times_file: Path | None = None,
        remaining: Future[list[Program]] | None = None) -> list[str]:
    """Runs the programs, `b.jobs` at a time, the longest first; the names of those that failed."""
    stall = float(env.get("SIM_STALL_TIMEOUT") or 120)
    cap = binary_timeout(b.n, slow, env)
    beat = float(env.get("SIM_HEARTBEAT") or 30)
    every = float(env.get("SIM_SAMPLE") or 5)  # how often CPU is read
    times = load_times(times_file)
    todo = order(progs, {**DEFAULT_TIMES, **times})
    running: list[Run] = []
    failed: list[str] = []
    def stop_on_term(_signum, _frame):
        raise SystemExit(128 + signal.SIGTERM)

    old_term = signal.signal(signal.SIGTERM, stop_on_term)
    beaten = sampled = time.time()
    try:
        while todo or running or remaining is not None:
            if remaining is not None and (remaining.done() or not (todo or running)):
                # result() also propagates a late Cargo failure, even if every early test passed.
                todo = order(todo + remaining.result(), {**DEFAULT_TIMES, **times})
                remaining = None
            while todo and (todo[0].background or sum(not r.prog.background for r in running) < b.jobs):
                p = todo.pop(0)
                threads, rayon = b.plan(p.target)
                if p.args and p.args[0] == "--exact":
                    n_exact = len(p.args) - 1
                    if 0 < n_exact < threads:
                        threads = n_exact
                        if p.target in CHILDREN and b.rayon is None:
                            share = max(1, b.n // b.jobs)
                            rayon = max(rayon, min(share, 4) if n_exact == 1 else max(1, share // threads))
                out = tempfile.TemporaryFile("w+", errors="replace")
                # lavapipe (the CPU's Vulkan, for flow) starts a thread per core in each process unless
                # told: held to the share, as rayon is (the docs' flow alone took 59 s on 16 and 484 s of
                # CPU, 128 s on 4 and 428; beside the others the CPU set took 360 s, not 372).
                lp = env.get("LP_NUM_THREADS") or str(max(1, b.n // 2) if p.background else max(1, b.n // b.jobs))
                proc = subprocess.Popen([p.exe, f"--test-threads={threads}", *p.args], cwd=p.cwd, stdout=out, stderr=subprocess.STDOUT,
                                        env={**env, "RAYON_NUM_THREADS": str(rayon), "LP_NUM_THREADS": lp}, start_new_session=True)
                now = time.time()
                running.append(Run(p, threads, proc, out, now, moved=now))
                some = f", {len(p.args) - 1} of its tests" if p.args else ""
                log(f"start {p.name} ({threads} tests at once, {rayon} rayon threads{some}{', beside the jobs' if p.background else ''})")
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
    b = budget(n, False, env, full_everyday=s.mode == "all" and not slow)
    log(f"scope: {s.describe()}")
    log(f"{n} cores: {b.jobs} program(s) at once")
    t0 = time.time()
    overlap = n >= 16 and b.jobs > 1 and s.runs(EXT, "cli") and s.runs(EXT, "sim")
    batches = build(["--features", SLOW_FEATURES] if slow else [], overlap)

    alone: list[Program] = []

    def selected(batch: list[Program]) -> list[Program]:
        chosen = [p for p in batch if s.runs(p.crate, p.target)]
        if batch:
            log(f"running {len(chosen)} of {len(batch)}: {', '.join(sorted(p.name for p in chosen))}")
        return shard_programs(chosen, s, b, alone if slow else None)

    first = next(batches)
    times_file = Path(first[0].exe).parent.parent / ("sim-test-times-slow.json" if slow else "sim-test-times.json") if first else None
    with ThreadPoolExecutor(max_workers=1) as pool:
        # Drain Cargo's pipe while running the first batch with the usual budget and watchdog.
        remaining = pool.submit(lambda: selected(next(batches, []))) if overlap else None
        failed = run(selected(first), b, slow, env, times_file, remaining)
    if slow:
        log(f"{time.time() - t0:.0f}s: now {sum(len(p.args) - 1 for p in alone)} tests, one at a time")
        failed += run(alone, budget(n, True, env), slow, env)
    if failed:
        log(f"FAILED ({time.time() - t0:.0f}s): {' '.join(failed)}")
        return 1
    log(f"passed ({time.time() - t0:.0f}s)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
