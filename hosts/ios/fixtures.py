"""Prepare XCTest resources. Network access is opt-in; never package unverified imports."""

import argparse
import hashlib
import json
from pathlib import Path
from shutil import copyfile
import struct
import sys
from tempfile import TemporaryDirectory
from urllib.parse import quote
from urllib.request import urlopen
import zlib

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from verify_m1 import MANIFEST, check_epub, check_pdf, mini_epub, package, two_pages


def styled(source):
    # Add a real stylesheet, downloadable font, two-pixel image and a script
    # that must not survive static regeneration to the redistributable control.
    mini_epub(source)
    opf = source / "package.opf"
    opf.write_text(opf.read_text().replace("</manifest>", '''
    <item id="style" href="book.css" media-type="text/css"/>
    <item id="font" href="font.ttf" media-type="font/ttf"/>
    <item id="image" href="sky.png" media-type="image/png"/>
    </manifest>'''))
    chapter = source / "moon.xhtml"
    chapter.write_text(chapter.read_text(encoding="utf-8")
                       .replace("</head>", '<link rel="stylesheet" href="book.css"/></head>')
                       .replace("</body>", '<img src="sky.png" alt="sky"/>'
                                '<script>document.body.textContent="unsafe"</script></body>'), encoding="utf-8")
    (source / "book.css").write_text('''@font-face { font-family: MoonFace; src: url(font.ttf); }
p { font-family: MoonFace; color: #123456; }
img { width: 80px; }''')
    copyfile(ROOT / "assets/fonts/LiberationSans-Regular.ttf", source / "font.ttf")
    copyfile(ROOT / "assets/fonts/LiberationSans-LICENSE.txt", source / "LICENSE.txt")

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    (source / "sky.png").write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 1, 8, 2, 0, 0, 0))
                                     + chunk(b"IDAT", zlib.compress(b"\x00\x12\x34\x56\x00\x88\xff")) + chunk(b"IEND", b""))


def fetch(repo, revision, member, destination):
    url = f"https://raw.githubusercontent.com/{repo}/{revision}/{quote(member)}"
    destination.parent.mkdir(parents=True, exist_ok=True)
    with urlopen(url, timeout=30) as data:
        destination.write_bytes(data.read())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--rtl", type=Path)
    parser.add_argument("--offset", type=Path)
    parser.add_argument("--fetch", action="store_true")
    args = parser.parse_args()
    if bool(args.rtl) != bool(args.offset) or (args.rtl and args.fetch):
        parser.error("provide --rtl and --offset together, or --fetch, or neither")
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    cases, pins = manifest["cases"], manifest["revisions"]
    with TemporaryDirectory(dir=args.output.parent) as temp:
        temp = Path(temp)
        books = temp / "books"
        books.mkdir()
        styled(temp / "styled")
        package(temp / "styled", books / "styled.epub")
        (books / "two-pages.pdf").write_bytes(two_pages())
        if args.fetch:
            source = temp / "rtl"
            folder = Path(cases["rtl"]["file"]).stem
            members = ["mimetype", "META-INF/container.xml", "EPUB/package.opf", "EPUB/nav.xhtml",
                       *(f"EPUB/content_{i:03}.xhtml" for i in range(1, 5))]
            for member in members:
                fetch("w3c/epub-tests", pins["epub"], f"tests/{folder}/{member}", source / member)
            package(source, books / "rtl.epub")
            fetch("pdf-association/pdf20examples", pins["pdf"], cases["offset"]["file"], books / "offset.pdf")
        elif args.rtl:
            copyfile(args.rtl, books / "rtl.epub")
            copyfile(args.offset, books / "offset.pdf")
        if args.fetch or args.rtl:
            check_epub(books / "rtl.epub", cases["rtl"])
            check_pdf((books / "offset.pdf").read_bytes(), cases["offset"])
            print("Verified source revisions:", pins)
        args.output.mkdir(exist_ok=True)
        for book in sorted(books.iterdir()):
            copyfile(book, args.output / book.name)
            print(hashlib.sha256(book.read_bytes()).hexdigest(), book.name)


if __name__ == "__main__":
    main()
