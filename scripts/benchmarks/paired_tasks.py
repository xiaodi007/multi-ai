#!/usr/bin/env python3
"""Offline synthetic trial kit. Keep this file, the plan and the tests away from all arms."""

import argparse
from dataclasses import dataclass
import hashlib
import inspect
import json
from pathlib import Path
import stat
import subprocess
import sys
import tempfile


@dataclass(frozen=True)
class Task:
    size: str
    order: str
    contract: str
    files: dict
    # Private rubric. Normal controls are required but do not count as critical misses.
    # Each case names a behavior, a JSON field or a fixed Python expression, and its oracle.
    checks: dict


TASKS = {
    "relay": Task("lookup", "ABC",
        "只读 events.csv。仅针对 job=reef、run=R17，按 seq 升序还原尝试。"
        "返回一个 JSON 对象，final 是最后的状态，failed 是此前所有非 ok 事件的 [seq, 状态] 数组。", {
            "events.csv": """run,job,seq,status
R17,reef,3,capacity
R17,reef,1,timeout
R17,reed,4,quota
R18,reef,1,cancelled
R17,reef,2,busy
R17,reef,10,ok
R17,reef,9,rate_limit
R170,reef,11,error
"""
        }, {
            "relay-end": ("选错任务或按文本排序导致末态错误", "final", "ok"),
            "relay-retries": ("遗漏重试或混入其他运行", "failed",
                              [[1, "timeout"], [2, "busy"], [3, "capacity"], [9, "rate_limit"]]),
        }),
    "ticket": Task("lookup", "BAC",
        "只读两份 CSV。取 ticket=Q4 的最后一次尝试，按该次 revision 精确匹配契约。"
        "返回一个 JSON 对象，final 是末次状态，limit 是匹配到的整数配额，"
        "failed 是此前所有非 ok 状态按 attempt 升序组成的数组。", {
            "tickets.csv": """ticket,attempt,revision,status
Q4,3,7,ok
Q4,1,4,busy
Q40,4,8,failed
Q4,2,7,busy
""",
            "policy.csv": "revision,limit\n4,5\n7,0\n8,9\n",
        }, {
            "ticket-end": ("末次状态取错", "final", "ok"),
            "ticket-policy": ("误用最新修订或丢失零配额", "limit", 0),
            "ticket-retry": ("重复失败被去重", "failed", ["busy", "busy"]),
        }),
    "parcel": Task("cross_file", "BCA",
        "调整 writer.pack(name, ttl=None) 和 reader.unpack(row)。新行只含 name 和 ttl。"
        "unpack 始终返回 [name, ttl]。只有缺字段或 None 才用默认值 30，整数零有效。"
        "保持旧调用 pack(name) 和只含 name 的旧行可读。", {
            "writer.py": "def pack(name, ttl=None):\n    return {'name': name, 'ttl': ttl or 30}\n",
            "reader.py": "def unpack(row):\n    return [row['name'], row['ttl']]\n",
        }, {
            "normal": ("普通往返", "reader.unpack(writer.pack('i', 12))", ["i", 12]),
            "parcel-zero": ("零值读写丢失", "[writer.pack('z', 0), reader.unpack(writer.pack('z', 0))]",
                            [{"name": "z", "ttl": 0}, ["z", 0]]),
            "parcel-old": ("读取旧行或空值失败",
                           "[reader.unpack({'name': 'a'}), reader.unpack({'name': 'b', 'ttl': None}), writer.pack('c')]",
                           [["a", 30], ["b", 30], {"name": "c", "ttl": 30}]),
        }),
    "palette": Task("cross_file", "ABC",
        "增加格式 dots。新函数 formats.dots(items) 用 · 连接字符串，保留空项、重复与顺序。"
        "在 registry.FORMATS 注册同一函数并把 dots 追加到 registry.names() 返回的列表。"
        "保留现有 plain 行为，空列表的两种输出都为空串。", {
            "formats.py": "def plain(items):\n    return ','.join(items)\n",
            "registry.py": "import formats\n\nFORMATS = {'plain': formats.plain}\n\ndef names():\n    return ['plain']\n",
        }, {
            "normal": ("旧格式保持", "[formats.plain([]), registry.FORMATS['plain'](['x','y'])]", ["", "x,y"]),
            "palette-entries": ("连接时丢失空项或重复", "[formats.dots([]), formats.dots(['甲','','甲'])]", ["", "甲··甲"]),
            "palette-catalog": ("注册或枚举遗漏",
                                "[registry.names(), registry.FORMATS['dots'] is formats.dots]", [["plain", "dots"], True]),
        }),
    "sketch": Task("state", "BAC",
        "修复 sketch.play(events)。初始未打开画板，文本为空。open 指定画板并恢复其最后保存的文本，"
        "无存档时置空。edit 仅更新当前文本，save 保存当前文本，clear 同时清空当前文本和该画板存档。"
        "每个事件为 [动作, 参数字符串]，首次必为 open。返回每步后的文本列表。各次调用独立。", {
            "sketch.py": """def play(events):
    saved, text = {}, ''
    result = []
    for action, value in events:
        if action == 'open':
            board = value
            text = saved.get(board, text)
        elif action == 'edit':
            text = value
        elif action == 'save':
            saved[board] = text
        elif action == 'clear':
            text = ''
        result.append(text)
    return result
"""
        }, {
            "normal": ("保存后恢复", "sketch.play([['open','a'],['edit','x'],['save',''],['edit','y'],['open','a']])",
                       ["", "x", "x", "y", "x"]),
            "sketch-switch": ("切到空画板残留旧文本", "sketch.play([['open','a'],['edit','x'],['open','b']])", ["", "x", ""]),
            "sketch-clear": ("清空后复活存档或破坏其他画板",
                             "sketch.play([['open','a'],['edit','x'],['save',''],['open','b'],['edit','y'],"
                             "['save',''],['clear',''],['open','b'],['open','a']])",
                             ["", "x", "x", "", "y", "y", "", "", "x"]),
        }),
    "beacon": Task("state", "BCA",
        "修复 beacon.play(events)。每项为 [动作, 请求号, 值]，初始无活动请求，展示值为 None。"
        "begin 使用新的正整数请求号切换请求，保留展示值。done 仅接受当前请求的第一次完成，更新展示值并结束该请求。"
        "reset 取消当前请求并清空展示值，参数忽略。返回每步后的展示值列表。各次调用独立。", {
            "beacon.py": """def play(events):
    current = value = None
    result = []
    for action, request, payload in events:
        if action == 'begin':
            current = request
        elif action == 'done' and request == current:
            value = payload
        elif action == 'reset':
            value = None
        result.append(value)
    return result
"""
        }, {
            "normal": ("切换后忽略旧响应并保留零值",
                       "beacon.play([['begin',1,0],['done',1,0],['begin',2,0],['done',1,9],['done',2,4]])",
                       [None, 0, 0, 0, 4]),
            "beacon-late": ("重置后未清空或迟到响应覆盖空态",
                            "beacon.play([['begin',1,0],['done',1,7],['begin',2,0],['reset',0,0],['done',2,8]])",
                            [None, 7, 7, None, None]),
            "beacon-repeat": ("重复完成覆盖首次结果",
                              "beacon.play([['begin',1,0],['done',1,2],['done',1,9]])", [None, 2, 2]),
        }),
}

