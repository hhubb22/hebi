"""Offline contract tests. Synthetic replies here are not host reading evidence."""

from copy import deepcopy
import json
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZIP_STORED, ZipFile

import m1_matrix
import native_results
import verify_m1 as m1


def cli(*args):
    return subprocess.run([sys.executable, "-B", m1.__file__, *args], capture_output=True)


class Fixtures(unittest.TestCase):
    def setUp(self):
        self.manifest = json.loads(m1.MANIFEST.read_bytes())
        self.cases = self.manifest["cases"]

    def test_required_books_and_counts(self):
        m1.validate_manifest(self.manifest)
        removed = self.cases.pop("offset")
        with self.assertRaisesRegex(ValueError, "case"):
            m1.validate_manifest(self.manifest)
        self.cases["offset"] = removed
        removed["anchors"].pop()
        with self.assertRaisesRegex(ValueError, "counts"):
            m1.validate_manifest(self.manifest)

    def test_duplicate_source_even_with_new_label(self):
        for key in ("rtl", "offset", "utf8"):
            manifest = deepcopy(self.manifest)
            anchors = manifest["cases"][key]["anchors"]
            anchors[1] = dict(anchors[0], id="other", text="other")
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "duplicate anchor"):
                m1.validate_manifest(manifest)

    def test_packaged_controls_and_source_ranges(self):
        with TemporaryDirectory() as tmp:
            request = m1.prepare("mini", self.cases["mini"], Path(tmp))
            with ZipFile(request["path"]) as book:
                self.assertEqual(book.infolist()[0].filename, "mimetype")
                self.assertEqual(book.infolist()[0].compress_type, ZIP_STORED)
                self.assertEqual(book.read("mimetype"), b"application/epub+zip")
                self.assertIn(b'href="moon.xhtml"', book.read("nav.xhtml"))
            self.cases["mini"]["anchors"][0]["start"][-1] -= 1
            with self.assertRaisesRegex(ValueError, "wrong range"):
                m1.check_epub(Path(request["path"]), self.cases["mini"])
        pdf = m1.two_pages()
        xref = int(pdf.split(b"startxref\n")[1].splitlines()[0])
        self.assertTrue(pdf[xref:].startswith(b"xref\n0 8\n"))
        for i, line in enumerate(pdf[xref:].splitlines()[3:10], 1):
            self.assertTrue(pdf[int(line[:10]):].startswith(f"{i} 0 obj".encode()))
        self.assertIn(b"/Count 2 /Kids [3 0 R 4 0 R]", pdf)
        streams = re.findall(rb"/Length (\d+) >>\nstream\n(.*?)endstream", pdf, re.S)
        self.assertEqual(len(streams), 2)
        for size, stream in streams:
            self.assertEqual(int(size), len(stream))
        with self.assertRaisesRegex(ValueError, "source changed"):
            m1.check_pdf(pdf + b" ", self.cases["multipage"])
        self.cases["multipage"]["anchors"][1]["origin"][1] -= 1
        with self.assertRaisesRegex(ValueError, "wrong glyph"):
            m1.check_pdf(pdf, self.cases["multipage"])

    def test_prepared_inputs_are_rechecked_without_repacking(self):
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            for key in m1.CONTROLS:
                case = self.cases[key]
                first = m1.prepare(key, case, folder)
                self.assertEqual(first, m1.prepare(key, case, folder, prepared=True))
            path = Path(first["path"])
            path.write_bytes(path.read_bytes() + b"changed")
            with self.assertRaisesRegex(ValueError, "source changed"):
                m1.prepare("multipage", self.cases["multipage"], folder, prepared=True)
            self.assertTrue(path.read_bytes().endswith(b"changed"))

    def test_native_ink_rejects_blank_or_selection_background(self):
        bar = [8, 8, 2, 2, 2, 2, 2, 2]
        stem = [2, 2, 2, 8, 8, 2, 2, 2]
        self.assertEqual(native_results.angle(bar, stem), 0)
        self.assertEqual(native_results.angle(stem, bar[::-1]), 90)
        for uniform in ([0]*8, [8]*8):
            with self.assertRaises(ValueError):
                native_results.angle(uniform, uniform)

    def test_input_check_is_not_reading(self):
        result = cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([r["status"] for r in json.loads(result.stdout)["cases"]], ["not-run"] * 2)

    def test_one_case_driver_cannot_pass_on_structure(self):
        driver = """
import hashlib, json, pathlib, sys
req = json.load(sys.stdin)
data = pathlib.Path(req['path']).read_bytes()
assert req['case'] == 'multipage' and req['actions'] == ['next', 'previous']
assert 'text' not in req['targets'][0] and 'screen' not in req
print(json.dumps(dict(case=req['case'], host='web', sha256=hashlib.sha256(data).hexdigest(),
                      status='pass', kind='structure', pages=data.count(b'/Type /Page '))))
"""
        result = cli("--case", "multipage", "--host", "web", "--driver", sys.executable, "-c", driver)
        self.assertEqual(result.returncode, 1)
        row, = json.loads(result.stdout)["cases"]
        self.assertEqual((row["status"], row["actual"]["pages"]), ("fail", 2))
        self.assertIn("not a reading result", row["error"])

    def test_matrix_rechecks_hits_and_does_not_count_stage_repeats(self):
        inputs, rows = {}, []
        for key, name in m1.MAIN.items():
            expected = self.cases[key]
            phases = m1.PHASES[Path(name).suffix[1:]]
            inputs[key] = dict(case=key, sha256="a" * 64, phases=phases, size=123)
            actual = dict(case=key, sha256="a" * 64, host="web", status="pass", kind="reading",
                          build="synthetic", frameSha256="b" * 64, firstPaintMs=1.5, readBytes=123,
                          config=dict(platform="test", backend="stub", permissions="read", input="file",
                                      viewport=[320, 240], dpr=1, font="test", color="sRGB"),
                          operation=expected["operation"], screen=expected["screen"],
                          hits={phase: deepcopy(expected["anchors"]) for phase in phases})
            rows.append(dict(case=key, sha256="a" * 64, status="pass", actual=actual))
        report = dict(mode="reading", scope="main", host="web", revisions=self.manifest["revisions"], cases=rows)

        def check():
            return m1_matrix.check("web", report, self.manifest, inputs)

        self.assertEqual(check()["anchors"], {"epub": 20, "pdf": 20})
        with self.assertRaises(ValueError):
            m1_matrix.check("ios", report, self.manifest, inputs)
        rows.append(rows[0])
        with self.assertRaises(ValueError):
            check()
        rows.pop()
        rows[-1]["actual"]["build"] = "other"
        with self.assertRaises(ValueError):
            check()
        rows[-1]["actual"]["build"] = "synthetic"
        for field, value in [("readBytes", 122), ("firstPaintMs", 0), ("firstPaintMs", float("inf"))]:
            original = rows[0]["actual"][field]
            rows[0]["actual"][field] = value
            self.assertIn("rtl", check()["errors"])
            rows[0]["actual"][field] = original
        rows[0]["actual"]["hits"]["reopen"].pop()
        self.assertEqual(check()["status"], "fail")
        self.assertIn("rtl", check()["errors"])

    def test_host_contract(self):
        # Synthesize evidence only in this test, never in the runner.
        inputs = json.loads(cli().stdout)["cases"]
        rows = [dict(case=r["case"], sha256=r["sha256"], host="ios", status="pass", kind="reading",
                     build="synthetic", frameSha256="a" * 64,
                     config=dict(platform="test", backend="stub", permissions="read", input="tap",
                                 viewport=[320, 240], dpr=1.5, font="test", color="sRGB"),
                     operation=r["expected"]["operation"], screen=r["expected"]["screen"],
                     hits={phase: deepcopy(r["expected"]["anchors"]) for phase in r["phases"]})
                for r in inputs]
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "results.json"

            def verify(replies, code=1):
                path.write_text(json.dumps(replies), encoding="utf-8")
                result = cli("--host", "ios", "--results", path)
                self.assertEqual(result.returncode, code, result.stderr)
                return result.stdout

            verify(rows, 0)
            verify(rows[:1])
            verify(rows + rows[:1])
            for status in ("not-run", "not-applicable", "fail"):
                raw = verify([dict(rows[0], status=status), rows[1]])
                self.assertEqual(json.loads(raw)["cases"][0]["status"], status)
            for change in (dict(host="desktop"), dict(sha256="f" * 64), dict(config={}),
                           dict(screen={}), dict(operation={}), dict(hits={}), dict(frameSha256="")):
                verify([dict(rows[0], **change), rows[1]])
            rows[1]["hits"]["rotate"][1] = rows[1]["hits"]["rotate"][0]
            verify(rows)


if __name__ == "__main__":
    unittest.main()
