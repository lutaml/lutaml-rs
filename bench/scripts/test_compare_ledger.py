#!/usr/bin/env python3
"""Unit tests for compare_ledger.py gate logic and its CLI exit codes."""

from __future__ import annotations

import copy
import json
import pathlib
import subprocess
import sys
import tempfile
import unittest

SCRIPT_DIR = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPT_DIR))

import compare_ledger  # noqa: E402


def environment(**overrides):
    env = {
        "os": "macos",
        "arch": "aarch64",
        "family": "unix",
        "cpu_model": "Apple M1 Max",
        "cpu_count": 10,
        "rustc": "rustc 1.85.0",
        "cargo_profile": "release",
        "features": ["generator"],
        "git_revision": "abc1234",
    }
    env.update(overrides)
    return env


def workload_record(**overrides):
    record = {
        "unit": "operation",
        "group": "executor",
        "lane": "default",
        "description": "test workload",
        "iterations": 7,
        "warmup": 2,
        "wall_ns_min": 1_000_000,
        "wall_ns_median": 1_100_000,
        "wall_ns_mean": 1_100_000.0,
        "wall_ns_max": 1_200_000,
        "alloc_count": 1000,
        "alloc_bytes": 100_000,
        "peak_live_bytes": 50_000,
        "output_sha256": "sha256:abc",
    }
    record.update(overrides)
    return record


def ledger(workloads=None, env=None, iterations=7):
    return {
        "schema": compare_ledger.LEDGER_SCHEMA,
        "harness_version": "1",
        "generated_at": "2026-12-18T00:00:00Z",
        "environment": env or environment(),
        "options": {"iterations": iterations, "warmup": 2},
        "fixtures": {},
        "workloads": workloads or {"executor.expressir.hydrate": workload_record()},
    }


def budgets(workloads=None, min_iterations=7, defaults=None):
    base_defaults = {
        "wall_ratio": 1.25,
        "wall_ratio_cross_machine_multiplier": 4.0,
        "alloc_ratio": 1.05,
        "alloc_bytes_ratio": 1.05,
        "peak_ratio": 1.10,
        "require_digest": True,
    }
    if defaults:
        base_defaults.update(defaults)
    return {
        "schema": compare_ledger.BUDGETS_SCHEMA,
        "description": "test budgets",
        "min_iterations": min_iterations,
        "defaults": base_defaults,
        "workloads": workloads or {},
    }


