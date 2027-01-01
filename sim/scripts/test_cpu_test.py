"""cpu_test.py's choices: what a change runs, the threads each program takes, and a run's ends
(passed, failed, stalled, over its time). python3 scripts/test_cpu_test.py"""
import contextlib
import io
import json
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).parent))
import cpu_test as c  # noqa: E402

# The workspace as it stands: read from it, so the tests follow it.
GRAPH = c.crates()


def scoped(*paths):
    return c.scope(GRAPH, list(paths), "ws/sim")


def programs(s, targets=(("ink-ext", "cli"), ("ink-ext", "sim"), ("ink-ext", "missed_beside_seen"), ("ink-ext", "dynamics"), ("ink-ext", "flow"), ("ink-ext", "ink-ext"))):
    """The programs a scope runs, of every crate's lib and ink-ext's tests."""
    run = {crate for crate in GRAPH if crate != c.EXT and s.runs(crate, crate.replace("-", "_"))}
    return run | {f"{crate}::{t}" for crate, t in targets if s.runs(crate, t)}


class Graph(unittest.TestCase):
    def test_read_from_each_manifest(self):
        self.assertEqual(GRAPH["ink-sim"], {"ink-fem"})
        self.assertEqual(GRAPH["ink-dynamics"], {"ink-carried"})
        self.assertEqual(GRAPH["ink-flow"], {"ink-lbm"})
        self.assertEqual(GRAPH["ink-lbm"], {"ink-gpu-readback"})
        self.assertGreaterEqual(GRAPH["ink-ext"], {"ink-sim", "ink-dynamics", "ink-effort", "ink-study", "ink-topology", "ink-flow"})

    def test_a_new_crate_and_its_dev_dependency_are_read(self):
        with tempfile.TemporaryDirectory() as d:
            for name, deps in [("ink-a", ""), ("ink-b", '[dev-dependencies]\nink-a = { path = "../ink-a" }\nserde = "1"\n'),
                               ("ink-c", '[dependencies]\nink-b = { path = "../ink-b" }\nk = { path = "../../kernel/k" }\n')]:
                (Path(d) / name).mkdir()
                (Path(d) / name / "Cargo.toml").write_text(f'[package]\nname = "{name}"\n{deps}')
            g = c.crates(Path(d))
            self.assertEqual(g, {"ink-a": set(), "ink-b": {"ink-a"}, "ink-c": {"ink-b"}})
            self.assertEqual(c.dependents(g, {"ink-a"}), {"ink-a", "ink-b", "ink-c"})
            self.assertEqual(c.dependents(g, {"ink-c"}), {"ink-c"})

    def test_each_crates_folder_is_its_name(self):
        # scope() reads a changed file's crate from its folder.
        for m in c.SIM.glob("*/Cargo.toml"):
            self.assertEqual(c.tomllib.loads(m.read_text())["package"]["name"], m.parent.name)

    def test_every_crate_is_on_a_side_but_the_distribution(self):
        # A crate on no side runs all of ink-ext's: safe, but slow. Name a new one here.
        self.assertEqual(set(GRAPH) - c.FEM - c.DYNAMICS - c.FLOW, {c.EXT})


