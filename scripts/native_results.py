"""Measure native pixels and validate complete host results, without expected geometry as input."""

import argparse
import hashlib
import json
import math
from pathlib import Path
import struct
from zipfile import ZipFile

import verify_m1 as m1
from verify_m1 import require


def angle(rows, cols):
    # Both sample glyphs have a top bar. Measure ink on the top and right edges.
    def trim(line):
        indices = [i for i, value in enumerate(line) if value > 0]
        require(len(indices) >= 5, "no measurable glyph")
        return line[indices[0]:indices[-1] + 1]

    rows, cols = trim(rows), trim(cols)
    top = max(rows[:math.ceil(len(rows) / 4)]) / len(cols)
    right = max(cols[math.floor(len(cols) * .75):]) / len(rows)
    require(max(top, right) >= .5 and abs(top - right) >= .12, f"ambiguous ink {top}, {right}")
    return 0 if top > right else 90


def paths(data, width, height, matrix):
    scale, _, _, _, _, bottom = matrix
    require(len(data) == width * height * 4 and scale > 0, "bad initial surface")

    def pixel(x, y):
        require(0 <= x < width and 0 <= y < height, "pixel outside surface")
        at = 4 * (int(y) * width + int(x))
        return data[at:at+3]

    black = bytes(3)
    xs = [x for x in range(width) if pixel(x, bottom - 280 * scale) == black]
    ys = [y for y in range(int(bottom / 2)) if pixel(151 * scale, y) == black]
    x, y = (xs[0] + xs[-1] + 1) / 2, (ys[0] + ys[-1] + 1) / 2
    start = next(i for i in range(height) if pixel(x, i) == black)
    runs = [i for i in range(xs[0] - 2, width)
            if (pixel(i, y) == black) != (pixel(i - 1, y) == black)]
    # Ignore antialiasing and measure the interior bounded by the one-unit stroke.
    blue = b"\x80\xbf\xff"
    xblue = [i for i in range(width) if pixel(i, bottom - 325 * scale) == blue]
    yblue = [i for i in range(height) if pixel(215 * scale, i) == blue]

    def sample(x, y):
        return pixel(x * scale, bottom - y * scale)

    gray = b"\xb3" * 3
    def nearest(n):
        return math.floor(n / scale + 0.5)

    # Recover stroke centers in device coordinates. At 1x a half-pixel
    # boundary belongs to the following pixel on both device axes.
    def edge(start):
        return math.floor((start - scale / 2) / scale + 0.5)

    left, top = edge(xblue[0]), edge(yblue[0])
    right = nearest(xblue[-1] + 1 + scale / 2)
    base = nearest(yblue[-1] + 1 + scale / 2)

    return dict(line=list(map(nearest, (x, bottom-y, x, bottom-start))),
                dash=[nearest(runs[3]-runs[2]), nearest(runs[4]-runs[3])],
                blueRect=[left, nearest(bottom)-base, right-left, base-top],
                grayCurve=sample(350, 366) == gray and sample(310, 366) == b"\xff"*3 and sample(310, 321) == gray)


def painted_font(path, family):
    # A single packaged font plus a measured fallback difference identifies the member.
    require("Franky Toys" in family, "missing painted font")
    with ZipFile(path) as book:
        name, = [n for n in book.namelist() if n.lower().endswith((".otf", ".ttf"))]
        data = book.read(name)
    tables = [data[i:i+4] for i in range(12, 12 + 16*struct.unpack_from(">H", data, 4)[0], 16)]
    outlines, = [t for t in tables if t in (b"glyf", b"CFF ", b"CFF2")]
    return dict(paintedFont=name, outlines=outlines.decode())


def collect(folder, inputs, host):
    manifest = json.loads(m1.MANIFEST.read_bytes(), object_pairs_hook=m1.unique_object)
    m1.validate_manifest(manifest)
    results = []
    failed = False
    builds = set()
    for key, filename in m1.MAIN.items():
        case = manifest["cases"][key]
        request = m1.prepare(key, case, inputs, prepared=True)
        try:
            row = json.loads((folder / f"{key}.json").read_bytes(), object_pairs_hook=m1.unique_object)
            actual = hashlib.sha256((folder / f"{key}.png").read_bytes()).hexdigest()
            require(row["frameSha256"] == actual, "frame file changed")
            if key == "orientation":
                values = [angle(*pair) for pair in row["ink"]]
                row["screen"]["glyphDegrees"] = [values[i:i+2] for i in range(0, len(values), 2)]
            if key == "font":
                row["screen"].update(painted_font(inputs / filename, row["family"]))
            if key == "simple":
                row["screen"].update(paths((folder / "simple.rgba").read_bytes(), *row["raster"]))
            require(m1.verify_result(host, request, case, row) == "pass", "reading not passed")
            require(math.isfinite(row["firstPaintMs"]) and row["firstPaintMs"] > 0, "missing first paint")
            builds.add(row["build"])
            print(f'{host} {key}: {len(case["anchors"])} anchors x {len(request["phases"])} phases')
        except (OSError, StopIteration, ValueError, KeyError, TypeError, IndexError) as e:
            print(f"{host} {key} failed: {e}")
            row = dict(case=key, host=host, sha256=request["sha256"], status="fail", error=str(e))
            failed = True
        results.append(row)
    (folder / "results.json").write_text(json.dumps(results, indent=2), encoding="utf-8")
    require(not failed and len(builds) == 1, "failed, missing or mixed native results")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", choices=("desktop", "ios"))
    parser.add_argument("inputs", type=Path)
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()
    collect(args.folder, args.inputs, args.host)
