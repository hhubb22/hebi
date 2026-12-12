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
    objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>",
    ]
    for stream in (5, 6):
        objects.append("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 320 240] "
                       "/Resources << /Font << /F1 7 0 R >> >> "
                       f"/Contents {stream} 0 R >>")
    for title in ("First page", "Second page"):
        data = f"BT /F1 20 Tf 32 160 Td ({title}) Tj ET\n"
        objects.append(f"<< /Length {len(data)} >>\nstream\n{data}endstream")
    objects.append("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    pdf = "%PDF-1.4\n% Hebi CC0\n"
    xref = "xref\n0 8\n0000000000 65535 f \n"
    for number, body in enumerate(objects, 1):
        xref += f"{len(pdf):010} 00000 n \n"
        pdf += f"{number} 0 obj\n{body}\nendobj\n"
    return (pdf + xref + f"trailer\n<< /Size 8 /Root 1 0 R >>\nstartxref\n{len(pdf)}\n%%EOF\n").encode("ascii")
