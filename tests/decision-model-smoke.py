"""Exercise advisory classification from the real inbox CLI with synthetic signals."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
FACTORY = Path(sys.argv[1]).resolve()
WORKER = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else ROOT / "workers" / "issue_decision_model.py"
CALLS = []
MODE = "normal"


class Endpoint(BaseHTTPRequestHandler):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        messages = request["messages"]
        CALLS.append((self.path, request, json.loads(messages[-1]["content"])))
        message = {"content": '{"difficulty":"small","threat":"low","importance":"high"}'}
        if MODE == "tool":
            message["tool_calls"] = [{"id": "ignore-me"}]
        elif MODE == "bad":
            message["content"] = '{"difficulty":"extra","threat":"low","importance":"high"}'
        elif MODE == "duplicate":
            message["content"] = '{"difficulty":"small","threat":"low","threat":"high","importance":"high"}'
        elif MODE == "authority":
            message["content"] = '{"difficulty":"small","threat":"low","importance":"high","authorize":true}'
        elif MODE == "failure":
            self.send_error(503)
            return
        elif MODE == "timeout":
            time.sleep(6)
            return
        body = json.dumps({"choices": [{"finish_reason": "stop", "message": message}]}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_args):
        pass


def invoke(db, *args, data=None):
    result = subprocess.run([FACTORY, "--db", db, *args], input=data, text=True,
                            capture_output=True, timeout=30, check=True)
    return json.loads(result.stdout)


def named(issues, code):
    return next(i for i in issues if i["code"] == code)


with ThreadingHTTPServer(("127.0.0.1", 0), Endpoint) as server, tempfile.TemporaryDirectory() as directory:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    temp = Path(directory)
    db = temp / "factory.sqlite3"
    cfg = temp / "model.json"
    cfg.write_text(json.dumps({
        "url": f"http://127.0.0.1:{server.server_port}/v1/chat/completions", "model": "decision-test"
    }))
    catalog = temp / "signals.toml"
    catalog.write_text('[[signal]]\narea="internal-editor"\ncode="write-timeout"\nsymptom="request-timeout"\n')
    events = [
        {"event_id": "private-receipt-a", "source": "human", "area": "internal-editor", "code": "write-timeout"},
        {"event_id": "private-receipt-b", "source": "human", "area": "internal-editor", "code": "write-timeout"},
        {"event_id": "private-receipt-c", "source": "human", "area": "internal-editor", "code": "unknown-code"},
    ]
    invoke(db, "collect", data="\n".join(map(json.dumps, events)) + "\n")
    runs = temp / "runs"
    runs.mkdir()
    with subprocess.Popen([FACTORY, "--db", db, "serve", "--runs", runs], stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL) as service:
        try:
            for _ in range(100):
                baseline = invoke(db, "issues")
                if len(baseline) == 2:
                    break
                time.sleep(0.05)
            assert len(baseline) == 2
        finally:
            service.terminate()
            service.wait(timeout=5)
    assert not CALLS
    assert all("advisory" not in i for i in baseline)
    assert named(baseline, "write-timeout")["state"] == "needs-triage"
    opt_in = ("issues", "--decision-config", cfg, "--decision-worker", WORKER,
              "--decision-signal-map", catalog)
    actual = invoke(db, *opt_in)
    advised = named(actual, "write-timeout")
    assert advised["state"] == "needs-triage"
    assert advised["advisory"]["suggested_queue"] == "prioritized-backlog"
    assert advised["advisory"]["decision"]["classifier"] == "issue-triage-model-v1"
    assert "advisory" not in named(actual, "unknown-code")
    (path, upstream, input_fields), = CALLS
    assert path == "/v1/chat/completions" and upstream["model"] == "decision-test"
    assert upstream["stream"] is False and "tools" not in upstream
    assert input_fields == {"symptom": "request-timeout", "recurrence": "several"}
    assert all(s not in repr(upstream) for s in ("private-receipt", "internal-editor", "write-timeout", "unknown-code"))
    # Hold a SQLite write lock while a slow decision runs. The explicit CLI never
    # acquires its own writable transaction or updates issue/authorization state.
    with sqlite3.connect(db) as blocker:
        blocker.execute("BEGIN IMMEDIATE")
        for MODE in ("bad", "tool", "duplicate", "authority", "failure", "timeout"):
            fallback = named(invoke(db, *opt_in), "write-timeout")["advisory"]
            assert fallback["suggested_queue"] == "needs-triage", MODE
            assert fallback["decision"]["classifier"] == "issue-triage-abstained-v1", MODE
            assert all(fallback["decision"][k] == "unknown" for k in ("difficulty", "threat", "importance")), MODE
        blocker.rollback()
    assert invoke(db, "issues") == baseline
    print("advisory inbox, closed payload, timeout/rejection fallback, unchanged persistent queue passed")
    server.shutdown()
