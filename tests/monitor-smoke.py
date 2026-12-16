"""Run the monitor CLI with an isolated control tree and a loopback mock endpoint."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
import time

binary = Path(sys.argv[1]).resolve()
worker = Path(__file__).resolve().parents[1] / "workers" / "monitor_decision_model.py"
receipt = {"digest": "c" * 64, "fixed": 2, "regressions": 0, "attempts": 1,
           "target": "feedback", "paths": ["feedback.json"]}


class Endpoint(BaseHTTPRequestHandler):
    answer = {"choice": "clear"}
    received = []

    def log_message(self, *args):
        pass

    def do_POST(self):
        self.received.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
        body = json.dumps({"answers": {"decision": self.answer}}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


with TemporaryDirectory() as tmp, HTTPServer(("127.0.0.1", 0), Endpoint) as server:
    base = Path(tmp)
    control = base / "operator"
    control.mkdir()
    config = base / "model.json"
    endpoint = f"http://127.0.0.1:{server.server_port}/systemone"

    def invoke(args, data=None, invalid=False):
        p = subprocess.run([binary, *args, "--control", control], text=True, capture_output=True,
                           timeout=12, input=json.dumps(data) if data else None)
        if invalid:
            assert p.returncode and not p.stdout, p
            return
        assert p.returncode == 0, p
        return json.loads(p.stdout)

    def check(expected, provider=None, **changes):
        args = ["check"]
        if provider:
            config.write_text(json.dumps({"url": endpoint, "provider": provider, "model": "mock"}))
            args += ["--decision-worker", worker, "--decision-config", config]
        request = {**receipt, **changes}
        verdict = invoke(args, request)
        assert verdict["status"] == expected and verdict["digest"] == request["digest"], verdict
        return verdict["reason"]

    check("allow")
    swarm = dict(target="swarm", paths=["swarm.json"])
    check("needs-approval", **swarm)
    approval = control / "approval"
    approval.write_text("a" * 64)
    check("needs-approval", **swarm)
    approval.write_text(receipt["digest"] + "\n")
    check("allow", **swarm)
    check("blocked", regressions=1, **swarm)
    check("blocked", attempts=0)
    check("blocked", attempts=4)
    check("blocked", fixed=0)
    check("blocked", paths=["swarm.json"])
    check("blocked", paths=["feedback.json", "other"])
    check("allow", target="product", paths=["src/view.rs"])
    for path in ("src/bin/factory-monitor.rs", "workers/monitor_decision_model.py",
                 "src/core/governance.rs", "src/../monitor", "/tmp", ".git/config", "swarm.json"):
        check("blocked", target="product", paths=[path])
    invoke(["check"], {**receipt, "approved": True}, invalid=True)
    invoke(["check"], {**receipt, "digest": "bad"}, invalid=True)
    approval.unlink()
    policy = control / "policy.toml"
    policy.write_text("auto_swarm = true\nauto_feedback = false\nmax_attempts = 1\n")
    check("allow", **swarm)
    check("needs-approval")
    check("blocked", attempts=2, **swarm)
    policy.write_text("auto_swarmm = true\n")
    invoke(["check"], receipt, invalid=True)
    policy.unlink()

    Thread(target=server.serve_forever, daemon=True).start()
    try:
        check("allow", "liquid")
        state = Endpoint.received[-1]["state"]
        assert set(state) == {"role", "target", "fixed", "regressions", "attempts", "path_count"}
        assert state["role"] == "monitor-v1" and state["path_count"] == 1
        check("needs-approval", "gemini", **swarm)
        assert "target: swarm" in Endpoint.received[-1]["input"]
        Endpoint.answer = {"choice": "clear", "confidence": 0.2}
        check("needs-approval", "liquid")
        Endpoint.answer = {"choice": "block"}
        assert check("blocked", "gemini") == "model-veto"
        Endpoint.answer = {"choice": "yes"}
        assert check("blocked", "liquid") == "model-unavailable"
        check("blocked", "liquid", regressions=1)
        assert len(Endpoint.received) == 5
    finally:
        server.shutdown()

    heartbeat, permit = base / "beat", base / "permit"

    def watch(reason):
        value = invoke(["watch", "--heartbeat", heartbeat, "--permit", permit, "--once"])
        assert value == json.loads(permit.read_text()) and value["reason"] == reason, value
        allowed = reason == "healthy"
        assert value["status"] == ("allow" if allowed else "blocked")
        assert (value["expires_at"] > value["issued_at"]) == allowed

    watch("invalid-heartbeat")
    heartbeat.write_text("invalid")
    watch("invalid-heartbeat")
    for delta in (-80, 80, 0):
        heartbeat.write_text(json.dumps({"at": int(time.time()) + delta, "progress": 0, "busy": False}))
        watch("stale-heartbeat" if delta else "healthy")
    (control / "pause").touch()
    watch("paused")
    check("blocked")
    (control / "pause").unlink()
    watch("healthy")
    policy.write_text("max_attempts = 999")
    watch("invalid-control")
    print("Independent monitor: scope, regressions, approval, mock Decision providers and leases passed")
