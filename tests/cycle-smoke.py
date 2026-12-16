"""Run the real cycle and monitor binaries against disposable notes products."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "examples/closed-loop"))
import demo

FACTORY = ROOT / "target/debug/factory"
MONITOR = FACTORY.with_name("factory-monitor")


class Cycle(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="cycle-smoke-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.repo = demo.setup(self.root)
        self.control = self.root / "control"
        self.config = self.root / "loop.json"
        self.base = self.head()

    def head(self):
        return demo.git(self.repo, "rev-parse", demo.BRANCH)

    def cli(self, *args):
        cmd = [FACTORY, "--db", self.root / "factory.sqlite3", *args]
        return json.loads(subprocess.check_output(cmd, cwd=self.root, timeout=45))

    def tick(self):
        return self.cli("cycle", "--config", self.config, "--once")

    def test_product_and_swarm_approvals_are_distinct_and_rollback_persists(self):
        (self.control / "policy.toml").write_text("auto_product = false\nauto_swarm = false\n")
        approval = self.control / "approval"
        self.assertEqual(self.tick()["delivery"]["state"], "review-rejected")
        pending = self.tick()
        receipt = pending["delivery"]["receipt"]
        self.assertEqual(receipt["status"], "needs-approval")
        self.assertEqual(pending["summary"]["attempts"], 2)
        self.assertEqual(self.head(), self.base)

        # A validly shaped approval from another candidate cannot release this job.
        approval.write_text("0" * 64)
        self.assertIsNone(self.tick()["delivery"])
        job, = self.cli("cycle-status")["jobs"]
        self.assertEqual(job["state"], "waiting")
        self.assertEqual(job["receipt"], receipt)
        self.assertEqual(self.head(), self.base)

        # Re-verify the second proposal without consuming a third attempt.
        approval.write_text(receipt["digest"])
        result = self.tick()
        merged = result["delivery"]
        self.assertEqual(merged["receipt"]["digest"], receipt["digest"])
        self.assertEqual(merged["receipt"]["reason"], "operator-approved")
        self.assertEqual(merged["state"], "merged")
        self.assertEqual(result["summary"]["attempts"], 2)
        self.assertEqual(self.head(), receipt["head"])
        swarm, = result["changes"]
        self.assertEqual((swarm["target"], swarm["status"]), ("swarm", "needs-approval"))
        self.assertNotEqual(swarm["digest"], receipt["digest"])
        self.assertEqual(self.tick()["summary"]["swarm_version"], 0)

        approval.write_text(swarm["digest"])
        promoted = self.tick()
        self.assertEqual(promoted["summary"]["swarm_version"], 1)
        self.assertEqual(promoted["changes"][0]["reason"], "operator-approved")
        self.assertEqual(promoted["summary"]["pending"], 0)
        (self.control / "rollback").write_text(swarm["digest"])
        self.assertEqual(self.tick()["reverted"]["digest"], swarm["digest"])
        again = self.tick()
        self.assertIsNone(again["reverted"])
        self.assertEqual(again["summary"]["swarm_version"], 2)
        self.assertEqual(self.head(), receipt["head"])

        # A real recurrence must now start with the original persona.
        regression = demo.git(self.repo, "commit-tree", "main^{tree}", "-p", self.head(),
                              "-m", "Reintroduce note loss after routing rollback")
        demo.git(self.repo, "update-ref", "refs/heads/" + demo.BRANCH, regression, self.head())
        retried = self.tick()["delivery"]
        self.assertEqual((retried["persona"], retried["state"]), ("frontend", "review-rejected"))
        self.assertEqual(self.head(), regression)

    def test_false_alarm_in_negative_control_vetoes_probe(self):
        # Replace the candidate only. The operator's saved expected outcomes stay fixed.
        (self.root / "probe.py").write_text(
            '#!/usr/bin/env python3\nprint(\'{"finding":true}\')\n'
        )
        config = json.loads(self.config.read_text())
        config["probes"] = config["probes"][:1]
        config["routes"] = []
        demo.write_json(self.config, config)
        result = self.tick()
        change, = result["changes"]
        self.assertEqual((change["fixed"], change["regressions"]), (1, 1))
        self.assertEqual((change["target"], change["status"]), ("feedback", "blocked"))
        (self.control / "approval").write_text(change["digest"])
        self.assertEqual(self.tick()["summary"]["feedback_version"], 0)
        self.assertEqual(self.head(), self.base)

    def test_watch_requires_unexpired_permission(self):
        pulse = self.root / "heartbeat.json"
        permit = self.root / "permit.json"
        config = json.loads(self.config.read_text())
        config["watch"] = {"heartbeat": str(pulse), "permit": str(permit)}
        demo.write_json(self.config, config)

        def publish():
            args = [MONITOR, "watch", "--once", "--control", self.control,
                    "--heartbeat", pulse, "--permit", permit, "--poll", "30"]
            emitted = json.loads(subprocess.check_output(args, cwd=self.root, timeout=10))
            self.assertEqual(emitted, json.loads(permit.read_text()))
            return emitted

        def paused():
            summary = self.tick()["summary"]
            self.assertEqual(summary["state"], "paused")
            self.assertEqual((summary["findings"], summary["attempts"]), (0, 0))
            self.assertEqual(self.head(), self.base)

        paused()  # First sweep creates a heartbeat but cannot grant its own permit.
        self.assertFalse(permit.exists())
        self.assertFalse(json.loads(pulse.read_text())["busy"])
        issued = publish()
        self.assertEqual(issued["status"], "allow")
        # Keep the 'allow' decision, move its window into the past without a sleep.
        demo.write_json(permit, dict(issued, issued_at=1, expires_at=2))
        paused()
        self.assertEqual(publish()["status"], "allow")
        first = self.tick()
        self.assertEqual(first["delivery"]["state"], "review-rejected")
        self.assertEqual(first["summary"]["feedback_version"], 1)
        self.assertEqual(self.tick()["summary"]["merges"], 1)
        self.assertNotEqual(self.head(), self.base)


if __name__ == "__main__":
    unittest.main()
