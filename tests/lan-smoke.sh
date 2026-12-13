#!/usr/bin/env bash
# Run in an isolated Linux CI runner after creating the test IP aliases.
set -euo pipefail
base=$(mktemp -d)
pid=
trap 'if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi; rm -rf "$base"' EXIT
vm=192.168.42.20
allowed=192.168.42.21
blocked=192.168.43.21
target/debug/factory --db "$base/factory.sqlite3" collect < fixtures/example.jsonl > /dev/null
target/debug/factory --db "$base/factory.sqlite3" dashboard --port 18787 --lan-ip "$vm" --lan-cidr 192.168.42.0/24 &
pid=$!
fetch() {
  curl --noproxy '*' --max-time 3 -sS "$@"
}
base_url="http://$vm:18787"
fetch --interface "$allowed" --retry 5 --retry-connrefused --retry-delay 1 --fail "$base_url/" > "$base/index.html"
grep -q 'LAN / 集計のみ' "$base/index.html"
grep -q '2 件改善' "$base/index.html"
fetch --interface "$allowed" --fail "$base_url/api/status" | python3 -c '
import json, sys
s = json.load(sys.stdin)
assert s["policy"] == "exact-v1"
assert not {"events", "next", "feedback_ports", "issue_items"} & s.keys()
'
test "$(fetch --interface "$blocked" -o /dev/null -w '%{http_code}' "$base_url/api/status")" = 403
test "$(fetch --interface "$allowed" -H 'Host: other.invalid' -o /dev/null -w '%{http_code}' "$base_url/")" = 403
test "$(fetch --interface "$allowed" -X POST -o /dev/null -w '%{http_code}' "$base_url/api/feedback")" = 404
! fetch --connect-timeout 1 http://127.0.0.1:18787/ > /dev/null
