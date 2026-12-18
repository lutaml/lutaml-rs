#!/usr/bin/env python3
"""Compare a perf-ledger run against the committed baseline and budgets.

Three gate layers, matching the repository's #834 conventions:
  1. Deterministic allocation gates: alloc count, alloc bytes, peak live bytes.
  2. Wall-time ratio gates over min-of-N samples; a cross-machine/machine
     multiplier widens the wall ratio when the environment signature differs
     (the baseline is recorded on the owner's machine, CI runs elsewhere).
  3. Absolute ceilings from budgets.json as a catastrophe safety net.
  4. Output digest equality catches a silent workload behavior change.

Exit codes: 0 all gates pass, 1 a gate failed, 2 invalid input or arguments.
The script never writes the baseline; ledger refresh is an owner-reviewed PR.
"""

from __future__ import annotations

import argparse
import json
import pathlib
import sys
from typing import Any

LEDGER_SCHEMA = "lutaml-rs-perf-ledger-v1"
BUDGETS_SCHEMA = "lutaml-rs-perf-budgets-v1"

DEFAULT_BUDGETS = {
    "wall_ratio": 1.25,
    "wall_ratio_cross_machine_multiplier": 4.0,
    "alloc_ratio": 1.05,
    "alloc_bytes_ratio": 1.05,
    "peak_ratio": 1.10,
    "require_digest": True,
}

SIGNATURE_FIELDS = ("os", "arch", "cpu_model", "cargo_profile", "rustc")


class GateInputError(ValueError):
    """Raised when a ledger or budget file is malformed."""


def load_json(path: pathlib.Path) -> dict[str, Any]:
    try:
        raw = path.read_text(encoding="utf-8")
    except OSError as error:
        raise GateInputError(f"cannot read {path}: {error}") from error
    try:
        value = json.loads(raw)
    except json.JSONDecodeError as error:
        raise GateInputError(f"invalid JSON in {path}: {error}") from error
    if not isinstance(value, dict):
        raise GateInputError(f"{path}: top-level JSON value must be an object")
    return value


def validate_ledger(ledger: dict[str, Any], label: str) -> None:
    if ledger.get("schema") != LEDGER_SCHEMA:
        raise GateInputError(
            f"{label}: schema must be {LEDGER_SCHEMA!r}, got {ledger.get('schema')!r}"
        )
    workloads = ledger.get("workloads")
    if not isinstance(workloads, dict) or not workloads:
        raise GateInputError(f"{label}: workloads must be a non-empty object")
    environment = ledger.get("environment")
    if not isinstance(environment, dict):
        raise GateInputError(f"{label}: environment must be an object")
    for field in SIGNATURE_FIELDS:
        if not isinstance(environment.get(field), str) or not environment[field]:
            raise GateInputError(f"{label}: environment.{field} must be a non-empty string")
    features = environment.get("features")
    if not isinstance(features, list) or not all(isinstance(item, str) for item in features):
        raise GateInputError(f"{label}: environment.features must be a list of strings")
    for name, record in workloads.items():
        if not isinstance(record, dict):
            raise GateInputError(f"{label}: workload {name!r} must be an object")
        for metric in (
            "wall_ns_min",
            "alloc_count",
            "alloc_bytes",
            "peak_live_bytes",
        ):
            value = record.get(metric)
            if not isinstance(value, int) or isinstance(value, bool) or value < 0:
                raise GateInputError(
                    f"{label}: workload {name!r}.{metric} must be a non-negative integer"
                )
        if not isinstance(record.get("output_sha256"), str) or not record["output_sha256"]:
            raise GateInputError(f"{label}: workload {name!r}.output_sha256 is missing")


def validate_budgets(budgets: dict[str, Any]) -> None:
    if budgets.get("schema") != BUDGETS_SCHEMA:
        raise GateInputError(
            f"budgets: schema must be {BUDGETS_SCHEMA!r}, got {budgets.get('schema')!r}"
        )
    defaults = budgets.get("defaults")
    if not isinstance(defaults, dict):
        raise GateInputError("budgets: defaults must be an object")
    _merged_defaults(budgets)
    workloads = budgets.get("workloads", {})
    if not isinstance(workloads, dict):
        raise GateInputError("budgets: workloads must be an object")
    for name, entry in workloads.items():
        if not isinstance(entry, dict):
            raise GateInputError(f"budgets: workload {name!r} must be an object")


def _merged_defaults(budgets: dict[str, Any], override: dict[str, Any] | None = None) -> dict[str, Any]:
    defaults = budgets.get("defaults", {})
    merged = dict(DEFAULT_BUDGETS)
    for key, value in defaults.items():
        merged[key] = value
    if override:
        for key, value in override.items():
            merged[key] = value
    return merged