class Scope(unittest.TestCase):
    def test_a_kernel_change_alone_runs_the_contract(self):
        s = scoped("ws/kernel/crates/ink-core/src/lib.rs", "ws/.cargo/config.toml")
        self.assertEqual(s.mode, "contract")
        run = programs(s)
        self.assertIn("ink-ext::cli", run)
        self.assertIn("ink-ext::dynamics", run)
        self.assertGreaterEqual(run, {"ink-fem", "ink-sim", "ink-carried", "ink-topology", "ink-effort", "ink-dynamics"})
        self.assertNotIn("ink-study", run)
        self.assertNotIn("ink-ext::sim", run)
        self.assertNotIn("ink-ext::missed_beside_seen", run)
        self.assertTrue(s.keeps("require::a_claim") and s.keeps("models::x") and s.keeps("receipt::x"))
        self.assertFalse(s.keeps("studies::thermal::x") or s.keeps("dynamics::study_loads::x") or s.keeps("every_standard_model"))

    def test_writing_alone_changes_nothing_here(self):
        with patch.object(c, "WRITING", ["notes.md"]):
            self.assertEqual(scoped("ws/sim/notes.md", "ws/kernel/x.rs").mode, "contract")

    def test_a_fem_change_runs_its_dependents_and_ink_exts_fem_side(self):
        s = scoped("ws/sim/ink-fem/src/lib.rs")
        self.assertEqual(s.crates, {"ink-fem", "ink-sim", "ink-study", "ink-topology", "ink-ext"})
        run = programs(s)
        self.assertGreaterEqual(run, {"ink-ext::sim", "ink-ext::missed_beside_seen", "ink-ext::cli"})
        self.assertFalse(run & {"ink-ext::dynamics", "ink-dynamics", "ink-effort", "ink-carried"})
        self.assertTrue(s.keeps("studies::stress::x") and s.keeps("models::x") and s.keeps("require::x") and s.keeps("top_level_test"))
        self.assertTrue(s.keeps("dynamics::study_loads::x") and s.keeps("studies::thermal::x"), "a study a motion loads is either side's")
        self.assertFalse(s.keeps("dynamics::effort::x"))

    def test_a_dynamics_change_runs_ink_exts_dynamics_side(self):
        s = scoped("ws/sim/ink-dynamics/src/answers/couplings.rs")
        self.assertEqual(s.crates, {"ink-dynamics", "ink-effort", "ink-ext"})
        run = programs(s)
        self.assertIn("ink-ext::dynamics", run)
        self.assertFalse(run & {"ink-ext::sim", "ink-ext::missed_beside_seen", "ink-fem", "ink-sim", "ink-study", "ink-lbm", "ink-flow"})
        self.assertTrue(s.keeps("dynamics::x") and s.keeps("models::x") and s.keeps("require::x"))
        self.assertTrue(s.keeps("dynamics::study_loads::x") and s.keeps("studies::thermal::x"))
        self.assertFalse(s.keeps("studies::stress::x") or s.keeps("topology::x") or s.keeps("receipt::x") or s.keeps("flow::x"))

    def test_a_flow_change_runs_ink_exts_flow_side_and_skips_gpu_only_targets(self):
        s = scoped("ws/sim/ink-lbm/src/gpu.rs")
        self.assertEqual(s.crates, {"ink-lbm", "ink-flow", "ink-ext"})
        run = programs(s)
        self.assertGreaterEqual(run, {"ink-lbm", "ink-flow", "ink-ext::cli"})
        self.assertNotIn("ink-ext::flow", run, "ink-ext::flow is GPU-only (gpu-test.sh)")
        self.assertFalse(run & {"ink-ext::sim", "ink-ext::dynamics", "ink-fem", "ink-dynamics"})
        self.assertTrue(s.keeps("flow::x") and s.keeps("units::x") and s.keeps("models::x"))
        self.assertFalse(s.keeps("studies::stress::x") or s.keeps("dynamics::effort::x"))

    def test_both_sides_changed_run_both(self):
        s = scoped("ws/sim/ink-fem/a.rs", "ws/sim/ink-carried/b.rs")
        self.assertIn("ink-ext::sim", programs(s))
        self.assertIn("ink-ext::dynamics", programs(s))
        self.assertTrue(s.keeps("dynamics::x") and s.keeps("studies::x"))

    def test_ink_ext_itself_runs_all_of_it(self):
        s = scoped("ws/sim/ink-ext/tests/cli/studies/thermal.rs")
        self.assertEqual(s.crates, {"ink-ext"})
        self.assertGreaterEqual(programs(s), {"ink-ext::sim", "ink-ext::dynamics", "ink-ext::cli", "ink-ext::missed_beside_seen"})
        self.assertTrue(s.keeps("dynamics::x") and s.keeps("studies::x"))

    def test_a_file_no_one_crate_holds_runs_everything(self):
        for p in ["ws/sim/Cargo.lock", "ws/sim/Cargo.toml", "ws/sim/cpu-test.sh", "ws/sim/examples/shelf.ink", "ws/sim/docs/SIM.md",
                  "ws/sim/benchmarks/standard/x.ink", "ws/sim/config.toml", "ws/sim/scripts/cpu_test.py", "ws/sim/README.md"]:
            s = scoped(p, "ws/sim/ink-fem/a.rs")
            self.assertEqual(s.mode, "all", p)
            self.assertEqual(s.crates, set(GRAPH))

    def test_a_crate_and_the_kernel_run_both_the_crates_and_the_contract(self):
        s = scoped("ws/sim/ink-fem/src/lib.rs", "ws/kernel/crates/ink-core/src/lib.rs")
        self.assertEqual(s.mode, "crates+contract")
        run = programs(s)
        self.assertGreaterEqual(run, {"ink-ext::sim", "ink-ext::dynamics", "ink-dynamics", "ink-study"})
        self.assertTrue(s.keeps("studies::x") and s.keeps("models::x"))
        self.assertFalse(s.keeps("dynamics::effort::x"), "the contract keeps no dynamics:: cli test")

    def test_the_public_layout_too(self):
        self.assertEqual(c.scope(GRAPH, ["sim/ink-fem/src/lib.rs"], "sim").crates, {"ink-fem", "ink-sim", "ink-study", "ink-topology", "ink-ext"})
        self.assertEqual(c.scope(GRAPH, ["kernel/x.rs"], "sim").mode, "contract")

    def test_everything_runs_everything(self):
        s = c.everything(GRAPH)
        self.assertEqual(programs(s), programs(scoped("ws/sim/Cargo.lock")))
        self.assertTrue(s.keeps("dynamics::x") and s.keeps("studies::x") and s.keeps("anything"))

    def test_slow_and_contract_together_are_refused(self):
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(c.main(["--slow", "--contract"]), 2)


