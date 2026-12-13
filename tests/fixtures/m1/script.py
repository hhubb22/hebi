"""Package the original CC0-1.0 control without compressor or clock drift."""

from pathlib import Path
import sys
from zipfile import ZipFile, ZipInfo

root = Path(__file__).with_suffix("")
with ZipFile(sys.argv[1], "x") as book:
    mime = ZipInfo("mimetype")
    mime.create_system = 3
    book.writestr(mime, b"application/epub+zip")
    for path in sorted(root.rglob("*")):
        if path.is_file():
            member = ZipInfo(path.relative_to(root).as_posix())
            member.create_system = 3
            book.writestr(member, path.read_bytes().replace(b"\r\n", b"\n"))