def environment_signature(ledger: dict[str, Any]) -> dict[str, Any]:
    environment = ledger["environment"]
    signature = {field: environment.get(field) for field in SIGNATURE_FIELDS}
    signature["features"] = sorted(environment.get("features", []))
    return signature


def _ratio(current: int, baseline: int) -> float | None:
    if baseline == 0:
        return None
    return current / baseline


def _check_metric(
    checks: list[dict[str, Any]],
    failures: list[str],
    name: str,
    current: int,
    baseline: int,
    *,
    ratio_threshold: float | None,
    max_value: int | None,
    ratio_label: str,
) -> float | None:
    ratio = _ratio(current, baseline)
    if ratio_threshold is not None:
        if baseline == 0:
            ok = current == 0
            detail = "baseline is zero and current is nonzero" if not ok else "both zero"
            checks.append(
                {
                    "metric": name,
                    "ratio": ratio,
                    "threshold": ratio_threshold,
                    "current": current,
                    "baseline": baseline,
                    "ok": ok,
                    "detail": detail,
                }
            )
            if not ok:
                failures.append(f"{name}: {detail}")
        else:
            ok = ratio <= ratio_threshold
            checks.append(
                {
                    "metric": name,
                    "ratio": ratio,
                    "threshold": ratio_threshold,
                    "current": current,
                    "baseline": baseline,
                    "ok": ok,
                    "detail": f"{ratio_label} {ratio:.4f} vs {ratio_threshold}",
                }
            )
            if not ok:
                failures.append(
                    f"{name}: {ratio_label} {ratio:.4f} > {ratio_threshold} "
                    f"({baseline} -> {current})"
                )
    if max_value is not None:
        ok = current <= max_value
        checks.append(
            {
                "metric": f"{name}_max",
                "current": current,
                "threshold": max_value,
                "ok": ok,
                "detail": f"absolute {current} vs max {max_value}",
            }
        )
        if not ok:
            failures.append(f"{name}: absolute {current} > max {max_value}")
    return ratio


def check_workload(
    name: str,
    baseline: dict[str, Any],
    current: dict[str, Any] | None,
    budget_override: dict[str, Any],
    budgets: dict[str, Any],
    *,
    same_machine: bool,
) -> dict[str, Any]:
    budget = _merged_defaults(budgets, budget_override)
    failures: list[str] = []
    checks: list[dict[str, Any]] = []
    if current is None:
        return {
            "workload": name,
            "lane": baseline.get("lane"),
            "passed": False,
            "checks": [],
            "ratios": {},
            "failures": ["workload is missing from the current ledger"],
        }

    wall_multiplier = 1.0
    if not same_machine:
        wall_multiplier = float(budget["wall_ratio_cross_machine_multiplier"])
    wall_threshold = float(budget["wall_ratio"]) * wall_multiplier
    ratios: dict[str, float | None] = {}
    ratios["wall"] = _check_metric(
        checks,
        failures,
        "wall_ns",
        current["wall_ns_min"],
        baseline["wall_ns_min"],
        ratio_threshold=wall_threshold,
        max_value=budget.get("max_wall_ns"),
        ratio_label="ratio",
    )
    ratios["alloc_count"] = _check_metric(
        checks,
        failures,
        "alloc_count",
        current["alloc_count"],
        baseline["alloc_count"],
        ratio_threshold=float(budget["alloc_ratio"]),
        max_value=budget.get("max_alloc_count"),
        ratio_label="ratio",
    )
    ratios["alloc_bytes"] = _check_metric(
        checks,
        failures,
        "alloc_bytes",
        current["alloc_bytes"],
        baseline["alloc_bytes"],
        ratio_threshold=float(budget["alloc_bytes_ratio"]),
        max_value=budget.get("max_alloc_bytes"),
        ratio_label="ratio",
    )
    ratios["peak_live_bytes"] = _check_metric(
        checks,
        failures,
        "peak_live_bytes",
        current["peak_live_bytes"],
        baseline["peak_live_bytes"],
        ratio_threshold=float(budget["peak_ratio"]),
        max_value=budget.get("max_peak_bytes"),
        ratio_label="ratio",
    )

    if budget.get("require_digest", True):
        base_digest = baseline.get("output_sha256")
        cur_digest = current.get("output_sha256")
        ok = bool(base_digest) and cur_digest == base_digest
        checks.append(
            {
                "metric": "output_sha256",
                "ok": ok,
                "detail": "digest matches" if ok else f"{base_digest} -> {cur_digest}",
            }
        )
        if not ok:
            failures.append(
                f"output digest mismatch: {base_digest} -> {cur_digest}"
            )

    return {
        "workload": name,
        "lane": baseline.get("lane"),
        "passed": not failures,
        "checks": checks,
        "ratios": ratios,
        "failures": failures,
    }