class Threads(unittest.TestCase):
    def test_each_program_takes_its_share_of_the_cores(self):
        b = c.budget(16, False, {})
        self.assertEqual(b.jobs, 4)
        self.assertEqual(b.plan("ink_dynamics"), (4, 4), "4 tests at once, a pool of 4 for them all")
        self.assertEqual(b.plan("missed_beside_seen"), (1, 4), "each test starts 4 threads of its own")
        self.assertEqual(b.plan("cli"), (4, 2), "each test's ink a pool of its own, as many as the share")
        b8 = c.budget(8, False, {})
        self.assertEqual(b8.jobs, 2)
        self.assertEqual(b8.plan("ink_dynamics"), (4, 4))
        self.assertEqual(b8.plan("cli"), (4, 2))
        for n in (1, 2, 3, 4, 8, 16, 32):
            for target in ("sim", "cli", "missed_beside_seen"):
                tests, rayon = c.budget(n, False, {}).plan(target)
                self.assertGreaterEqual(min(tests, rayon), 1)

    def test_five_programs_only_for_the_full_everyday_suite_on_a_sixteen_core_box(self):
        box = {"MW_IN_BOX": "1"}
        b = c.budget(16, False, box, full_everyday=True)
        self.assertEqual((b.jobs, b.plan("sim"), b.plan("cli")), (5, (3, 3), (3, 2)))
        self.assertEqual(c.budget(16, False, box).jobs, 4)
        self.assertEqual(c.budget(32, False, box, full_everyday=True).jobs, 4)
        self.assertEqual(c.budget(16, False, {}, full_everyday=True).jobs, 4)
        for name in ("TEST_THREADS", "RAYON_NUM_THREADS", "LP_NUM_THREADS"):
            self.assertEqual(c.budget(16, False, {**box, name: "2"}, full_everyday=True).jobs, 4)
        self.assertEqual(c.budget(16, False, {**box, "RAYON_NUM_THREADS": "0"}, full_everyday=True).jobs, 4)
        self.assertEqual(c.budget(16, False, {**box, "SIM_JOBS": "2"}, full_everyday=True).jobs, 2)

    def test_four_cores_go_to_one_program(self):
        b = c.budget(4, False, {})
        self.assertEqual(b.jobs, 1)
        self.assertEqual(b.plan("sim"), (4, 4))
        self.assertEqual(b.plan("cli"), (4, 2))
        self.assertEqual(b.plan("missed_beside_seen"), (1, 4))
        self.assertEqual(c.budget(4, False, {"SIM_JOBS": "2"}).plan("sim"), (2, 2))

    def test_binary_timeout_scales_below_sixteen_cores(self):
        for n, seconds in [(4, 7200), (8, 3600), (16, 1800), (32, 1800)]:
            self.assertEqual(c.binary_timeout(n, False, {}), seconds)
        for seconds in (0, 45):
            self.assertEqual(c.binary_timeout(4, False, {"SIM_BINARY_TIMEOUT": str(seconds)}), seconds)
        self.assertEqual(c.binary_timeout(4, True, {"SIM_BINARY_TIMEOUT": "45"}), 0)

    def test_what_the_caller_says_holds(self):
        b = c.budget(16, False, {"TEST_THREADS": "3", "RAYON_NUM_THREADS": "5", "SIM_JOBS": "1"})
        self.assertEqual((b.jobs, b.plan("sim"), b.plan("cli")), (1, (3, 5), (3, 5)))

    def test_the_slow_set_runs_one_test_at_a_time(self):
        b = c.budget(16, True, {})
        self.assertEqual((b.jobs, b.plan("sim")), (1, (1, 16)))


