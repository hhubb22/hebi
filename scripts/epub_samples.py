"""Generate reproducible EPUB 2 controls without using a reader's book or data."""

import argparse
from hashlib import sha256
from io import BytesIO
from pathlib import Path
from zipfile import ZipFile

from compat_inputs import image_book, pack


def controls():
    with ZipFile(BytesIO(image_book())) as archive:
        files = {name: archive.read(name) for name in (
            "mimetype", "META-INF/container.xml", "front.xhtml", "back.xhtml", "pic.png"
        )}

    def point(key, label, href, children=""):
        return (f'<navPoint id="{key}"><navLabel><text>{label}</text></navLabel>'
                f'<content src="{href}"/>{children}</navPoint>')

    names = ["front"]
    points = [point("front", "Front", "front.xhtml")]
    for i in range(1, 31):
        number = f"{i:02}"
        name = f"chapter{number}"
        names.append(name)
        title = f"Chapter {number}"
        body = [f"<h1>{title}</h1><p>Blue moon</p>"]
        children = []
        # 30 chapters, 125 sections and two image pages make 157 distinct targets.
        for j in range(1, 6 if i <= 5 else 5):
            label = f"Section {number}.{j}"
            children.append(point(f"{name}s{j}", label, f"{name}.xhtml#s{j}"))
            body.append(f'<h2 id="s{j}">{label}</h2>')
            body.extend(f"<p>Line {k} in section {number}.{j}</p>" for k in range(1, 24))
        files[f"{name}.xhtml"] = (
            '<html xmlns="http://www.w3.org/1999/xhtml">'
            f'<head><title>{title}</title><style type="text/css">body {{font-size:1em}}</style></head>'
            f'<body>{"".join(body)}</body></html>'
        )
        points.append(point(name, title, f"{name}.xhtml", "".join(children)))
    names.append("back")
    points.append(point("back", "Back", "back.xhtml"))
    items = "".join(f'<item id="{name}" href="{name}.xhtml" media-type="application/xhtml+xml"/>'
                    for name in names)
    spine = "".join(f'<itemref idref="{name}"/>' for name in names)
    files["p.opf"] = (
        '<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="uid">'
        '<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
        '<dc:identifier id="uid">urn:hebi:controls</dc:identifier><dc:title>Controls</dc:title>'
        f'<dc:language>en</dc:language></metadata><manifest>{items}'
        '<item id="pic" href="pic.png" media-type="image/png"/>'
        '<item id="toc" href="toc.ncx" media-type="application/x-dtbncx+xml"/></manifest>'
        f'<spine toc="toc">{spine}</spine></package>'
    )
    files["toc.ncx"] = (
        '<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">'
        '<head><meta name="dtb:uid" content="urn:hebi:controls"/></head>'
        f'<docTitle><text>Controls</text></docTitle><navMap>{"".join(points)}</navMap></ncx>'
    )
    yield "valid", pack(files)
    files["toc.ncx"] = files["toc.ncx"].replace('src="front.xhtml"', 'src="missing.xhtml"')
    yield "lost-cover", pack(files)
    files.update({"META-INF/": b"", "Assets/": b""})
    yield "legacy-zip", pack(files, dict.fromkeys(files, 0x0816))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    directory = parser.parse_args().directory
    directory.mkdir(exist_ok=True, parents=True)
    for key, data in controls():
        path = directory / f"{key}.epub"
        path.write_bytes(data)
        print(sha256(data).hexdigest(), path)
