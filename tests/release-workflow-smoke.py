"""Run the privileged workflow step against an offline fake GitHub CLI."""
import hashlib
import json
import os
import pathlib
import subprocess
import tempfile

SHA = "a" * 40
VERSION = "factory-v0.1.0"
ASSET = "factory-linux-x86_64.tar.gz"
PAYLOAD = b"tested bytes\n"
DIGEST = hashlib.sha256(PAYLOAD).hexdigest()


def production_script():
    # The shipped workflow is the source of truth. Do not maintain a duplicate
    # publisher in the test or pull in a YAML dependency just for the runner.
    text = (
        pathlib.Path(__file__).resolve().parents[1]
        / ".github/workflows/factory-release.yml"
    ).read_text()
    _, step = text.rsplit("      - name: Publish the exact verified bytes\n", 1)
    _, script = step.split("        run: |\n", 1)
    assert script and all(not line or line.startswith("          ") for line in script.splitlines())
    return "\n".join(line[10:] for line in script.splitlines()) + "\n"


FAKE = """#!/usr/bin/python3
import json, os, pathlib, sys
p = pathlib.Path(os.environ["MOCK_GH_STATE"])
s = json.loads(p.read_text())
a = sys.argv[1:]
version = os.environ["VERSION"]
sha = os.environ["GITHUB_SHA"]
digest = os.environ["DIGEST"]
endpoint = next((x for x in a if x.startswith("repos/")), None)
if a[0] == "release":
    if a[1] == "create":
        assert "--draft" in a and "--verify-tag" in a and s["release"] is None
        s["release"] = dict(id=42, tag_name=version, draft=True, html_url="https://example.invalid/release")
    elif a[1] == "upload":
        assert s["release"]["draft"] and not s["assets"]
        s["assets"] = [dict(name=a[-1], digest="sha256:" + digest, state="uploaded")]
    else:
        raise AssertionError(a)
    s["writes"].append(a[1])
elif a[0] == "api":
    if "/matching-refs/tags/" in endpoint:
        refs = [{"ref": "refs/tags/" + version, "object": {"type": "commit", "sha": s["tag"]}}] if s["tag"] else []
        print(json.dumps(refs))
    elif endpoint.endswith("/git/refs"):
        assert "--method" in a and "POST" in a and "sha=" + sha in a
        s["tag"] = sha
        s["writes"].append("tag")
        print("commit:" + sha)
    elif "/releases?" in endpoint:
        assert "--paginate" in a and "--slurp" in a
        print(json.dumps([[s["release"]] if s["release"] else []]))
    elif endpoint.endswith("/assets"):
        print(json.dumps(s["assets"]))
    elif endpoint.endswith("/42") and "PATCH" in a:
        assert "draft=false" in a and s["release"]["draft"]
        s["release"]["draft"] = False
        s["writes"].append("publish")
        print(s["release"]["html_url"])
    elif endpoint.endswith("/42"):
        assert not s["release"]["draft"]
        print(s["release"]["html_url"])
    else:
        raise AssertionError(a)
else:
    raise AssertionError(a)
p.write_text(json.dumps(s))
"""


def trial():
    with tempfile.TemporaryDirectory() as directory:
        tmp = pathlib.Path(directory)
        candidate = tmp / "candidate"
        candidate.mkdir()
        asset = candidate / ASSET
        asset.write_bytes(PAYLOAD)
        (candidate / "commit.txt").write_text(SHA + "\n")
        (candidate / "version.txt").write_text(VERSION + "\n")
        fake = tmp / "gh"
        fake.write_text(FAKE)
        fake.chmod(0o755)
        state = tmp / "gh-state"
        state.write_text(json.dumps(dict(tag=None, release=None, assets=[], writes=[])))
        env = {**os.environ, "PATH": f"{tmp}:{os.environ['PATH']}", "MOCK_GH_STATE": str(state),
               "GH_REPO": "fixture/product", "GITHUB_SHA": SHA, "VERSION": VERSION, "DIGEST": DIGEST}
        script = production_script()

        def run(expected, **overrides):
            result = subprocess.run(["bash", "-c", script], cwd=tmp, env={**env, **overrides},
                                    capture_output=True, text=True, timeout=15)
            assert (result.returncode == 0) == expected, result.stdout + result.stderr
            return json.loads(state.read_text())

        # Validation failures cause no tag, draft or asset writes.
        assert run(False, VERSION="not-a-version")["writes"] == []
        asset.write_bytes(b"wrong bytes")
        assert run(False)["writes"] == []
        asset.write_bytes(PAYLOAD)
        old = json.loads(state.read_text())
        state.write_text(json.dumps({**old, "tag": "b" * 40}))
        assert run(False)["writes"] == []
        state.write_text(json.dumps(old))

        live = run(True)
        assert live["writes"] == ["tag", "create", "upload", "publish"]
        assert run(True) == live
        # A partially completed publication resumes, but a conflicting asset
        # never gets overwritten or made public.
        draft = {**live, "release": {**live["release"], "draft": True}, "writes": []}
        conflict = {**draft, "assets": [{**live["assets"][0], "digest": "sha256:" + "0" * 64}]}
        state.write_text(json.dumps(conflict))
        assert run(False) == conflict
        state.write_text(json.dumps(draft))
        assert run(True)["writes"] == ["publish"]


if __name__ == "__main__":
    trial()
    print("Release command smoke: byte and tag guard, replay, draft recovery, conflict rejection")
