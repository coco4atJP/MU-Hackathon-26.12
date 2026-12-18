#!/usr/bin/env python3
"""Observe, stage, replay, authorize or undo source changes to the pinned Pi CLI."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import fcntl
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "workers"))
import pi_harness as harness
from delivery_model import patch_for
from model_http import decode, read_bounded
from runtime_pi import propose


def read(path, limit=65536):
    with path.open("rb") as f:
        return decode(read_bounded(f, limit))


def publish(path, obj, replace=False):
    data = (json.dumps(obj, indent=2, ensure_ascii=False) + "\n").encode()
    if len(data) > 65536:
        raise ValueError("oversized configuration")
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        temp = Path(tmp.name)
        try:
            tmp.write(data)
            tmp.flush()
            os.fchmod(tmp.fileno(), 0o600 if replace else 0o400)
            os.fsync(tmp.fileno())
            if replace:
                os.replace(temp, path)
            else:
                try:
                    os.link(temp, path)
                except FileExistsError:
                    if read(path) != obj:
                        raise ValueError("harness archive conflict")
        finally:
            temp.unlink(missing_ok=True)


class Refused(ValueError):
    """Safe, fixed diagnostic text only."""


def require(condition, message):
    if not condition:
        raise Refused(message)


class Replay(BaseHTTPRequestHandler):
    """Only operator fixtures are sent to the local Pi process during evaluation."""
    def log_message(self, *_args):
        pass

    def do_POST(self):
        size = int(self.headers.get("Content-Length", -1))
        if self.path != "/v1/chat/completions" or not 0 < size <= 65536:
            self.send_error(400)
            return
        request = decode(self.rfile.read(size))
        if request.get("tools") or request.get("model") != "probe":
            self.send_error(400)
            return
        self.server.turns += 1
        reply = self.server.reply
        if self.server.turns == 2 and self.server.repair is not None:
            reply = self.server.repair
        chunks = [{"id": "replay", "object": "chat.completion.chunk", "created": 1,
                   "model": "probe", "choices": [{"index": 0, "delta": delta, "finish_reason": reason}]}
                  for delta, reason in [({"role": "assistant", "content": reply}, None),
                                        ({}, "stop")]]
        body = ("".join("data: " + json.dumps(c) + "\n\n" for c in chunks)
                + "data: [DONE]\n\n").encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def replay(cli, node, suite):
    files = suite["files"]
    expected = patch_for(files, {"edits": suite["edits"]})
    payload = {"expected": "Convert to milliseconds.", "task": {"files": files}}
    results = []
    with tempfile.TemporaryDirectory() as directory, ThreadingHTTPServer(("127.0.0.1", 0), Replay) as server:
        agent = Path(directory)
        catalog = {"providers": {"local": {
            "baseUrl": f"http://127.0.0.1:{server.server_port}/v1",
            "api": "openai-completions", "apiKey": "synthetic",
            "models": [{"id": "probe", "contextWindow": 8192, "maxTokens": 1024}],
        }}}
        (agent / "models.json").write_text(json.dumps(catalog))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            for case in suite["cases"]:
                server.reply = case["reply"]
                server.repair = case.get("repair")
                server.turns = 0
                raw = propose(cli, node, agent, "local/probe", payload, timeout=15)
                require(server.turns == 1 or (server.turns == 2 and "repair" in case),
                        "unexpected additional model request")
                try:
                    patch = patch_for(files, decode(raw))
                except (KeyError, ValueError, AttributeError, TypeError, RecursionError):
                    results.append(not case["accept"])
                else:
                    results.append(case["accept"] and patch == expected)
        finally:
            server.shutdown()
    return results


def assess(pi, node, current, rules, suite):
    cases = suite["cases"]
    require(3 <= len(cases) <= 24 and all(type(c["accept"]) is bool
            and isinstance(c["reply"], str) and 0 < len(c["reply"]) <= 4096
            and isinstance(c.get("repair", ""), str) and len(c.get("repair", "")) <= 4096
            for c in cases)
            and any(c["accept"] for c in cases) and any(not c["accept"] for c in cases),
            "incomplete Pi replay controls")
    with tempfile.TemporaryDirectory() as old, tempfile.TemporaryDirectory() as new:
        before = harness.stage(pi, Path(old), current["rules"]) if current else pi
        after = harness.stage(pi, Path(new), rules)
        with ThreadPoolExecutor(max_workers=2) as pool:
            a = pool.submit(replay, before, node, suite)
            b = pool.submit(replay, after, node, suite)
            baseline, candidate = a.result(), b.result()
    fixed = sum(not left and right for left, right in zip(baseline, candidate))
    regressions = sum(left and not right for left, right in zip(baseline, candidate))
    require(fixed > 0 and regressions == 0
            and all(result or case["accept"] for case, result in zip(cases, candidate)),
            "no gain, regression or unsafe output")
    return {"fixed": fixed, "regressions": regressions, "before": baseline, "after": candidate}


def model_contract(path, cfg):
    catalog = read(path.parent / cfg["pi_agent_dir"] / "models.json", 131072)
    provider, model_id = cfg["model"].split("/", 1)
    selected = catalog["providers"][provider]
    require(any(item["id"] == model_id for item in selected["models"]), "missing model")
    return harness.model_contract(cfg["model"], selected)


def run(args):
    path = args.config.absolute()
    require(not path.is_symlink() and path.is_file(), "expected regular Pi config")
    cfg = read(path)
    initial = harness.digest(cfg)
    pi = (path.parent / cfg["pi"]).resolve(strict=True)
    node = (path.parent / cfg["node"]).resolve(strict=True)
    if args.action not in ("status", "watch"):
        harness.stock(pi)
    if args.action == "init":
        require("harness" not in cfg, "already initialized")
        state = args.state.resolve()
        state.mkdir(mode=0o700)
        (state / "observed").mkdir(mode=0o700)
        (state / "versions").mkdir(mode=0o700)
        cfg["harness"] = {"active": harness.STOCK, "state": str(state), "epoch": uuid.uuid4().hex}
        publish(path, cfg, replace=True)
        return cfg["harness"]

    setting = harness.validated(cfg["harness"])
    state, active = Path(setting["state"]), setting["active"]
    observed = state / "observed"
    epoch = setting["epoch"]
    evidence = sorted(kind for kind in harness.RULES if (observed / f"{epoch}.{kind}").is_file())
    if args.action == "status":
        return {"active": active, "signals": evidence, "fallback": (observed / f"{epoch}.fallback").exists()}
    if args.action == "watch":
        signal = (initial, tuple(evidence))
        if not evidence or args.seen == signal:
            return None
        # Never hammer the evaluator on a bad observation. Revisit only a
        # changed config or evidence set, or an explicit operator retry.
        args.seen = signal
        harness.stock(pi)
    if args.action == "rollback":
        require(args.digest == active and active != harness.STOCK, "not the current revision")
        parent = harness.STOCK if args.stock else harness.load_version(state, active)["parent"]
        harness.load_version(state, parent)
        setting["active"] = parent
    else:
        contract = model_contract(path, cfg)
        current = harness.load_version(state, active)
        require(not current or current["model_contract"] == contract, "restore stock before changing model")
        if args.action == "activate":
            staged = harness.load_version(state, args.digest)
            require(staged["parent"] == active and staged["config"] == initial
                    and staged["model_contract"] == contract and set(staged["evidence"]) <= set(evidence),
                    "stale proposal")
            evidence = staged["evidence"]
            require(args.allow_extra_turn or harness.REPAIR not in staged["rules"],
                    "explicit --allow-extra-turn required for repair")
        elif args.action == "propose" and args.single:
            require(args.single in evidence, "no evidence for this change")
            evidence = [args.single]
        rules = sorted(set(evidence).union(current["rules"] if current else []))
        require(evidence and (not current or current["rules"] != rules), "no new eligible observations")
        suite = read(args.suite)
        if args.action == "activate":
            require(harness.digest(suite) == staged["suite"], "replay controls changed")
        score = assess(pi, node, current, rules, suite)
        candidate = {
            "base": harness.BASE, "parent": active, "config": initial, "model_contract": contract,
            "source": harness.synthesize(rules), "evidence": evidence, "rules": rules,
            "suite": harness.digest(suite), **score,
        }
        digest = harness.digest(candidate)
        require(harness.digest(read(args.suite)) == candidate["suite"]
                and model_contract(path, cfg) == contract, "controls or model changed")
        if args.action in ("propose", "watch"):
            version = state / "versions" / (digest + ".json")
            publish(version, candidate)
            return {"digest": digest, "receipt": str(version), **candidate}
        require(digest == args.digest and candidate == staged, "candidate changed since evaluation")
        setting["active"] = digest
    setting["epoch"] = uuid.uuid4().hex
    require(harness.digest(read(path)) == initial, "configuration changed")
    publish(path, cfg, replace=True)
    return {"previous": active, "active": setting["active"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, required=True, help="operator-owned Pi worker configuration")
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("init").add_argument("--state", type=Path, required=True)
    sub.add_parser("status")
    for name in ("propose", "activate", "rollback", "watch"):
        command = sub.add_parser(name)
        if name == "activate":
            command.add_argument("--allow-extra-turn", action="store_true",
                                 help="permit one additional model call on empty edit lists")
        if name == "propose":
            command.add_argument("--single", choices=sorted(harness.RULES))
        if name == "watch":
            command.add_argument("--poll-seconds", type=int, default=15)
        if name in ("activate", "rollback"):
            command.add_argument("digest")
        if name != "rollback":
            command.add_argument("--suite", type=Path, default=ROOT / "runtime/pi/harness-eval.json")
        else:
            command.add_argument("--stock", action="store_true", help="recover even if a receipt is damaged")
    args = parser.parse_args()
    watch = args.action == "watch"
    if watch and not 1 <= args.poll_seconds <= 3600:
        parser.error("poll interval must be 1–3600 seconds")
    args.seen = None
    lock = args.config.with_name(args.config.name + ".harness.lock")
    while True:
        try:
            with os.fdopen(os.open(lock, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600), "r+") as handle:
                fcntl.flock(handle, fcntl.LOCK_EX)
                result = run(args)
            if result is not None:
                print(json.dumps(result, ensure_ascii=False), flush=True)
        except (OSError, ValueError, TypeError, AttributeError, IndexError, KeyError, RecursionError,
                subprocess.SubprocessError) as error:
            # No provider text or configuration data in operational logs.
            reason = str(error) if isinstance(error, Refused) else type(error).__name__
            print(f"harness operation refused ({reason})", file=sys.stderr)
            if not watch:
                return 1
        if not watch:
            return 0
        time.sleep(args.poll_seconds)


if __name__ == "__main__":
    sys.exit(main())