class CompareLogicTests(unittest.TestCase):
    def evaluate(self, base, current, budget=None):
        report = compare_ledger.evaluate(base, current, budget or budgets())
        return report

    def test_passing_run_has_no_failures(self):
        report = self.evaluate(ledger(), ledger())
        self.assertTrue(report["passed"])
        self.assertEqual(report["failures"], [])
        self.assertTrue(report["environment"]["same_machine"])
        self.assertTrue(report["workloads"]["executor.expressir.hydrate"]["passed"])

    def test_wall_regression_same_machine_fails(self):
        current = ledger(
            {"executor.expressir.hydrate": workload_record(wall_ns_min=2_000_000)}
        )
        report = self.evaluate(ledger(), current)
        self.assertFalse(report["passed"])
        self.assertTrue(
            any("wall_ns" in failure for failure in report["failures"]),
            report["failures"],
        )

    def test_cross_machine_multiplier_widens_only_wall(self):
        cross_env = environment(os="linux", arch="x86_64", cpu_model="GitHub Runner")
        current = ledger(
            {"executor.expressir.hydrate": workload_record(wall_ns_min=3_000_000)},
            env=cross_env,
        )
        report = self.evaluate(ledger(), current)
        self.assertFalse(report["environment"]["same_machine"])
        self.assertTrue(report["passed"], report["failures"])

        worse = ledger(
            {"executor.expressir.hydrate": workload_record(wall_ns_min=6_000_000)},
            env=cross_env,
        )
        report = self.evaluate(ledger(), worse)
        self.assertFalse(report["passed"])

    def test_allocation_gates_are_not_widened_cross_machine(self):
        cross_env = environment(os="linux", arch="x86_64")
        current = ledger(
            {"executor.expressir.hydrate": workload_record(alloc_count=1100)},
            env=cross_env,
        )
        report = self.evaluate(ledger(), current)
        self.assertFalse(report["passed"])
        self.assertTrue(any("alloc_count" in f for f in report["failures"]))

    def test_alloc_bytes_and_peak_gates(self):
        for field, value in (("alloc_bytes", 110_000), ("peak_live_bytes", 60_000)):
            current = ledger(
                {"executor.expressir.hydrate": workload_record(**{field: value})}
            )
            report = self.evaluate(ledger(), current)
            self.assertFalse(report["passed"], field)
            self.assertTrue(
                any(field in failure for failure in report["failures"]), field
            )

    def test_digest_mismatch_fails(self):
        current = ledger(
            {
                "executor.expressir.hydrate": workload_record(
                    output_sha256="sha256:different"
                )
            }
        )
        report = self.evaluate(ledger(), current)
        self.assertFalse(report["passed"])
        self.assertTrue(any("digest" in f for f in report["failures"]))

    def test_missing_workload_fails(self):
        current = ledger({"other.workload": workload_record()})
        report = self.evaluate(ledger(), current)
        self.assertFalse(report["passed"])
        self.assertIn("other.workload", report["unbaselined_workloads"])
        self.assertTrue(
            any("missing" in f for f in report["failures"]), report["failures"]
        )

    def test_absolute_ceilings_fail(self):
        budget = budgets(
            workloads={
                "executor.expressir.hydrate": {
                    "max_wall_ns": 500_000,
                    "max_alloc_count": 500,
                    "max_peak_bytes": 10_000,
                }
            }
        )
        report = self.evaluate(ledger(), ledger(), budget)
        self.assertFalse(report["passed"])
        joined = " ".join(report["failures"])
        self.assertIn("wall_ns", joined)
        self.assertIn("alloc_count", joined)
        self.assertIn("peak_live_bytes", joined)

    def test_zero_baseline_allocation_gate(self):
        base = ledger(
            {"executor.expressir.hydrate": workload_record(alloc_count=0)}
        )
        current_zero = ledger(
            {"executor.expressir.hydrate": workload_record(alloc_count=0)}
        )
        self.assertTrue(self.evaluate(base, current_zero)["passed"])
        current_one = ledger(
            {"executor.expressir.hydrate": workload_record(alloc_count=1)}
        )
        self.assertFalse(self.evaluate(base, current_one)["passed"])

    def test_feature_set_mismatch_fails(self):
        current = ledger(env=environment(features=["generator", "xml"]))
        report = self.evaluate(ledger(), current, budgets(min_iterations=1))
        self.assertFalse(report["passed"])
        self.assertTrue(
            any("feature set" in failure for failure in report["failures"]),
            report["failures"],
        )

    def test_minimum_iterations_enforced(self):
        current = ledger(iterations=5)
        report = self.evaluate(ledger(), current)
        self.assertFalse(report["passed"])
        self.assertTrue(
            any("iterations" in failure for failure in report["failures"])
        )
        relaxed = budgets(min_iterations=1)
        self.assertTrue(self.evaluate(ledger(), current, relaxed)["passed"])

    def test_unbaselined_workload_is_reported_not_failed(self):
        current = ledger(
            {
                "executor.expressir.hydrate": workload_record(),
                "extra.workload": workload_record(),
            }
        )
        report = self.evaluate(ledger(), current)
        self.assertTrue(report["passed"])
        self.assertEqual(report["unbaselined_workloads"], ["extra.workload"])

    def test_bad_schema_raises_input_error(self):
        bad = ledger()
        bad["schema"] = "other"
        with self.assertRaises(compare_ledger.GateInputError):
            compare_ledger.evaluate(bad, ledger(), budgets())
        bad_budget = budgets()
        bad_budget["schema"] = "other"
        with self.assertRaises(compare_ledger.GateInputError):
            compare_ledger.evaluate(ledger(), ledger(), bad_budget)

    def test_missing_metric_raises_input_error(self):
        current = ledger()
        del current["workloads"]["executor.expressir.hydrate"]["wall_ns_min"]
        with self.assertRaises(compare_ledger.GateInputError):
            compare_ledger.evaluate(ledger(), current, budgets())


class CompareCliTests(unittest.TestCase):
    def write(self, directory, name, value):
        path = pathlib.Path(directory) / name
        path.write_text(json.dumps(value), encoding="utf-8")
        return path

    def run_cli(self, base, current, budget):
        with tempfile.TemporaryDirectory() as directory:
            base_path = self.write(directory, "baseline.json", base)
            current_path = self.write(directory, "current.json", current)
            budget_path = self.write(directory, "budgets.json", budget)
            return subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT_DIR / "compare_ledger.py"),
                    "--baseline",
                    str(base_path),
                    "--current",
                    str(current_path),
                    "--budgets",
                    str(budget_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )

    def test_cli_exit_codes_and_output(self):
        passing = self.run_cli(ledger(), ledger(), budgets())
        self.assertEqual(passing.returncode, 0, passing.stdout + passing.stderr)
        self.assertIn("ALL GATES PASSED", passing.stdout)

        failing_current = ledger(
            {"executor.expressir.hydrate": workload_record(alloc_count=2000)}
        )
        failing = self.run_cli(ledger(), failing_current, budgets())
        self.assertEqual(failing.returncode, 1, failing.stdout + failing.stderr)
        self.assertIn("GATES FAILED", failing.stdout)

        invalid = copy.deepcopy(ledger())
        invalid["schema"] = "wrong"
        bad = self.run_cli(invalid, ledger(), budgets())
        self.assertEqual(bad.returncode, 2)
        self.assertIn("schema", bad.stderr)

    def test_cli_json_and_out_file(self):
        with tempfile.TemporaryDirectory() as directory:
            base_path = self.write(directory, "baseline.json", ledger())
            current_path = self.write(directory, "current.json", ledger())
            budget_path = self.write(directory, "budgets.json", budgets())
            out_path = pathlib.Path(directory) / "report.json"
            result = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPT_DIR / "compare_ledger.py"),
                    "--baseline",
                    str(base_path),
                    "--current",
                    str(current_path),
                    "--budgets",
                    str(budget_path),
                    "--format",
                    "json",
                    "--out",
                    str(out_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            stdout_report = json.loads(result.stdout)
            file_report = json.loads(out_path.read_text(encoding="utf-8"))
            self.assertEqual(stdout_report, file_report)
            self.assertTrue(file_report["passed"])


if __name__ == "__main__":
    unittest.main()
