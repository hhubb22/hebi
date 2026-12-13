"""Compare both parser modes with a pinned offline corpus using the Web reader ABI."""

import argparse
import base64
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys

from compat_inputs import external, synthetic

ROOT = Path(__file__).resolve().parents[1]
WASM = ROOT / "target/wasm32-unknown-unknown/release/examples/web_reader.wasm"
RAW = ROOT / "knowledge/data_room/raw"
MODES = ("strict", "compatible")


def expected_reply(expectation):
    reply = dict(expectation)
    status = reply.pop("status")
    diagnostic = reply.pop("diagnostic", None)
    entries = []
    if status != "normal":
        rejected = status == "expected_rejection"
        if rejected:
            reply["error"] = diagnostic["code"]
        entries.append({
            **diagnostic,
            "severity": "error" if rejected else "warning",
            "outcome": "rejected" if rejected else status,
        })
    return {**reply, "diagnostics": {"entries": entries, "truncated": False}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--external", action="store_true", help="require all pinned public inputs")
    parser.add_argument("--browser", action="store_true", help="also check the default reader in Chromium")
    args = parser.parse_args()
    manifest = json.loads((ROOT / "scripts/compat.json").read_text(encoding="utf-8"))
    before = json.loads((ROOT / "scripts/compat-before.json").read_text(encoding="utf-8"))
    cases = manifest["cases"]
    generated = synthetic()
    if not cases or set(generated) != {k for k, v in cases.items() if v["source"] == "synthetic"}:
        raise SystemExit("Missing or unlisted synthetic inputs")
    for key, item in before["observations"].items():
        if cases[key]["sha256"] != item["sha256"]:
            raise SystemExit(f"Historical input changed: {key}")

    rows, requests = [], []
    for key, case in cases.items():
        if case["source"] not in manifest["sources"] or not case["version"] or not case["group"]:
            raise SystemExit(f"Incomplete metadata: {key}")
        if key in generated:
            data = generated[key]
        elif args.external:
            data = external(RAW / case["path"])
        else:
            rows.extend(dict(id=key, mode=m, status="not_run", reason="external") for m in MODES)
            continue
        if sha256(data).hexdigest() != case["sha256"]:
            raise SystemExit(f"Input hash mismatch: {key}")
        for mode in MODES:
            requests.append(dict(id=key, mode=mode, data=base64.b64encode(data).decode(),
                                 checkToc="navigation" in manifest["expected"][case[mode]]))

    results = subprocess.check_output(
        ["node", "scripts/compat.mjs", str(WASM)], cwd=ROOT, input=json.dumps(requests).encode()
    ).splitlines()
    for line, request in zip(results, requests, strict=True):
        observation = json.loads(line)
        key, mode = request["id"], request["mode"]
        expectation = manifest["expected"][cases[key][mode]]
        expected = dict(id=key, mode=mode, **expected_reply(expectation))
        if observation == expected:
            status = expectation["status"]
        else:
            status = "unexpected_failure"
            print(f"{key} {mode}: expected {expected}, got {observation}", file=sys.stderr)
        rows.append(dict(id=key, mode=mode, status=status, sha256=cases[key]["sha256"],
                         observed=observation))

    counts = Counter(row["status"] for row in rows)
    report = {
        "host": manifest["host"], "access": manifest["access"],
        "node": subprocess.check_output(["node", "-v"], text=True).strip(),
        "wasmSha256": sha256(WASM.read_bytes()).hexdigest(),
        "counts": counts, "results": rows,
    }
    if args.browser:
        inputs = [r for r in requests if r["mode"] == "compatible"]
        report["browser"] = json.loads(subprocess.check_output(
            ["node", "scripts/compat_browser.mjs"], cwd=ROOT, input=json.dumps(inputs).encode()
        ))
    print(json.dumps(report, indent=2))
    print(dict(counts), file=sys.stderr)
    if counts["unexpected_failure"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
