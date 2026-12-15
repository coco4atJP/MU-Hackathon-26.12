#!/usr/bin/python3
"""Tool-free OpenAI-compatible inference for explicit prompts and fixed basket proposals."""
import ipaddress
import json
import os
from pathlib import Path
import stat
import sys
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener

from basket_solver import RULES, witness


def read_bounded(stream, ceiling):
    value = stream.read(ceiling + 1)
    if len(value) > ceiling:
        raise ValueError("input exceeds bound")
    return value


def object_unique(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError("duplicate key")
        obj[key] = value
    return obj


def decode(data):
    return json.loads(data, object_pairs_hook=object_unique)


class NoRedirects(HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        raise ValueError("unexpected redirect")


def config():
    path = Path(os.environ["FACTORY_MODEL_CONFIG"])
    with path.open("rb") as f:
        obj = decode(read_bounded(f, 8192))
    if not isinstance(obj, dict) or not {"url", "model"} <= set(obj) <= {"url", "model", "key_file"}:
        raise ValueError("invalid configuration keys")
    url, model = obj["url"], obj["model"]
    if (not isinstance(url, str) or len(url) > 2048
            or any(ord(c) <= 32 or ord(c) >= 127 for c in url)
            or not isinstance(model, str) or not 0 < len(model) <= 256
            or any(ord(c) < 32 for c in model)):
        raise ValueError("invalid endpoint or model")
    parsed = urlsplit(url)
    if (not parsed.hostname or parsed.username is not None or parsed.password is not None
            or parsed.query or parsed.fragment or not parsed.path.endswith("/chat/completions")
            or parsed.port == 0):
        raise ValueError("invalid endpoint")
    if parsed.scheme == "http":
        if not ipaddress.ip_address(parsed.hostname).is_loopback:
            raise ValueError("cleartext is only allowed on loopback")
    elif parsed.scheme != "https":
        raise ValueError("unsupported endpoint scheme")
    headers = {"Content-Type": "application/json", "Accept": "application/json"}
    if "key_file" in obj:
        key_path = Path(obj["key_file"])
        if not key_path.is_absolute():
            key_path = path.parent / key_path
        with os.fdopen(os.open(key_path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW), "rb") as f:
            mode = os.fstat(f.fileno()).st_mode
            if not stat.S_ISREG(mode) or mode & 0o077:
                raise ValueError("credential must be a private regular file")
            key = read_bounded(f, 4096).strip().decode("ascii")
        if not key or any(ord(c) < 33 or ord(c) > 126 for c in key):
            raise ValueError("invalid credential")
        headers["Authorization"] = "Bearer " + key
    return url, headers, model


def payload(data, model):
    if set(data) == {"role", "prompt"} and data["role"] == "prompt":
        prompt = data["prompt"]
        if not isinstance(prompt, str) or not prompt.strip() or len(prompt.encode()) > 512:
            raise ValueError("invalid operator prompt")
        return {
            "model": model,
            "stream": False,
            "max_tokens": 128,
            "messages": [{"role": "user", "content": prompt}],
        }, None
    if set(data) != {"role", "reproduction", "failed", "attempted"} or data["role"] != "proposer":
        raise ValueError("only sample proposals are supported")
    witness(data["reproduction"])
    for item in data["failed"]:
        witness(item)
    choices = [rule for rule in RULES if rule not in data["attempted"]]
    if not choices:
        raise ValueError("no untried candidate")
    task = {
        "allowed_rules": choices,
        "witness": data["reproduction"],
        "independent_failures_so_far": data["failed"],
    }
    return {
        "model": model,
        "stream": False,
        "max_tokens": 256,
        "messages": [
            {"role": "system", "content": 'Select a rule for a sample basket counter. '
             'Return only one JSON object {"rule":"<allowed rule>"} with no Markdown. '
             'Each rule subtracts one, two, or the removed quantity from total, clamped to zero. '
             'Choose the most general rule that matches the evidence.'},
            {"role": "user", "content": json.dumps(task, separators=(",", ":"))},
        ],
    }, choices


def result(raw, choices):
    (choice,) = decode(raw)["choices"]
    message = choice["message"]
    if (choice.get("finish_reason") != "stop" or message.get("tool_calls")
            or message.get("function_call") or message.get("refusal")):
        raise ValueError("completion was not a plain text proposal")
    plain = message["content"]
    if choices is None:
        if not isinstance(plain, str) or not plain.strip() or len(plain.encode()) > 512:
            raise ValueError("invalid model text")
        return {"text": plain}
    obj = decode(plain)
    if not isinstance(obj, dict) or set(obj) != {"rule"} or obj["rule"] not in choices:
        raise ValueError("invalid rule")
    return obj


def main():
    try:
        url, headers, model = config()
    except (ValueError, OSError, KeyError, TypeError):
        return 20
    try:
        req, choices = payload(decode(read_bounded(sys.stdin.buffer, 4096)), model)
        request = Request(url, json.dumps(req).encode(), headers=headers)
        with build_opener(ProxyHandler({}), NoRedirects()).open(request, timeout=110) as response:
            raw = read_bounded(response, 32768)
    except (ValueError, OSError, KeyError, TypeError):
        return 21
    try:
        print(json.dumps({"source": "model", **result(raw, choices)}, separators=(",", ":")))
    except (ValueError, KeyError, TypeError):
        return 22
    return 0


if __name__ == "__main__":
    sys.exit(main())