def evaluate(
    baseline: dict[str, Any],
    current: dict[str, Any],
    budgets: dict[str, Any],
) -> dict[str, Any]:
    validate_ledger(baseline, "baseline")
    validate_ledger(current, "current")
    validate_budgets(budgets)

    base_env = environment_signature(baseline)
    cur_env = environment_signature(current)
    same_machine = base_env == cur_env
    failures: list[str] = []
    if base_env["features"] != cur_env["features"]:
        failures.append(
            "feature set differs from the baseline lane: "
            f"{base_env['features']} -> {cur_env['features']}"
        )
    required_iterations = budgets.get("min_iterations")
    if isinstance(required_iterations, int) and not isinstance(required_iterations, bool):
        current_iterations = current.get("options", {}).get("iterations")
        if not isinstance(current_iterations, int) or current_iterations < required_iterations:
            failures.append(
                f"current iterations {current_iterations!r} below gate minimum "
                f"{required_iterations}"
            )

    budget_workloads = budgets.get("workloads", {})
    baseline_workloads = baseline["workloads"]
    current_workloads = current["workloads"]
    results: list[dict[str, Any]] = []
    for name in sorted(baseline_workloads):
        result = check_workload(
            name,
            baseline_workloads[name],
            current_workloads.get(name),
            budget_workloads.get(name, {}),
            budgets,
            same_machine=same_machine,
        )
        results.append(result)
        if not result["passed"]:
            failures.extend(f"{name}: {failure}" for failure in result["failures"])

    unbaselined = sorted(set(current_workloads) - set(baseline_workloads))
    return {
        "passed": not failures,
        "environment": {
            "same_machine": same_machine,
            "baseline": base_env,
            "current": cur_env,
            "wall_ratio_cross_machine_multiplier": float(
                budgets.get("defaults", {}).get(
                    "wall_ratio_cross_machine_multiplier",
                    DEFAULT_BUDGETS["wall_ratio_cross_machine_multiplier"],
                )
            ),
        },
        "workloads": {result["workload"]: result for result in results},
        "unbaselined_workloads": unbaselined,
        "failures": failures,
    }


def format_table(report: dict[str, Any]) -> str:
    environment = report["environment"]
    lines = []
    mode = "same-machine" if environment["same_machine"] else (
        "cross-machine (wall ratio x"
        f"{environment['wall_ratio_cross_machine_multiplier']})"
    )
    lines.append(f"perf ledger gate: {mode}")
    lines.append(
        f"  baseline: {environment['baseline']['os']}/{environment['baseline']['arch']} "
        f"{environment['baseline']['cpu_model']} rustc={environment['baseline']['rustc']}"
    )
    lines.append(
        f"  current:  {environment['current']['os']}/{environment['current']['arch']} "
        f"{environment['current']['cpu_model']} rustc={environment['current']['rustc']}"
    )
    for name, result in report["workloads"].items():
        status = "PASS" if result["passed"] else "FAIL"
        ratios = result.get("ratios", {})
        wall = ratios.get("wall")
        allocs = ratios.get("alloc_count")
        wall_text = "n/a" if wall is None else f"{wall:.3f}x"
        alloc_text = "n/a" if allocs is None else f"{allocs:.3f}x"
        lines.append(
            f"[{status}] {name}: wall {wall_text} allocs {alloc_text}"
        )
        for failure in result["failures"]:
            lines.append(f"    - {failure}")
    for name in report.get("unbaselined_workloads", []):
        lines.append(f"[WARN] {name}: present in current but missing from baseline")
    for failure in report["failures"]:
        if not any(failure.startswith(f"{name}:") for name in report["workloads"]):
            lines.append(f"[FAIL] {failure}")
    passed = sum(1 for result in report["workloads"].values() if result["passed"])
    lines.append(
        f"summary: {'ALL GATES PASSED' if report['passed'] else 'GATES FAILED'} "
        f"({passed}/{len(report['workloads'])} workloads)"
    )
    return "\n".join(lines) + "\n"


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", required=True, type=pathlib.Path)
    parser.add_argument("--current", required=True, type=pathlib.Path)
    parser.add_argument("--budgets", required=True, type=pathlib.Path)
    parser.add_argument("--format", choices=("table", "json"), default="table")
    parser.add_argument("--out", type=pathlib.Path)
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    try:
        baseline = load_json(args.baseline)
        current = load_json(args.current)
        budgets = load_json(args.budgets)
        report = evaluate(baseline, current, budgets)
    except GateInputError as error:
        print(f"compare_ledger: {error}", file=sys.stderr)
        return 2
    if args.out:
        try:
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_text(
                json.dumps(report, indent=2, sort_keys=True) + "\n",
                encoding="utf-8",
            )
        except OSError as error:
            print(f"compare_ledger: cannot write {args.out}: {error}", file=sys.stderr)
            return 2
    if args.format == "json":
        print(json.dumps(report, indent=2, sort_keys=True))
    else:
        sys.stdout.write(format_table(report))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
