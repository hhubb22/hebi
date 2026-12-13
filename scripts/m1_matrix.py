"""Recheck host reports against one set of inputs. Missing hosts never pass."""

import argparse
from collections import Counter
import json
import math
from pathlib import Path

import verify_m1 as m1
from verify_m1 import require


def check(host, report, manifest, inputs):
    require(report["host"] == host and report["scope"] == "main" and report["mode"] == "reading",
            "wrong host, scope or mode")
    require("error" not in report and report["revisions"] == manifest["revisions"], "invalid report or pins")
    rows = {row["case"]: row for row in report["cases"]}
    require(rows.keys() == m1.MAIN.keys() and len(rows) == len(report["cases"]), "missing or repeated case")
    cases, anchors = Counter(), Counter()
    builds = set()
    failures = {}
    for key, name in m1.MAIN.items():
        row = rows[key]
        try:
            req = inputs[key]
            expected = manifest["cases"][key]
            require(row["sha256"] == req["sha256"], "different book bytes")
            require(row["status"] == "pass", row.get("error", row["status"]))
            actual = row["actual"]
            require(m1.verify_result(host, req, expected, actual) == "pass", "unverified reading")
            ms = actual.get("firstPaintMs")
            require(type(ms) in (int, float) and 0 < ms < math.inf, "missing first paint")
            size = actual.get("readBytes")
            require(type(size) is int and size == req["size"], "wrong snapshot byte count")
            builds.add(actual["build"])
            kind = name.rsplit(".", 1)[1]
            cases[kind] += 1
            anchors[kind] += len(expected["anchors"])
        except (ValueError, KeyError, TypeError, IndexError) as error:
            failures[key] = str(error)
    require(len(builds) <= 1, "mixed builds within host")
    return {"cases": dict(cases), "anchors": dict(anchors), "errors": failures,
            "status": "fail" if failures else "pass"}


def main():
    hosts = ("web", "desktop", "ios")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prepared", type=Path, required=True)
    for host in hosts:
        parser.add_argument("--" + host, type=Path, help="full report from verify_m1.py")
    args = parser.parse_args()
    manifest = json.loads(m1.MANIFEST.read_bytes(), object_pairs_hook=m1.unique_object)
    m1.validate_manifest(manifest)
    inputs = {key: m1.prepare(key, manifest["cases"][key], args.prepared, prepared=True) for key in m1.MAIN}
    for request in inputs.values():
        request["size"] = Path(request["path"]).stat().st_size
    output = {}
    for host in hosts:
        path = getattr(args, host)
        if path is None:
            output[host] = {"status": "not-run"}
            continue
        try:
            report = json.loads(path.read_bytes(), object_pairs_hook=m1.unique_object)
            output[host] = check(host, report, manifest, inputs)
        except (OSError, ValueError, TypeError, IndexError, KeyError) as error:
            output[host] = {"status": "fail", "error": str(error)}
    print(json.dumps(output, indent=2))
    return int(any(row["status"] != "pass" for row in output.values()))


if __name__ == "__main__":
    raise SystemExit(main())