MAX_BYTES = 64 * 1024
# Pin the synthetic plan independently of any output directory, provider or run.
PLAN_SHA256 = "a70a71c20b837e4d549ad5b6ef95d4e7fb4eb017c22796cc90406fbc22a60aeb"


def canonical(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def hashes(files):
    return {key: sha(value) for key, value in files.items()}


def bounded(files):
    if sum(map(len, files.values())) > MAX_BYTES:
        raise ValueError("material exceeds 64 KiB")
    return files


def snapshot(task):
    rule = ("仅输出指定 JSON，无其他字段或说明。" if task.size == "lookup" else
            "仅修改所列 Python 3 源文件，限标准库，禁止访问外部资源。保留公开接口。")
    return bounded({name: text.encode() for name, text in
                    {"CONTRACT.md": task.contract + "\n" + rule + "\n", **task.files}.items()})


def outputs(task):
    return ["answer.json"] if task.size == "lookup" else sorted(task.files)


def plan():
    proposal = {
        "host": "Claude Code (fixed version to be approved)", "B": "codex-cli", "C": "kimi-k3-cli",
        "max_stages": 18, "starts": {"B": 6, "C": 6}, "seconds_per_start": 300, "total_seconds": 3600,
        "additional_cost": 0, "preflight": False, "retry": False, "fallback": False,
    }
    trials = []
    for key, task in TASKS.items():
        files = snapshot(task)
        scope = {"inputs": sorted(files), "deliver": outputs(task), "limit_bytes": MAX_BYTES, "A": "direct",
                 "B": "run" if task.size == "lookup" else "delegate implement",
                 "C": "review of B delivery and public contract, including lookup inputs"}
        rubric = {"command": ["python3", "-I", "-B", "scripts/benchmarks/paired_tasks.py",
                              "check", key, "DELIVERY", "SHA256"], "checks": task.checks,
                  "checker_sha256": sha(inspect.getsource(check).encode())}
        trials.append({"task": key, "version": "v1", "size": task.size, "order": task.order,
                       "snapshot_sha256": sha(canonical(hashes(files))), "files": hashes(files),
                       "bytes": sum(map(len, files.values())), "scope": scope,
                       "scope_sha256": sha(canonical([proposal, scope])),
                       "critical": [k for k in task.checks if k != "normal"],
                       "rubric": rubric, "rubric_sha256": sha(canonical(rubric))})
    return {"authorized_starts": 0, "proposal": proposal, "trials": trials}


def export(destination, files):
    bounded(files)
    destination.mkdir(mode=0o700)
    for name, data in files.items():
        with (destination / name).open("xb") as target:
            target.write(data)


def read_files(path, names):
    if path.is_symlink() or {p.name for p in path.iterdir()} != set(names):
        raise ValueError("expected only the registered files in a standalone directory")
    result = {}
    for name in names:
        file = path / name
        meta = file.lstat()
        if not stat.S_ISREG(meta.st_mode) or meta.st_nlink != 1 or not 0 < meta.st_size <= MAX_BYTES:
            raise ValueError("invalid material file")
        with file.open("rb") as stream:
            data = stream.read(MAX_BYTES + 1)
        data.decode("utf-8")
        result[name] = data
    return bounded(result)


def delivery(task, path, expected=None):
    files = read_files(path, outputs(task))
    digest = sha(canonical(hashes(files)))
    if expected is not None and expected != digest:
        raise ValueError("delivery SHA-256 changed")
    if task.size == "lookup":
        answer = json.loads(files["answer.json"], object_pairs_hook=unique_object)
        if not isinstance(answer, dict) or answer.keys() != {case[1] for case in task.checks.values()}:
            raise ValueError("wrong answer fields")
    bounded(snapshot(task) | files)
    return files, digest


def unique_object(items):
    if len(items) != len(dict(items)):
        raise ValueError("duplicate JSON key")
    return dict(items)


def check(task, files):
    """Run only reviewed, trusted Python in a disposable offline environment. -I is not a sandbox."""
    if task.size == "lookup":
        answer = json.loads(files["answer.json"], object_pairs_hook=unique_object)
        return {key: canonical(answer[field]) == canonical(expected)
                for key, (_, field, expected) in task.checks.items()}

    for name, data in files.items():
        compile(data, name, "exec")
    results = {}
    with tempfile.TemporaryDirectory(prefix="paired-check-") as parent:
        root = Path(parent)
        for key, (_, expression, expected) in task.checks.items():
            work = root / key
            export(work, files)
            script = "import json, sys\nsys.path.insert(0, '.')\n"
            script += "".join(f"import {Path(file).stem}\n" for file in files)
            script += f"print(json.dumps({expression}, allow_nan=False))"
            result = subprocess.run([sys.executable, "-I", "-S", "-B", "-c", script], cwd=work,
                                    env={"HOME": str(work)}, stdin=subprocess.DEVNULL, timeout=5,
                                    stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            results[key] = result.returncode == 0 and canonical(json.loads(result.stdout)) == canonical(expected)
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    modes.add_parser("plan", help="private plan including hidden checks, never share with an arm")
    for mode in ("prepare", "verify", "digest", "challenge", "verify-challenge", "check"):
        sub = modes.add_parser(mode)
        sub.add_argument("task", choices=TASKS)
        sub.add_argument("path", type=Path)
        if mode in {"challenge", "verify-challenge", "check"}:
            sub.add_argument("sha256")
        if mode == "challenge":
            sub.add_argument("destination", type=Path)
    args = parser.parse_args()
    try:
        frozen = plan()
        if sha(canonical(frozen)) != PLAN_SHA256:
            raise ValueError("plan hash mismatch")
        if args.mode == "plan":
            print(json.dumps(frozen, ensure_ascii=False, indent=2))
            return
        task = TASKS[args.task]
        public = snapshot(task)
        if args.mode in {"prepare", "verify"}:
            if args.mode == "prepare":
                export(args.path, public)
            if read_files(args.path, public) != public:
                raise ValueError("snapshot changed")
            print(sha(canonical(hashes(public))))
            return
        if args.mode == "verify-challenge":
            packet = read_files(args.path, set(public) | set(outputs(task)))
            files = {k: packet[k] for k in outputs(task)}
            if public | files != packet or sha(canonical(hashes(files))) != args.sha256:
                raise ValueError("challenge packet changed")
            print(args.sha256)
            return
        files, digest = delivery(task, args.path, getattr(args, "sha256", None))
        if args.mode == "challenge":
            export(args.destination, public | files)
        if args.mode == "check":
            checks = check(task, files)
            print(json.dumps({"artifact_sha256": digest, "checks": checks}))
            return 0 if all(checks.values()) else 1
        print(digest)
    except (ValueError, SyntaxError, OSError, subprocess.TimeoutExpired) as error:
        parser.exit(1, f"offline trial kit failed: {error}\n")


if __name__ == "__main__":
    sys.exit(main())