def program(dir, name, body):
    exe = Path(dir) / name
    exe.write_text(f"#!/bin/sh\n{body}\n")
    exe.chmod(exe.stat().st_mode | stat.S_IEXEC)
    return c.Program("ink-x", name, "test", dir, str(exe))


class Running(unittest.TestCase):
    ENV = {"SIM_STALL_TIMEOUT": "0.4", "SIM_SAMPLE": "0.1", "SIM_HEARTBEAT": "100", "PATH": os.environ["PATH"]}

    def test_overlap_waits_for_the_cli_binary_and_runs_each_batch_once(self):
        def artifact(name, test=True):
            return json.dumps({"reason": "compiler-artifact", "manifest_path": str(c.SIM / "ink-ext/Cargo.toml"),
                               "target": {"name": name, "kind": ["test" if test else "bin"]},
                               "profile": {"test": test}, "executable": name})

        with patch.object(c.subprocess, "Popen") as cargo, contextlib.redirect_stdout(io.StringIO()):
            cargo.return_value.stdout = [artifact("cli"), artifact("ink"), artifact("sim"), artifact("dynamics"),
                                         artifact("ink", False), artifact("missed_beside_seen")]
            cargo.return_value.wait.return_value = 0
            batches = list(c.build([], overlap=True))
            self.assertEqual([[p.target for p in batch] for batch in batches], [["cli", "ink", "sim", "dynamics"], ["missed_beside_seen"]])

        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()):
            early = program(d, "early", "echo early >> seen")
            late = program(d, "late", "echo late >> seen; exit 101")
            late.shard = "#2"
            remaining = c.Future()
            remaining.set_result([late])
            failed = c.run([early], c.Budget(2, 16), False, self.ENV, remaining=remaining)
            self.assertEqual(failed, ["ink-x::late#2"])
            self.assertCountEqual((Path(d) / "seen").read_text().splitlines(), ["early", "late"])

    def test_a_late_build_failure_cannot_pass(self):
        remaining = c.Future()
        remaining.set_exception(SystemExit("build failed"))
        with self.assertRaisesRegex(SystemExit, "build failed"):
            c.run([], c.Budget(4, 16), False, self.ENV, remaining=remaining)

    def test_passes_failures_stalls_and_overruns_are_told(self):
        with tempfile.TemporaryDirectory() as d:
            progs = [
                program(d, "passes", 'echo "test result: ok. 1 passed"'),
                program(d, "fails", 'echo "test result: FAILED. 1 failed"; exit 101'),
                program(d, "hangs", "sleep 600"),
            ]
            with contextlib.redirect_stdout(io.StringIO()) as said:
                failed = c.run(progs, c.Budget(4, 4), False, self.ENV, Path(d) / "times.json")
            self.assertIn("stalled", said.getvalue())
            self.assertEqual(sorted(failed), ["ink-x::fails", "ink-x::hangs"])
            # On its own, with no stall limit in reach: a crowded machine may give it too little CPU to look busy.
            with contextlib.redirect_stdout(io.StringIO()) as said:
                failed = c.run([program(d, "spins", "while :; do :; done")], c.Budget(4, 4), False,
                               {**self.ENV, "SIM_STALL_TIMEOUT": "600", "SIM_BINARY_TIMEOUT": "1"}, Path(d) / "times.json")
            self.assertIn("SIM_BINARY_TIMEOUT", said.getvalue())
            self.assertEqual(failed, ["ink-x::spins"])
            self.assertEqual(set(c.load_times(Path(d) / "times.json")), {"ink-x::passes"})

    def test_the_longest_runs_first_and_the_new_before_it(self):
        ps = [c.Program("a", n, "test", ".", n) for n in ("short", "long", "new")]
        self.assertEqual([p.target for p in c.order(ps, {"a::short": 1, "a::long": 9})], ["new", "long", "short"])

    def test_cold_runs_order_known_workspace_binaries_longest_first(self):
        ps = [
            c.Program("ink-study", "plug", "test", ".", "plug"),
            c.Program("ink-dynamics", "ink_dynamics", "lib", ".", "dyn"),
            c.Program("ink-ext", "sim", "test", ".", "sim"),
            c.Program("ink-ext", "cli", "test", ".", "cli"),
        ]
        self.assertEqual([p.name for p in c.order(ps, c.DEFAULT_TIMES)], ["ink-ext::cli", "ink-ext::sim", "ink-dynamics", "ink-study::plug"])

    def test_a_process_trees_cpu_counts_its_children(self):
        self.assertGreater(c.tree_cpu(os.getpid()), 0)

    def test_macos_cpu_adds_live_descendants_only(self):
        rows = "12 1 1:02.50\n13 12 0:03.25\n14 13 0:01.00\n15 1 0:10.00\n"
        with patch.object(sys, "platform", "darwin"), patch.object(c.subprocess, "check_output", return_value=rows):
            self.assertEqual(c.tree_cpu(12), 66.75)
            self.assertIsNone(c.tree_cpu(99))

    def test_filtered_runs_do_not_overwrite_full_times(self):
        with tempfile.TemporaryDirectory() as d:
            p = program(d, "filtered", 'echo "test result: ok. 1 passed"')
            p.args = ["--exact", "one_test"]
            tf = Path(d) / "times.json"
            tf.write_text('{"ink-x::filtered": 99.0}')
            with contextlib.redirect_stdout(io.StringIO()):
                failed = c.run([p], c.Budget(1, 2), False, self.ENV, tf)
            self.assertEqual(failed, [])
            self.assertEqual(c.load_times(tf), {"ink-x::filtered": 99.0})


