"""Offline inputs. Reproduce expansion-02 byte for byte, including both ZIP headers."""

import base64
import io
import struct
import zlib
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile, ZipInfo


def pack(files, flags=None):
    buf = io.BytesIO()
    with ZipFile(buf, "w") as archive:
        for name in sorted(files, key=lambda path: (path != "mimetype", path)):
            method = ZIP_STORED if name == "mimetype" else ZIP_DEFLATED
            info = ZipInfo(name)
            info.create_system = 3
            archive.writestr(info, files[name], compress_type=method)
    data = bytearray(buf.getvalue())
    if flags:
        with ZipFile(buf) as archive:
            offset = archive.start_dir
            for entry in archive.infolist():
                if entry.filename in flags:
                    for field in (offset + 8, entry.header_offset + 6):
                        struct.pack_into("<H", data, field, flags[entry.filename])
                offset += 46 + sum(struct.unpack_from("<HHH", data, offset + 28))
    return bytes(data)


def epub(version="3.0", body="<p>Text</p>", flags=None, link="c.xhtml", missing=False):
    files = {
        "mimetype": "application/epub+zip",
        "META-INF/container.xml": (
            '<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">'
            '<rootfiles><rootfile full-path="p.opf" media-type="application/oebps-package+xml"/>'
            '</rootfiles></container>'
        ),
        "p.opf": (
            f'<package xmlns="http://www.idpf.org/2007/opf" version="{version}" unique-identifier="id">'
            '<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
            '<dc:identifier id="id">urn:hebi:sample</dc:identifier><dc:title>Probe</dc:title>'
            '<dc:language>en</dc:language><meta property="dcterms:modified">2026-01-01T00:00:00Z</meta>'
            '</metadata><manifest><item id="doc" href="c.xhtml" media-type="application/xhtml+xml"/>'
            '<item id="n" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/>'
            '<item id="pic" href="pic.png" media-type="image/png"/></manifest>'
            '<spine><itemref idref="doc"/></spine></package>'
        ),
        "nav.xhtml": (
            '<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">'
            '<head><title>Index</title></head><body><nav epub:type="toc"><ol><li>'
            f'<a href="{link}">Probe</a></li></ol></nav></body></html>'
        ),
        "c.xhtml": (
            '<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Test</title></head>'
            f'<body>{body}</body></html>'
        ),
    }
    if not missing:
        files["pic.png"] = base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        )
    return pack(files, flags)


def dual_navigation(version="2.0", flags=None):
    """Put NCX and NAV in deliberate disagreement with each other and the spine."""
    def chapter(body):
        return ('<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Text</title></head>'
                f'<body>{body}</body></html>')

    return pack({
        "mimetype": "application/epub+zip",
        "META-INF/container.xml": (
            '<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">'
            '<rootfiles><rootfile full-path="OPS/p.opf" media-type="application/oebps-package+xml"/>'
            '</rootfiles></container>'
        ),
        "OPS/p.opf": (
            f'<package xmlns="http://www.idpf.org/2007/opf" version="{version}" unique-identifier="uid">'
            '<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
            '<dc:identifier id="uid">urn:hebi:dual</dc:identifier><dc:title>Dual</dc:title>'
            '<dc:language>en</dc:language></metadata><manifest>'
            '<item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>'
            '<item id="b" href="b.xhtml" media-type="application/xhtml+xml"/>'
            '<item id="side" href="side.xhtml" media-type="application/xhtml+xml"/>'
            '<item id="toc" href="index/toc.ncx" media-type="application/x-dtbncx+xml"/>'
            '<item id="nav" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/>'
            '</manifest><spine toc="toc"><itemref idref="a"/><itemref idref="side" linear="no"/>'
            '<itemref idref="b"/><itemref idref="a"/></spine><guide>'
            '<reference type="cover" href="side.xhtml" title="Cover"/>'
            '<reference type="text" href="a.xhtml#intro"/>'
            '<reference type="toc" href="nav.xhtml"/></guide></package>'
        ),
        "OPS/index/toc.ncx": (
            '<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">'
            '<head><meta name="dtb:uid" content="urn:hebi:dual"/></head>'
            '<docTitle><text>Dual</text></docTitle><navMap>'
            '<navPoint id="b"><navLabel><text>NCX second</text></navLabel>'
            '<content src="../b.xhtml"/></navPoint>'
            '<navPoint id="a"><navLabel><text>NCX first</text></navLabel>'
            '<content src="../a.xhtml#intro"/>'
            '<navPoint id="s"><navLabel><text>NCX section</text></navLabel>'
            '<content src="../a.xhtml#s%32"/></navPoint></navPoint></navMap></ncx>'
        ),
        "OPS/nav.xhtml": chapter(
            '<nav xmlns:epub="http://www.idpf.org/2007/ops" epub:type="toc"><ol>'
            '<li><a href="a.xhtml#intro">NAV first</a></li>'
            '<li><a href="b.xhtml">NAV second</a></li></ol></nav>'
        ),
        "OPS/a.xhtml": chapter('<h1 id="intro">Text start</h1>' + '<p>Text line</p>' * 42
                               + '<h2 id="s2">Text section</h2><p>End</p>'),
        "OPS/b.xhtml": chapter('<p>Text chapter B</p>'),
        "OPS/side.xhtml": chapter('<p>Side</p>'),
    }, flags)


