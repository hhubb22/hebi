"""Check pinned M1 inputs, optionally run or verify one host's reading evidence."""

import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
import xml.dom.minidom as dom
import xml.etree.ElementTree as ET
from zipfile import ZipFile

from verify_m0 import EPUB, PDF, ROOT, package

sys.path.insert(0, str(ROOT / "tests/fixtures/m1"))
from controls import mini_epub, two_pages


MANIFEST = Path(__file__).with_name("m1.json")
# Independent of the manifest: removing or substituting a required book must fail.
MAIN = {
    "rtl": "pkg-spine-progression_rtl.epub",
    "writing": "css-epub-writing-mode.epub",
    "orientation": "css-epub-text-orientation.epub",
    "font": "cnt-css-fonts_ot.epub",
    "simple": "Simple PDF 2.0 file.pdf",
    "offset": "PDF 2.0 with offset start.pdf",
    "incremental": "PDF 2.0 via incremental save.pdf",
    "annotation": "PDF 2.0 UTF-8 string and annotation.pdf",
    "utf8": "pdf20-utf8-test.pdf",
}
CONTROLS = {"mini": "mini.epub", "multipage": "two-pages.pdf"}
PHASES = {
    "epub": ["initial", "fontSize", "viewport", "fontLoad", "reopen"],
    "pdf": ["initial", "zoom", "rotate", "reopen"],
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique_object(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "duplicate JSON key")
    return obj


def location(anchor):
    # Do not count changed labels, IDs or measured coordinates as new positions.
    if "occurrence" in anchor:
        offsets = [anchor["occurrence"], *anchor["start"], *anchor["end"]]
        require(all(type(v) is int and v >= 0 for v in offsets), "invalid EPUB position")
        return anchor["occurrence"], tuple(anchor["start"]), tuple(anchor["end"])
    if "glyphs" in anchor:
        return anchor["page"], anchor["stream"], anchor.get("mcid"), tuple(anchor["glyphs"])
    for key in ("quad", "xyz", "bbox"):
        if key in anchor:
            return anchor["page"], key, tuple(anchor[key])
    raise ValueError("missing content location")


def validate_manifest(manifest):
    cases = manifest["cases"]
    files = MAIN | CONTROLS
    require({k: c["file"] for k, c in cases.items()} == files, "missing or unexpected case")
    counts = {"epub": 0, "pdf": 0}
    for fmt in counts:
        require(re.fullmatch("[0-9a-f]{40}", manifest["revisions"][fmt]), f"missing {fmt} revision")
    for key, case in cases.items():
        require(re.fullmatch("[0-9a-f]{64}", case["sourceSha256"]), f"{key}: missing pin")
        require(case["actions"] and case["screen"] and case["operation"], f"{key}: no reading criteria")
        anchors = case["anchors"]
        require(anchors and all(a["text"] for a in anchors), f"{key}: no content")
        require(len({location(a) for a in anchors}) == len(anchors), f"{key}: duplicate anchor")
        if key in MAIN:
            counts[case["file"].split(".")[-1]] += len(anchors)
    require(counts == {"epub": 20, "pdf": 20}, f"wrong anchor counts: {counts}")


def epub_quote(root, anchor):
    # The two cross-node ranges span adjacent text nodes (paragraphs or inline emphasis).
    def endpoint(path):
        node = root
        for i in path[:-1]:
            node = node.childNodes[i]
        raw = node.data.encode("utf-16-le")
        pos = 2 * path[-1]
        require(0 <= pos <= len(raw), "invalid UTF-16 offset")
        return node, raw, pos

    first, left, start = endpoint(anchor["start"])
    last, right, end = endpoint(anchor["end"])
    if first is last:
        return left[start:end].decode("utf-16-le")
    inline = first.nextSibling is last.parentNode
    if not inline:
        sibling = first.parentNode.nextSibling
        while sibling and sibling.nodeType == dom.Node.TEXT_NODE and not sibling.data.strip():
            sibling = sibling.nextSibling
        require(sibling is last.parentNode, "non-adjacent source range")
    separator = "" if inline else "\n"
    return left[start:].decode("utf-16-le") + separator + right[:end].decode("utf-16-le")


def check_epub(path, case):
    with ZipFile(path) as book:
        # Pin source members independently of zlib version and Git line endings.
        digest = hashlib.sha256()
        for name in sorted(book.namelist()):
            data = book.read(name)
            if name.endswith((".xhtml", ".opf", ".xml")):
                data = data.replace(b"\r\n", b"\n")
            digest.update(name.encode() + b"\0" + hashlib.sha256(data).digest())
        require(digest.hexdigest() == case["sourceSha256"], f"{path.name}: source changed")
        container = ET.fromstring(book.read("META-INF/container.xml"))
        opf = container.find(".//{*}rootfile").attrib["full-path"]
        doc = ET.fromstring(book.read(opf))
        items = {e.get("id"): e.get("href") for e in doc.findall(".//{*}item")}
        spine = [(Path(opf).parent / items[e.get("idref")]).as_posix()
                 for e in doc.findall(".//{*}itemref")]
        for a in case["anchors"]:
            resource = spine[a["occurrence"]]
            root = dom.parseString(book.read(resource)).documentElement
            require(epub_quote(root, a) == a["text"], f"{resource}: wrong range {a}")


def pdf_string(obj, field):
    literal, hex_value = re.search(rb"/" + field + rb"\s+(?:\((.*?)\)|<(.*?)>)", obj).groups()
    if hex_value:
        value = bytes.fromhex(hex_value.decode())
    else:
        value = re.sub(rb"\\([0-7]{3})", lambda m: bytes([int(m[1], 8)]), literal)
    return value.decode("utf-8-sig")


def check_pdf(data, case):
    # Only the pinned, plain source objects below, not a general PDF parser.
    require(hashlib.sha256(data).hexdigest() == case["sourceSha256"], "PDF source changed")
    objects = {int(i): obj for i, obj in re.findall(rb"(?m)^(\d+) 0 obj\s+(.*?)endobj", data, re.S)}
    screen = case["screen"]
    if "title" in screen:
        require(pdf_string(objects[2], b"Title") == screen["title"], "wrong document title")
    for a in case["anchors"]:
        page = objects[a["page"]]
        if "annotation" in a:
            obj = objects[a["annotation"]]
            quad = re.search(rb"/QuadPoints\s*\[(.*?)\]", obj)[1]
            require(b"/Annots [2 0 R]" in page and list(map(int, quad.split())) == a["quad"], "wrong quad")
            text = pdf_string(obj, b"Contents")
        elif "outline" in a:
            obj = objects[a["outline"]]
            dest = re.search(rb"/Dest \[ (\d+) 0 R /XYZ (.*?) \]", obj)
            require(int(dest[1]) == a["page"] and list(map(int, dest[2].split())) == a["xyz"], "wrong XYZ")
            text = pdf_string(obj, b"Title")
        elif "structure" in a:
            obj = objects[a["structure"]]
            matrix = re.search(rb"([\d.]+) 0 0 ([\d.]+) (\d+) (\d+) cm\s+/Im0 Do", objects[15])
            w, h, x, y = map(float, matrix.groups())
            require([x, y, x+w, y+h] == a["bbox"] and b"/Pg 12 0 R" in obj and a["page"] == 12
                    and a["mcid"] == 4 and pdf_string(obj, b"Alt") == a["alt"], "wrong figure")
            text = pdf_string(obj, b"ActualText")
        else:
            stream = objects[a["stream"]]
            ref = f"{a['stream']} 0 R".encode()
            require(ref in re.search(rb"/Contents ([^\r\n]+)", page)[1], "wrong page stream")
            if "mcid" in a:
                stream = stream.split(f"/MCID {a['mcid']} ".encode())[1].split(b"EMC")[0]
            m = re.search(rb"([\d.]+) ([\d.]+) Td\s+\[?\((.*?)\)\]? T[jJ]", stream)
            x, y, line = float(m[1]), float(m[2]), m[3].decode()
            start, end = a["glyphs"]
            if start:
                # All nonzero starts use F1 24 Tf and /FirstChar 33. Space uses MissingWidth.
                widths = list(map(int, objects[8].strip().strip(b"[]").split()))
                space = int(re.search(rb"/MissingWidth (\d+)", objects[9])[1])
                x += 0.024 * sum(space if c == " " else widths[ord(c)-33] for c in line[:start])
            require(0 <= start < end <= len(line) and [round(x, 3), y] == a["origin"], f"wrong glyph: {a}")
            require(screen.get("text", line) == line, "wrong text stream")
            text = line[start:end]
        require(text == a["text"], f"wrong PDF quote: {a}")


def prepare(key, case, folder, *, prepared=False):
    path = folder / case["file"]
    if prepared:
        if path.suffix == ".epub":
            check_epub(path, case)
        else:
            check_pdf(path.read_bytes(), case)
    elif path.suffix == ".epub":
        source = EPUB / path.stem
        if key == "mini":
            source = folder / "mini"
            mini_epub(source)
        package(source, path)
        check_epub(path, case)
    else:
        data = two_pages() if key == "multipage" else (PDF / path.name).read_bytes()
        check_pdf(data, case)
        path.write_bytes(data)
    return {
        "case": key, "path": str(path), "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
        "actions": case["actions"], "phases": PHASES[path.suffix[1:]],
        "targets": [{k: v for k, v in a.items() if k not in ("text", "alt", "origin", "quad", "bbox", "xyz")}
                    for a in case["anchors"]],
    }


def verify_result(host, request, expected, actual):
    require(actual["host"] == host and actual["case"] == request["case"], "wrong host or case")
    require(actual["sha256"] == request["sha256"], "wrong input digest")
    status = actual["status"]
    if status in ("not-run", "not-applicable", "fail"):
        return status
    require(status == "pass" and actual["kind"] == "reading", "not a reading result")
    config = actual["config"]
    fields = ("platform", "backend", "permissions", "input", "font", "color")
    for value in [actual["build"]] + [config[k] for k in fields]:
        require(isinstance(value, str) and value.strip(), "incomplete build/config")
    dimensions = [*config["viewport"], config["dpr"]]
    require(len(dimensions) == 3 and all(type(v) in (int, float) and math.isfinite(v) and v > 0
                                         for v in dimensions), "invalid viewport or DPR")
    require(re.fullmatch("[0-9a-f]{64}", actual["frameSha256"]), "missing frame digest")
    for key in ("screen", "operation"):
        require(actual[key] == expected[key], f"wrong {key}")
    for phase in request["phases"]:
        hits = actual["hits"][phase]
        require(len(hits) == len(expected["anchors"]), f"wrong {phase} hit count")
        for i, (hit, anchor) in enumerate(zip(hits, expected["anchors"])):
            require(hit == anchor, f"wrong {phase} hit {i}")
    return "pass"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    scope = parser.add_mutually_exclusive_group()
    scope.add_argument("--external", action="store_true", help="all nine pinned external books instead of the controls")
    scope.add_argument("--case", choices=MAIN | CONTROLS)
    parser.add_argument("--prepared", type=Path, help="check existing native test inputs instead of repacking")
    parser.add_argument("--host", choices=("web", "ios", "desktop"))
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--results", type=Path, help="verify a JSON array of host results")
    mode.add_argument("--driver", nargs=argparse.REMAINDER, help="run a command per case with a JSON request on stdin")
    args = parser.parse_args()
    if args.driver == [] or bool(args.host) != bool(args.driver or args.results):
        parser.error("supply --host with --driver COMMAND or --results FILE")
    manifest = json.loads(MANIFEST.read_bytes(), object_pairs_hook=unique_object)
    validate_manifest(manifest)
    keys = [args.case] if args.case else list(MAIN if args.external else CONTROLS)
    results = {}
    if args.results:
        rows = json.loads(args.results.read_bytes(), object_pairs_hook=unique_object)
        results = {row["case"]: row for row in rows}
        require(len(rows) == len(results) and results.keys() <= set(keys), "duplicate or unexpected case result")
    report = {"scope": "single" if args.case else "main" if args.external else "controls",
              "mode": "reading" if args.host else "inputs", "revisions": manifest["revisions"],
              "host": args.host, "cases": []}
    with TemporaryDirectory(prefix="hebi-m1-") as tmp:
        for key in keys:
            case = manifest["cases"][key]
            row = {"case": key, "expected": case, "actual": None, "status": "not-run"}
            report["cases"].append(row)
            try:
                request = prepare(key, case, args.prepared or Path(tmp), prepared=args.prepared is not None)
                row.update(sha256=request["sha256"], phases=request["phases"])
                if args.driver:
                    request["host"] = args.host
                    run = subprocess.run(args.driver, input=json.dumps(request).encode(),
                                         stdout=subprocess.PIPE, check=True)
                    results[key] = json.loads(run.stdout, object_pairs_hook=unique_object)
                if key in results:
                    row["actual"] = results[key]
                    row["status"] = verify_result(args.host, request, case, results[key])
            except (OSError, ValueError, KeyError, TypeError, IndexError, subprocess.CalledProcessError) as error:
                row.update(status="fail", error=str(error))
    builds = {r["actual"]["build"] for r in report["cases"] if r["status"] == "pass"}
    if len(builds) > 1:
        report["error"] = "mixed builds"
    print(json.dumps(report, indent=2))
    required = "pass" if args.host else "not-run"
    return int("error" in report or any(r["status"] != required for r in report["cases"]))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, KeyError, ValueError, TypeError) as error:
        sys.exit(f"M1: {error}")
