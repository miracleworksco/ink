"""cpu_test.py's choices: what a change runs, the threads each program takes, and a run's ends
(passed, failed, stalled, over its time). python3 scripts/test_cpu_test.py"""
import contextlib
import io
import os
import stat
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).parent))
import cpu_test as c  # noqa: E402

# The workspace as it stands: read from it, so the tests follow it.
GRAPH = c.crates()


def scoped(*paths):
    return c.scope(GRAPH, list(paths), "ws/sim")


def programs(s, targets=(("ink-ext", "cli"), ("ink-ext", "sim"), ("ink-ext", "missed_beside_seen"), ("ink-ext", "topology"), ("ink-ext", "dynamics"), ("ink-ext", "flow"), ("ink-ext", "ink-ext"))):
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
        self.assertGreaterEqual(run, {"ink-ext::sim", "ink-ext::missed_beside_seen", "ink-ext::topology", "ink-ext::cli"})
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
        self.assertEqual(b.jobs, 2)
        self.assertEqual(b.plan("ink_dynamics"), (8, 8), "8 tests at once, a pool of 8 for them all")
        self.assertEqual(b.plan("missed_beside_seen"), (2, 8), "each test starts 4 threads of its own")
        self.assertEqual(b.plan("cli"), (4, 2), "each test's ink a pool of its own")
        for n in (1, 2, 3, 4, 16, 32):
            for target in ("sim", "cli", "missed_beside_seen"):
                tests, rayon = c.budget(n, False, {}).plan(target)
                self.assertGreaterEqual(min(tests, rayon), 1)

    def test_four_cores_go_to_one_program(self):
        b = c.budget(4, False, {})
        self.assertEqual(b.jobs, 1)
        self.assertEqual(b.plan("sim"), (4, 4))
        self.assertEqual(b.plan("cli"), (2, 2))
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

    def test_the_slow_set_runs_alone_two_tests_at_a_time(self):
        b = c.budget(16, True, {})
        self.assertEqual((b.jobs, b.plan("sim")), (1, (2, 16)))


def program(dir, name, body):
    exe = Path(dir) / name
    exe.write_text(f"#!/bin/sh\n{body}\n")
    exe.chmod(exe.stat().st_mode | stat.S_IEXEC)
    return c.Program("ink-x", name, "test", dir, str(exe))


class Running(unittest.TestCase):
    ENV = {"SIM_STALL_TIMEOUT": "0.4", "SIM_SAMPLE": "0.1", "SIM_HEARTBEAT": "100", "PATH": os.environ["PATH"]}

    def test_passes_failures_stalls_and_overruns_are_told(self):
        with tempfile.TemporaryDirectory() as d:
            progs = [
                program(d, "passes", 'echo "test result: ok. 1 passed"'),
                program(d, "fails", 'echo "test result: FAILED. 1 failed"; exit 101'),
                program(d, "hangs", "sleep 30"),
                program(d, "spins", 'while :; do :; done'),
            ]
            t0 = time.time()
            with contextlib.redirect_stdout(io.StringIO()) as said:
                failed = c.run(progs, c.Budget(4, 4), False, {**self.ENV, "SIM_BINARY_TIMEOUT": "1"}, Path(d) / "times.json")
            self.assertLess(time.time() - t0, 5)
            self.assertIn("stalled", said.getvalue())
            self.assertIn("SIM_BINARY_TIMEOUT", said.getvalue())
            self.assertEqual(sorted(failed), ["ink-x::fails", "ink-x::hangs", "ink-x::spins"])
            self.assertEqual(set(c.load_times(Path(d) / "times.json")), {"ink-x::passes"})

    def test_the_longest_runs_first_and_the_new_before_it(self):
        ps = [c.Program("a", n, "test", ".", n) for n in ("short", "long", "new")]
        self.assertEqual([p.target for p in c.order(ps, {"a::short": 1, "a::long": 9})], ["new", "long", "short"])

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


if __name__ == "__main__":
    unittest.main()