class Sharding(unittest.TestCase):
    def test_empty_selection_does_not_run_the_whole_cli(self):
        # libtest treats --exact with no names as "run everything".
        with patch.object(c, "list_tests", return_value=["dynamics::only"]):
            for jobs in (1, 4):
                cli = c.Program("ink-ext", "cli", "test", ".", "/fake/cli")
                self.assertEqual(c.shard_programs([cli], c.contract(GRAPH), c.Budget(jobs, 16)), [])

    def test_partition_tests_is_disjoint_complete_and_isolates_solo_docs(self):
        docs = "docs::the_docs_open_with_models_that_run_and_show_what_ink_answers"
        tests = [
            docs,
            "dynamics::study_loads::a",
            "dynamics::study_loads::b",
            "models::every_model_passes_the_model_rule",
            "flow::a_profiled_inlet",
            *[f"studies::stress::t{i}" for i in range(15)],
        ]
        parts = c.partition_tests(tests, 4)
        self.assertEqual(len(parts), 4)
        self.assertEqual(parts[0][0], "#docs")
        self.assertEqual(parts[0][2], [docs])
        seen = [t for _, _, ts in parts for t in ts]
        self.assertEqual(len(seen), len(tests))
        self.assertEqual(set(seen), set(tests))

    def test_shard_programs_preserves_scope_and_orders_docs_first(self):
        docs = "docs::the_docs_open_with_models_that_run_and_show_what_ink_answers"
        cli_tests = [
            docs,
            "dynamics::effort::only_dyn",
            "models::every_model_passes_the_model_rule",
            *[f"studies::stress::t{i}" for i in range(12)],
        ]
        sim_tests = [
            "buckling::a_pulled_bar_held_over_a_thin_slab",
            "clamps_and_hold_edges::a_hold_slab_within_one_sample",
            *[f"basic::t{i}" for i in range(14)],
        ]
        cli = c.Program("ink-ext", "cli", "test", ".", "/fake/cli")
        sim = c.Program("ink-ext", "sim", "test", ".", "/fake/sim")
        dyn = c.Program("ink-dynamics", "ink_dynamics", "lib", ".", "/fake/dyn")

        dyn_tests = [f"answers::t{i}" for i in range(9)]

        def fake_list(p):
            return {"cli": cli_tests, "sim": sim_tests}.get(p.target, dyn_tests)

        s_fem = scoped("ws/sim/ink-fem/src/lib.rs")
        b = c.Budget(4, 16)
        with patch.object(c, "list_tests", side_effect=fake_list):
            sharded = c.shard_programs([cli, sim, dyn], s_fem, b)
            unsharded_slow = c.shard_programs([cli, sim, dyn], s_fem, c.Budget(1, 16), alone=[])

        cli_shards = [p for p in sharded if p.target == "cli"]
        sim_shards = [p for p in sharded if p.target == "sim"]
        dyn_shards = [p for p in sharded if p.crate == "ink-dynamics"]
        self.assertEqual(len(cli_shards), 6)
        self.assertEqual(len(sim_shards), 8)
        self.assertEqual(len(dyn_shards), 3)
        self.assertEqual(sorted(t for p in dyn_shards for t in p.args[1:]), sorted(dyn_tests))
        cli_kept = [t for p in cli_shards for t in p.args[1:]]
        self.assertEqual(set(cli_kept), {t for t in cli_tests if s_fem.keeps(t)})
        self.assertNotIn("dynamics::effort::only_dyn", cli_kept)
        sim_kept = [t for p in sim_shards for t in p.args[1:]]
        self.assertEqual(set(sim_kept), set(sim_tests))
        ordered = c.order(sharded, c.DEFAULT_TIMES)
        self.assertEqual(ordered[0].name, "ink-ext::cli#docs")
        self.assertEqual([p.name for p in sharded if p.background], ["ink-ext::cli#docs"])
        self.assertEqual(ordered[1].name, "ink-ext::sim#1")
        self.assertEqual(len(unsharded_slow), 3)
        self.assertTrue(all(not p.shard for p in unsharded_slow))

    def test_slow_runs_big_tests_separately_without_losing_or_duplicating_any(self):
        big = "materials::a_peak_on_a_curve_its_cells_do_not_resolve_is_unknown_until_they_do"
        names = "".join(f"x::t{i}: test\\n" for i in range(20))
        body = f"""case "$*" in *--ignored) printf 'x::wrong: test\\n';; *) printf '{names}x::wrong: test\\n{big}: test\\n';; esac"""
        want = [f"x::t{i}" for i in range(20)]
        with tempfile.TemporaryDirectory() as d:
            for jobs in (1, 4):
                sim = program(d, "sim", body)
                sim.crate = "ink-ext"
                alone = []
                got = c.shard_programs([sim], c.everything(GRAPH), c.Budget(jobs, 16), alone)
                self.assertEqual([p.args for p in alone], [["--exact", big]])
                self.assertCountEqual([t for p in got for t in p.args[1:]], want)
            self.assertEqual(c.list_tests(sim), [*want, big])

    def test_every_big_test_is_one(self):
        code = "".join(f.read_text() for f in (c.SIM / "ink-ext/tests").rglob("*.rs"))
        self.assertEqual([t for t in c.ALONE_TESTS if f"fn {t}(" not in code], [])

    def test_a_background_shard_runs_beside_the_jobs_on_half_the_cores(self):
        with tempfile.TemporaryDirectory() as d:
            seen = Path(d) / "seen"
            bg = program(d, "bg", f'echo "bg $LP_NUM_THREADS" >> {seen}; sleep 0.3; echo "bg end" >> {seen}')
            bg.shard, bg.background = "#docs", True
            fg = program(d, "fg", f'sleep 0.1; echo "fg $LP_NUM_THREADS" >> {seen}')
            with contextlib.redirect_stdout(io.StringIO()):
                failed = c.run([fg, bg], c.Budget(1, 16), False, Running.ENV)
            self.assertEqual(failed, [])
            self.assertEqual(seen.read_text().splitlines(), ["bg 8", "fg 16", "bg end"],
                             "the background shard first, lavapipe on half the cores, and the one job beside it")

    def test_solo_cli_shard_caps_threads_and_bumps_rayon(self):
        with tempfile.TemporaryDirectory() as d:
            out_file = Path(d) / "seen.txt"
            p = program(d, "cli", f'echo "$@|RAYON=$RAYON_NUM_THREADS|LP=$LP_NUM_THREADS" > {out_file}; echo "test result: ok. 1 passed"')
            p.crate, p.target, p.shard = "ink-ext", "cli", "#docs"
            p.args = ["--exact", "docs::the_docs_open_with_models_that_run_and_show_what_ink_answers"]
            with contextlib.redirect_stdout(io.StringIO()):
                failed = c.run([p], c.Budget(4, 16), False, Running.ENV, Path(d) / "times.json")
            self.assertEqual(failed, [])
            seen = out_file.read_text().strip()
            self.assertIn("--test-threads=1", seen)
            self.assertIn("RAYON=4", seen)
            self.assertIn("LP=4", seen, "lavapipe held to the program's share of the cores")


if __name__ == "__main__":
    unittest.main()
