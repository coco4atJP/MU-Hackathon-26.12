#!/usr/bin/python3
"""Summarize a closed issue signal into advisory triage enums, without tools."""
import json
import sys

from model_http import config, decode, fetch_completion, plain_completion, read_bounded

SYMPTOMS = {"request-timeout", "save-failed", "navigation-failed", "visual-mismatch", "slow-response"}
RECURRENCE = {"single", "several", "many"}
DIFFICULTIES = {"small", "medium", "large", "unknown"}
LEVELS = {"low", "medium", "high", "unknown"}
SYSTEM = (
    "Estimate software issue triage from only a symptom category and recurrence bucket. "
    "Do not infer exploitability, a root cause, permissions, or actual impact. "
    "If evidence is insufficient for an estimate, choose unknown for that field. "
    'Return one JSON object {"difficulty":"small|medium|large|unknown",'
    '"threat":"low|medium|high|unknown","importance":"low|medium|high|unknown"}. '
    "Use one literal value per field, no other fields, no prose."
)


def main():
    try:
        url, headers, model = config()
        request = decode(read_bounded(sys.stdin.buffer, 4096))
        if (set(request) != {"role", "symptom", "recurrence"}
                or request["role"] != "issue-triage-v1"
                or request["symptom"] not in SYMPTOMS or request["recurrence"] not in RECURRENCE):
            return 20
    except (ValueError, OSError, KeyError, TypeError):
        return 20
    try:
        signals = {key: request[key] for key in ("symptom", "recurrence")}
        raw = fetch_completion(url, headers, {
            "model": model,
            "stream": False,
            "max_tokens": 128,
            "messages": [
                {"role": "system", "content": SYSTEM},
                {"role": "user", "content": json.dumps(signals, separators=(",", ":"))},
            ],
        }, timeout=4)
    except (ValueError, OSError, KeyError, TypeError):
        return 21
    try:
        result = decode(plain_completion(raw))
        if (set(result) != {"difficulty", "threat", "importance"}
                or result["difficulty"] not in DIFFICULTIES
                or result["threat"] not in LEVELS or result["importance"] not in LEVELS):
            return 22
        print(json.dumps({"source": "model", **result}, separators=(",", ":")))
    except (ValueError, KeyError, TypeError):
        return 22
    return 0


if __name__ == "__main__":
    sys.exit(main())
