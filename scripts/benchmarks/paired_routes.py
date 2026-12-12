#!/usr/bin/env python3
"""Check the frozen v1 kit with a trusted local multi-ai. Never run an arm or query quota."""

import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import tempfile

import paired_tasks as kit


ROUTES = Path(__file__).resolve().parents[2] / "config/routes.json"
V1_ROUTES_SHA256 = "36495c8cd9bf118e81869b53c036c95d70527f8463c4530f52ff129883f5ac66"


def read_json(path):
    if path.is_symlink() or not path.is_file() or not 0 < path.stat().st_size <= 1024 * 1024:
        raise ValueError("expected a regular JSON file under 1 MiB")
    return json.loads(path.read_bytes(), object_pairs_hook=kit.unique_object)


def verify_kit(root):
    if root.is_symlink() or (root / "private").is_symlink():
        raise ValueError("expected an independent kit directory")
    plan = read_json(root / "private/plan.json")
    if kit.sha(kit.canonical(plan)) != kit.PLAN_SHA256 or plan["authorized_starts"] != 0:
        raise ValueError("plan differs from frozen offline v1")
    for trial in plan["trials"]:
        name = trial["task"]
        for arm in ("A", "B"):
            path = root / arm / name
            if path.parent.is_symlink() or kit.hashes(kit.read_files(path, trial["files"])) != trial["files"]:
                raise ValueError("changed public material")
    return plan


def select_routes(path, proposal):
    # Never pass user-supplied argv, profiles or credentials to the subprocess.
    builtin, configured = read_json(ROUTES), read_json(path)
    result = {}
    for arm, program, family in (("B", "codex", "openai"), ("C", "kimi", "kimi")):
        route_id = proposal[arm]
        route, = (r for r in builtin if r["id"] == route_id)
        actual = [r for r in configured if r["id"] == route_id]
        if (kit.canonical(actual) != kit.canonical([route]) or route["cost"] != "sub"
                or route["family"] != family or route["argv"][0] != program or not route["agentic"]):
            raise ValueError("missing, duplicate or changed candidate")
        result[arm] = route
    if kit.sha(kit.canonical(list(result.values()))) != V1_ROUTES_SHA256:
        raise ValueError("v1 route definitions changed")
    return result


def cooldowns(path, routes):
    if path is None:
        return {}
    pools = read_json(path)["pools"]
    if not isinstance(pools, dict):
        raise ValueError("invalid cooldown pools")
    result = {}
    for route in routes.values():
        pool = route["pool"]
        if pool in pools:
            until = pools[pool]["until"]
            if type(until) not in (int, float) or not math.isfinite(until):
                raise ValueError("invalid cooldown")
            result[pool] = {"until": until}
    return result


def check(binary, root, routes_path, state_file=None):
    plan = verify_kit(root)
    routes = select_routes(routes_path, plan["proposal"])
    pools = cooldowns(state_file, routes)
    binary = binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="paired-routes-") as temp:
        home = Path(temp).resolve()
        config, state = home / "config", home / "state"
        config.mkdir()
        (config / "routes.json").write_bytes(kit.canonical(list(routes.values())))
        (state / "review").mkdir(parents=True)
        (state / "review/state.json").write_bytes(kit.canonical({"pools": pools}))
        env = {"HOME": str(home), "MULTI_AI_STATE_DIR": str(state), "MULTI_AI_CONFIG_DIR": str(config),
               "PATH": os.pathsep.join(p for p in os.get_exec_path() if os.path.isabs(p)),
               "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"}

        def call(*args, dry=False):
            # Seat selection has no reason to resolve any provider executable.
            return subprocess.run([binary, *args], cwd=home, timeout=60, capture_output=True,
                                  stdin=subprocess.DEVNULL, env=dict(env, PATH=str(home)) if dry else env)

        def recommend(role, cwd, arm):
            mode = "implement" if role == "implement" else "batch"
            route = routes[arm]["id"]
            p = call("recommend", "--task-type", role, "--execution", mode, "--jobs", "1",
                     "--only", route, "--cwd", str(cwd), "--json")
            if p.returncode and mode == "batch" and b"no eligible routes outside cooldown" in p.stderr:
                return False
            if p.returncode:
                raise ValueError("recommend failed")
            report = json.loads(p.stdout)
            if (report["execution"] != mode or report["task_type"] != role or report["primary"] is not None
                    or report["assigned_jobs"] + report["unassigned_jobs"] != 1):
                raise ValueError("unexpected recommendation")
            if report["assigned_jobs"] == 0 and not report["routes"]:
                return False
            row, = report["routes"]
            if (row["route"] != route or row["jobs"] != 1 or report["assigned_jobs"] != 1
                    or row["sample_count"] or row["score"] is not None):
                raise ValueError("unexpected route or history")
            if mode == "implement":
                info = row["implementation"]
                if info["available"] is not True or info["sandbox"] != "codex-workspace-write":
                    raise ValueError("unexpected implementation capability")
            return True

        def seat(excluded):
            # No prompt, answer or delivery from the kit. Never collect live quota.
            p = call("review", "--dry-run", "--no-quota", "--no-metered", "--strict-blind",
                     "--seats", "1", "--only", routes["C"]["id"], "--exclude-family", excluded,
                     "--prompt", "List counterexamples for a synthetic task.", "--rate-limit-retries", "0",
                     "--timeout", str(plan["proposal"]["seconds_per_start"]), dry=True)
            if p.returncode == 0 and b"  kimi-k3-cli rank=" in p.stderr and b"--dry-run" in p.stderr:
                return True
            if p.returncode == 1 and "没有可用席位".encode() in p.stderr:
                return False
            raise ValueError("unexpected review dry run")

        checks = {}
        for trial in plan["trials"]:
            key = trial["task"]
            role = "lookup" if trial["scope"]["B"] == "run" else "implement"
            work = home / key
            kit.export(work, kit.snapshot(kit.TASKS[key]))
            if kit.hashes(kit.read_files(work, trial["files"])) != trial["files"]:
                raise ValueError("staged material mismatch")
            checks[key] = {"role": role, "assigned": recommend(role, work, "B")}
        c_available = recommend("review", home, "C")
        cross, same = seat(routes["B"]["family"]), seat(routes["C"]["family"])
        if same or (state / "runs").exists():
            raise ValueError("unexpected seat or run")
        return {"authorized_starts": 0, "cooldowns_supplied": state_file is not None,
                "snapshots_checked": len(checks) * 2, "B": checks,
                "C": {"client_available_and_not_cooled": c_available, "cross_family_seat": cross,
                      "same_family_excluded": True if cross else None},
                "local_checks_passed": all(t["assigned"] for t in checks.values()) and c_available and cross}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--kit", type=Path, required=True)
    parser.add_argument("--routes", type=Path, required=True)
    parser.add_argument("--cooldowns", type=Path)
    args = parser.parse_args()
    try:
        result = check(args.binary, args.kit, args.routes, args.cooldowns)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, OverflowError, subprocess.TimeoutExpired):
        parser.exit(2, "Offline check failed. Verify kit, candidate routes, cooldowns and local binary.\n")
    print(json.dumps(result, sort_keys=True))
    return 0 if result["local_checks_passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