def image_book():
    """Two-color PNG, repeated cover, inline text and a deliberately broken tail."""
    def chunk(kind, payload):
        return (struct.pack(">I", len(payload)) + kind + payload
                + struct.pack(">I", zlib.crc32(kind + payload)))

    header = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 80, 40, 8, 2, 0, 0, 0))
    row = b"\0" + b"\xf0\x28\x10" * 40 + b"\x10\x60\xe0" * 40
    png = header + chunk(b"IDAT", zlib.compress(row * 40)) + chunk(b"IEND", b"")

    def chapter(body):
        return ('<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Images</title></head>'
                f'<body>{body}</body></html>')

    return pack({
        "mimetype": "application/epub+zip",
        "META-INF/container.xml": (
            '<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">'
            '<rootfiles><rootfile full-path="p.opf" media-type="application/oebps-package+xml"/>'
            '</rootfiles></container>'
        ),
        "p.opf": (
            '<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="uid">'
            '<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
            '<dc:identifier id="uid">urn:hebi:images</dc:identifier><dc:title>Images</dc:title>'
            '<dc:language>en</dc:language></metadata><manifest>'
            '<item id="front" href="front.xhtml" media-type="application/xhtml+xml"/>'
            '<item id="text" href="text.xhtml" media-type="application/xhtml+xml"/>'
            '<item id="back" href="back.xhtml" media-type="application/xhtml+xml"/>'
            '<item id="bad" href="bad.xhtml" media-type="application/xhtml+xml"/>'
            '<item id="pic" href="pic.png" media-type="image/png"/>'
            '<item id="broken" href="broken.png" media-type="image/png"/>'
            '<item id="toc" href="toc.ncx" media-type="application/x-dtbncx+xml"/></manifest>'
            '<spine toc="toc"><itemref idref="front"/><itemref idref="text"/><itemref idref="back"/>'
            '<itemref idref="front" id="again"/><itemref idref="bad"/></spine></package>'
        ),
        "toc.ncx": (
            '<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">'
            '<head><meta name="dtb:uid" content="urn:hebi:images"/></head>'
            '<docTitle><text>Images</text></docTitle><navMap>'
            '<navPoint id="t"><navLabel><text>Text</text></navLabel>'
            '<content src="text.xhtml"/></navPoint></navMap></ncx>'
        ),
        "front.xhtml": chapter(
            '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" '
            'width="100%" height="100%" preserveAspectRatio="xMidYMid meet" viewBox="0 0 80 40">'
            '<image width="80" height="40" xlink:href="pic.png"/></svg>'
        ),
        "text.xhtml": chapter('<img src="pic.png" alt=""/><p>Blue moon</p>'),
        "back.xhtml": chapter(' <img src="pic.png" alt="Back"/> '),
        "bad.xhtml": chapter('<img src="broken.png" alt="Broken"/>'),
        "pic.png": png,
        "broken.png": header,
    })


def isolated_chapters():
    with ZipFile(io.BytesIO(dual_navigation())) as archive:
        files = {name: archive.read(name) for name in archive.namelist()}
    files["OPS/p.opf"] = files["OPS/p.opf"].replace(b'id="b"', b'id="b" fallback="b"')
    del files["OPS/b.xhtml"]
    path = "OPS/index/toc.ncx"
    files[path] = files[path].replace(
        b"<navMap>",
        b'<navMap><navPoint id="cover"><navLabel><text>Cover</text></navLabel>'
        b'<content src="../missing.xhtml"/></navPoint>',
    ).replace(b'../a.xhtml#intro', b'../a.xhtml#unknown')
    return pack(files)


def pdf(version="1.7"):
    data = bytearray(f"%PDF-{version}\n".encode())
    offsets = []
    for obj in (
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Count 1/Kids[3 0 R]/MediaBox[0 0 80 100]/Resources<<>>>>",
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R>>",
        "<</Length 17>>\nstream\n10 20 30 40 re f\nendstream",
    ):
        offsets.append(len(data))
        data.extend(f"{len(offsets)} 0 obj\n{obj}\nendobj\n".encode())
    xref = len(data)
    data.extend(b"xref\n0 5\n0000000000 65535 f\r\n")
    for offset in offsets:
        data.extend(f"{offset:010} 00000 n\r\n".encode())
    data.extend(f"trailer\n<</Size 5/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n".encode())
    return bytes(data)


def synthetic():
    image = '<img src="pic.png" alt="Cover"/>'
    svg = ('<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" '
           'viewBox="0 0 1 1"><image width="1" height="1" xlink:href="pic.png"/></svg>')
    text = "<p>Text</p>"
    return {
        "text": epub(),
        "dual-epub2": dual_navigation(),
        "dual-epub3": dual_navigation("3.0"),
        "epub2-deflate-0806": dual_navigation(flags={"OPS/a.xhtml": 0x0806}),
        "epub2-deflate-0816": dual_navigation(flags={"OPS/a.xhtml": 0x0816}),
        "epub2-stored-0816": dual_navigation(flags={"mimetype": 0x0816}),
        "stored-0816": epub(flags={"mimetype": 0x0816}),
        "deflate-0806": epub(flags={"c.xhtml": 0x0806}),
        "deflate-0816": epub(flags={"c.xhtml": 0x0816}),
        "v2-attr": epub(version="2.0"),
        "bad-link": epub(link="x.xhtml"),
        "isolated-chapters": isolated_chapters(),
        "svg-wrapper": epub(body=text + svg),
        "img-text": epub(body=text + image),
        "img-only": epub(body=image),
        "image-book": image_book(),
        "padded-version": epub(version=" 3.0 "),
        "missing-image": epub(body=text + image, missing=True),
        "bad-crc": epub().replace(b"application/epub+zip", b"application/epub+ziP", 1),
        "pdf17": pdf(),
        "pdf20": pdf("2.0"),
        "pdf-nul": pdf() + b"\0",
        "pdf-broken": pdf()[:-6],
        "pdf-future": pdf("9.9"),
    }


def external(path):
    if path.is_dir():
        return pack({f.relative_to(path).as_posix(): f.read_bytes()
                     for f in path.rglob("*") if f.is_file()})
    return path.read_bytes()
