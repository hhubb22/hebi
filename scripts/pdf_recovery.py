"""Replay synthetic PDF revisions in Hebi and optionally three reference readers."""

import argparse
import base64
from contextlib import closing
from hashlib import sha256
import json
from pathlib import Path
import struct
import subprocess

from compat_inputs import pdf
from verify_compat import MODES, ROOT, WASM


def start(data, offset):
    return data + f"startxref\n{offset}\n%%EOF\n".encode()


def row(kind, value, number=0):
    return struct.pack(">BIH", kind, value, number)


def stream(number, fields, payload):
    return (f"{number} 0 obj\n<<{fields}/Length {len(payload)}>>\nstream\n".encode()
            + payload + b"\nendstream\nendobj\n")


def compressed(index=0):
    data = b"%PDF-2.0\n%\xe2\xe3\xcf\xd3\n"
    rows = row(0, 0, 65535)
    for obj in (b"1 0 obj\n<</Type/Catalog/Pages 2 0 R>>\nendobj\n",
                b"2 0 obj\n<</Type/Pages/Count 1/Kids[3 0 R]>>\nendobj\n"):
        rows += row(1, len(data))
        data += obj
    rows += row(2, 5, index) + row(1, len(data))
    data += stream(4, "", b"10 20 30 40 re f")
    rows += row(1, len(data))
    data += stream(5, "/Type/ObjStm/N 1/First 4",
                   b"3 0 <</Type/Page/Parent 2 0 R/MediaBox[0 0 80 100]/Resources<<>>/Contents 4 0 R>>")
    rows += row(1, len(data))
    return start(data + stream(6, "/Type/XRef/Size 7/Root 1 0 R/W[1 4 2]", rows), len(data))


def update(base, hybrid=False):
    # Change both the leaf reference and width so stale success is observable.
    pages = len(base)
    data = base + b"2 0 obj\n<</Type/Pages/Count 1/Kids[5 0 R]>>\nendobj\n"
    page = len(data)
    data += b"5 0 obj\n<</Type/Page/Parent 2 0 R/MediaBox[0 0 120 100]/Resources<<>>/Contents 4 0 R"
    if hybrid:
        data += b"/CropBox 6 0 R"
    data += b">>\nendobj\n"
    table = f"xref\n2 1\n{pages:010} 00000 n\r\n5 1\n{page:010} 00000 n\r\n"
    size, extra = 6, ""
    if hybrid:
        objstm = len(data)
        data += stream(7, "/Type/ObjStm/N 1/First 4", b"6 0 [0 0 70 100]")
        xref = len(data)
        data += stream(8, "/Type/XRef/Size 9/Index[6 1]/W[1 4 2]/Filter/ASCII85Decode",
                       base64.a85encode(row(2, 7)) + b"~>")
        table += f"7 2\n{objstm:010} 00000 n\r\n{xref:010} 00000 n\r\n"
        size, extra = 9, f"/XRefStm {xref}"
    prev = base.index(b"xref\n")
    trailer = f"trailer\n<</Size {size}/Root 1 0 R/Prev {prev}{extra}>>\n"
    return start(data + (table + trailer).encode(), len(data))


def cases():
    base = pdf()
    offset = base.index(b"xref\n")
    prefix = base.split(b"startxref")[0]
    modern = pdf("2.0")
    latest = update(base)
    previous = f"/Prev {offset}".encode()
    current = latest.rindex(b"\nxref\n") + 1
    return {
        "table17": base,
        "table20": modern,
        "offset20": b" " * 656 + modern,
        "stream20": compressed(),
        "update17": latest,
        "hybrid17": update(base, hybrid=True),
        "nul": base + b"\0",
        "early": start(prefix, offset - 1),
        "late": start(prefix, offset + 1),
        "early20": start(modern.split(b"startxref")[0], modern.index(b"xref\n") - 1),
        "bad-index20": compressed(index=1),
        "bad-row": base.replace(b"00000 n\r\n", b"00000 ?\r\n", 1),
        "bad-prev": latest.replace(previous, b"/Prev 999999"),
        "cycle": latest.replace(previous, f"/Prev {current}".encode()),
        "stale": start(latest[:latest.rindex(b"startxref")], offset),
    }


