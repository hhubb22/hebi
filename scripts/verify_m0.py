"""Report the seven + seven baseline, then run every external Rust test."""

import hashlib
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]
RAW = ROOT / "knowledge/data_room/raw"
EPUB = RAW / "epub/epub-tests/tests"
PDF = RAW / "pdf/pdf20examples"
CASES = (
    "cnt-css-fonts_ot",
    "cnt-mathml-support",
    "cnt-svg-css",
    "css-epub-text-orientation",
    "css-epub-writing-mode",
    "lay-fxl-page-spread-right",
    "pkg-spine-progression_rtl",
)
CHAPTER_CONTROLS = (
    "ocf-font_obfuscation",
    "ocf-font_obfuscation_bis",
    "pkg-spine-duplicate-item-ui",
    "pub-foreign_image",
    "scr-support-fallback",
    "pub-foreign_json-spine",
    "pub-foreign_bad-fallback",
)


def package(source, output):
    # Fix entry order, paths, permissions and timestamps across host systems.
    mimetype = source / "mimetype"
    members = (p for p in source.rglob("*") if p.is_file() and p != mimetype)
    ordered = sorted(members, key=lambda p: p.relative_to(source).as_posix())
    with ZipFile(output, "w") as archive:
        for path in [mimetype, *ordered]:
            info = ZipInfo(path.relative_to(source).as_posix())
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            method = ZIP_STORED if info.filename == "mimetype" else ZIP_DEFLATED
            archive.writestr(info, path.read_bytes(), compress_type=method)


def main():
    pdfs = sorted(PDF.glob("*.pdf"))
    if len(pdfs) != 7:
        raise SystemExit(f"Expected seven PDF samples under {PDF}, found {len(pdfs)}")
    with TemporaryDirectory(prefix="hebi-m0-") as tmp:
        books = [Path(tmp) / f"{name}.epub" for name in CASES]
        for book in books:
            package(EPUB / book.stem, book)
        for path in books + pdfs:
            print(hashlib.sha256(path.read_bytes()).hexdigest(), path.name, flush=True)
        for name in CHAPTER_CONTROLS:
            package(EPUB / name, Path(tmp) / f"{name}.epub")
        env = dict(os.environ, HEBI_EPUB_EXAMPLES=tmp, HEBI_PDF_EXAMPLES=str(PDF))
        subprocess.run(
            ["cargo", "test", "--locked", "--", "--include-ignored"],
            env=env, cwd=ROOT, check=True,
        )


if __name__ == "__main__":
    main()
