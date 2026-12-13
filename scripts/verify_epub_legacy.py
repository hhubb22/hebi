"""Reuse the M1 mini control's source positions through EPUB 2 decoding."""

from hashlib import sha256
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from compat_inputs import pack
from verify_m1 import MANIFEST, ROOT, prepare, verify_result


def legacy(path):
    with ZipFile(path) as book:
        chapter = book.read("moon.xhtml").decode("utf-8")
        container = book.read("META-INF/container.xml").decode("utf-8")

    def xml(text):
        declaration = '<?xml version="1.0" encoding="UTF-16"?>\n'
        return b"\xfe\xff" + (declaration + text).encode("utf-16-be")

    return pack({
        "mimetype": "application/epub+zip",
        "META-INF/container.xml": xml(container),
        "package.opf": xml("""<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="id">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:hebi:legacy</dc:identifier><dc:language>en</dc:language><dc:title>Moon</dc:title>
</metadata><manifest>
<item id="n" href="nav.ncx" media-type="application/x-dtbncx+xml"/>
<item id="m" href="moon.xhtml" media-type="application/xhtml+xml"/>
</manifest><spine toc="n"><itemref idref="m"/></spine></package>"""),
        "nav.ncx": xml("""<!DOCTYPE ncx PUBLIC "-//NISO//DTD ncx 2005-1//EN"
 "http://www.daisy.org/z3986/2005/ncx-2005-1.dtd">
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
<head><meta name="dtb:uid" content="urn:hebi:legacy"/></head><docTitle><text>Moon</text></docTitle>
<navMap><navPoint id="a" playOrder="1"><navLabel><text>Moon</text></navLabel>
<content src="moon.xhtml"/></navPoint></navMap></ncx>"""),
        "moon.xhtml": xml('<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN"\n'
                          ' "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd">\n' + chapter),
    })


def main():
    expected = json.loads(MANIFEST.read_bytes())["cases"]["mini"]
    with TemporaryDirectory(prefix="hebi-epub2-") as tmp:
        request = prepare("mini", expected, Path(tmp))
        data = legacy(request["path"])
        path = Path(tmp) / "legacy.epub"
        path.write_bytes(data)
        request.update(host="web", path=str(path), sha256=sha256(data).hexdigest())
        output = subprocess.check_output(
            ["node", "examples/web/reading.mjs"], input=json.dumps(request).encode(), cwd=ROOT
        )
        actual = json.loads(output)
        if verify_result("web", request, expected, actual) != "pass":
            raise SystemExit("UTF-16 EPUB 2 highlight replay failed")
        print(json.dumps(actual, ensure_ascii=False))


if __name__ == "__main__":
    main()
