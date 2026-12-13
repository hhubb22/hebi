"""Prepare portable, answer-free requests and reproducible books for real host tests."""

import argparse
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
from urllib.parse import quote
from urllib.request import urlopen
from zipfile import ZipFile, ZipInfo

import verify_m1 as m1
from controls import three_pages


def member(repo, revision, path):
    with urlopen(f"https://raw.githubusercontent.com/{repo}/{revision}/{quote(path)}", timeout=30) as data:
        return data.read()


def book(key, dest, pins, fetch):
    if dest.suffix == ".pdf":
        data = (member("pdf-association/pdf20examples", pins["pdf"], dest.name)
                if fetch else (m1.PDF / dest.name).read_bytes())
        dest.write_bytes(data)
        return
    # Use the same bytes on Windows, macOS and Linux, independent of Git and zlib.
    pages = {"rtl": 4, "writing": 3, "orientation": 2, "font": 1}
    names = ["META-INF/container.xml", "EPUB/package.opf", "EPUB/nav.xhtml"]
    names += [f"EPUB/content_{i:03}.xhtml" for i in range(1, pages[key] + 1)]
    if key == "font":
        names.append("EPUB/fonts/FrankyToys.otf")
    with ZipFile(dest, "w") as archive:
        for name in ["mimetype", *sorted(names)]:
            source = f"{dest.stem}/{name}"
            data = (member("w3c/epub-tests", pins["epub"], f"tests/{source}")
                    if fetch else (m1.EPUB / source).read_bytes())
            if name.endswith((".xhtml", ".opf", ".xml")):
                data = data.replace(b"\r\n", b"\n")
            info = ZipInfo(name)
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            archive.writestr(info, data)


def export(folder, fetch):
    manifest = json.loads(m1.MANIFEST.read_bytes(), object_pairs_hook=m1.unique_object)
    m1.validate_manifest(manifest)
    requests = []
    for key, name in m1.MAIN.items():
        book(key, folder / name, manifest["revisions"], fetch)
        request = m1.prepare(key, manifest["cases"][key], folder, prepared=True)
        request["path"] = name
        requests.append(request)
    (folder / "race.pdf").write_bytes(three_pages())
    (folder / "requests.json").write_text(json.dumps(requests, indent=2), encoding="utf-8")
    shutil.copyfile(m1.ROOT / "assets/fonts/LiberationSans-Regular.ttf", folder / "late.ttf")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="new directory for private test inputs")
    parser.add_argument("--fetch", action="store_true", help="download pinned upstream members instead of using knowledge")
    args = parser.parse_args()
    args.folder.parent.mkdir(parents=True, exist_ok=True)
    if args.folder.exists():
        parser.error("use a new directory")
    with TemporaryDirectory(dir=args.folder.parent) as tmp:
        books = Path(tmp) / "books"
        books.mkdir()
        export(books, args.fetch)
        books.rename(args.folder)
