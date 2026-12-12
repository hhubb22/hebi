"""Run generated UniFFI Python bindings against the exact native library."""

from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent / "target" / "debug"))
from hebi_ios import ReaderView

url = "hebi-reader://book/chapter.html"
view = ReaderView()
assert view.resource("hebi-reader://other/chapter.html") is None
assert view.resource(url + "?read=all") is None
doc = view.resource(url).decode("utf8")
anchor = view.anchor()
text = doc.split(f'id="{anchor.element}">')[1].split("<")[0]
assert text.encode("utf-16le")[2 * anchor.start:2 * anchor.end].decode("utf-16le") == "anchor"
frame = view.frame()
assert (frame.width, frame.height, frame.stride) == (2, 2, 8)
row = bytes([10, 20, 30, 255, 255, 255, 255, 255])
assert frame.rgba == row * 2
assert view.frame() is None
assert view.release_frame(frame.lease)
late = view.frame()
assert not view.release_frame(frame.lease)
view.close()
assert view.anchor() is None and view.resource(url) is None and view.frame() is None
assert view.release_frame(late.lease) and not view.release_frame(late.lease)
del view
assert late.rgba == row * 2
print("UniFFI ownership, source anchor, resource isolation and RGBA OK")