def references(files, pdfjs):
    import pymupdf
    import pypdfium2 as pdfium

    proc = subprocess.run(
        ["node", "scripts/pdf_recovery.mjs", str(pdfjs.resolve())], cwd=ROOT,
        input=json.dumps(files), stdout=subprocess.PIPE, text=True, timeout=60, check=True,
    )
    report = json.loads(proc.stdout)
    report.update(pymupdf=pymupdf.version[:2], pdfium=str(pdfium.PDFIUM_INFO),
                  pypdfium2=str(pdfium.PYPDFIUM_INFO))
    # Retain MuPDF diagnostics in the report without prefixing stdout with them.
    pymupdf.TOOLS.mupdf_display_errors(False)
    pymupdf.TOOLS.mupdf_display_warnings(False)
    for name, encoded in files.items():
        data = base64.b64decode(encoded)
        result = report["results"][name]
        pymupdf.TOOLS.mupdf_warnings()
        try:
            with pymupdf.open(stream=data, filetype="pdf") as doc:
                width = doc[0].rect.width if doc.page_count else None
                result["mupdf"] = dict(width=width, repaired=doc.is_repaired)
        except (pymupdf.FileDataError, RuntimeError) as error:
            result["mupdf"] = dict(error=str(error))
        result["mupdf"]["warnings"] = pymupdf.TOOLS.mupdf_warnings()
        result["pdfium"] = {}
        try:
            with closing(pdfium.PdfDocument(data)) as doc:
                valid = pdfium.raw.FPDF_DocumentHasValidCrossReferenceTable(doc)
                result["pdfium"]["valid"] = bool(valid)
                result["pdfium"]["width"] = doc[0].get_width() if len(doc) else None
        except pdfium.PdfiumError as error:
            result["pdfium"]["error"] = str(error)
    return report


def check(row, data):
    """Pin the expected revision and decision independently of the parser."""
    key = row["id"]
    recovered = {"early": "early_startxref", "early20": "early_startxref", "nul": "trailing_nul"}
    rejected = {"bad-row": "invalid_structure", "late": "invalid_structure",
                "bad-prev": "bounds", "bad-index20": "bounds", "cycle": "cycle",
                "stale": "revision_conflict"}
    if row["mode"] == "strict":
        rejected.update(recovered)
    entries = row["diagnostics"]["entries"]
    if key in rejected:
        stage = "render" if key == "bad-index20" else "open"
        if (row["result"] != "rejected" or row["stage"] != stage or
                [(d["cause"], d["outcome"]) for d in entries] != [(rejected[key], "rejected")]):
            raise ValueError(row)
        return
    recovery = recovered.get(key)
    expected = [(recovery, "recovered")] if recovery else []
    if ([(d["cause"], d["outcome"]) for d in entries] != expected or
            row["result"] != "pixels" or row["page"] != (5 if key in ("update17", "hybrid17") else 3)):
        raise ValueError(row)
    declared = int(data.rsplit(b"startxref", 1)[1].split()[0])
    actual = declared + int(recovery == "early_startxref")
    physical = actual + data.index(b"%PDF-")
    sources = ["table"]
    if key == "stream20":
        sources = ["stream"]
    elif key == "update17":
        sources = ["table", "table"]
    elif key == "hybrid17":
        sources = [{"hybrid": {"supplement": data.index(b"8 0 obj")}}, "table"]
    if row["pdf"] != dict(sha256=sha256(data).hexdigest(), declaredStartxref=declared,
                          startxref=actual, physicalXref=physical, revisionSources=sources,
                          recovery=recovery, writebackDenied="recovered" if recovery else "permission"):
        raise ValueError(row)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pdfjs", type=Path, help="also run PyMuPDF, pypdfium2 and this pdf.mjs")
    parser.add_argument("--check", action="store_true", help="require M2.1 reading and writeback decisions")
    args = parser.parse_args()
    samples = cases()
    files = {k: base64.b64encode(v).decode() for k, v in samples.items()}
    requests = [dict(id=k, data=v, mode=m, checkPdf=True) for k, v in files.items() for m in MODES]
    lines = subprocess.check_output(
        ["node", "scripts/compat.mjs", str(WASM)], cwd=ROOT, input=json.dumps(requests).encode(),
        timeout=60,
    ).splitlines()
    results = []
    for request, line in zip(requests, lines, strict=True):
        result = json.loads(line)
        if (result["id"], result["mode"]) != (request["id"], request["mode"]) or "failure" in result:
            raise RuntimeError(result)
        if args.check:
            check(result, samples[request["id"]])
        results.append(result)
    report = dict(wasm=sha256(WASM.read_bytes()).hexdigest(),
                  sha256={k: sha256(v).hexdigest() for k, v in samples.items()}, hebi=results)
    if args.pdfjs:
        report["references"] = references(files, args.pdfjs)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
