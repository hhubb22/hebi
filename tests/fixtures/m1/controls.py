"""Original, redistributable Hebi controls (CC0-1.0). No third-party assets."""


def mini_epub(source):
    (source / "META-INF").mkdir(parents=True)
    (source / "mimetype").write_bytes(b"application/epub+zip")
    (source / "META-INF/container.xml").write_bytes(b'''<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="package.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>''')
    (source / "package.opf").write_bytes(b'''<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">urn:uuid:2aaa6016-a091-4dbc-ba23-28bc475caeb2</dc:identifier>
    <dc:language>en</dc:language><dc:title>Moon</dc:title>
    <meta property="dcterms:modified">2026-12-12T00:00:00Z</meta>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="moon" href="moon.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="moon"/></spine>
</package>''')
    (source / "nav.xhtml").write_bytes(b'''<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
  <head><title>Contents</title></head>
  <body><nav epub:type="toc"><ol><li><a href="moon.xhtml">Moon</a></li></ol></nav></body>
</html>''')
    (source / "moon.xhtml").write_bytes('''<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Moon</title></head>
  <body><p>🌙 Blue <em>moon</em>.</p></body>
</html>'''.encode())


def two_pages():
    return _pages(("First page", "Second page"))


def three_pages():
    return _pages(("Alpha page", "Bravo page", "Cedar page"))


def cropped_page():
    return _pages(("First page",), "/CropBox [7 17 291 220] /UserUnit 1.5 ",
                  "0 0 1 rg 111 45 27 19 re f\n")


def _pages(titles, attributes="", drawing=""):
    count = len(titles)
    kids = " ".join(f"{i + 3} 0 R" for i in range(count))
    font = 3 + count * 2
    objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        f"<< /Type /Pages /Count {count} /Kids [{kids}] >>",
    ]
    for stream in range(3 + count, font):
        objects.append("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 320 240] "
                       f"{attributes}/Resources << /Font << /F1 {font} 0 R >> >> "
                       f"/Contents {stream} 0 R >>")
    for title in titles:
        data = f"BT /F1 20 Tf 32 160 Td ({title}) Tj ET\n{drawing}"
        objects.append(f"<< /Length {len(data)} >>\nstream\n{data}endstream")
    objects.append("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    pdf = ("%PDF-1.6" if attributes else "%PDF-1.4") + "\n% Hebi CC0\n"
    size = len(objects) + 1
    xref = f"xref\n0 {size}\n0000000000 65535 f \n"
    for number, body in enumerate(objects, 1):
        xref += f"{len(pdf):010} 00000 n \n"
        pdf += f"{number} 0 obj\n{body}\nendobj\n"
    return (pdf + xref + f"trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{len(pdf)}\n%%EOF\n").encode("ascii")
