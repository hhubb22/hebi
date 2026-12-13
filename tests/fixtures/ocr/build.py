"""Build public test data, never run as part of recognition. See docs/desktop-ocr.md."""

import hashlib
from pathlib import Path
import sys
import zlib

from PIL import Image
import pypdfium2 as pdf


def stream(attrs, data):
    return (f"<< {attrs} /Length {len(data)} >>\nstream\n".encode()
            + data + b"\nendstream")


def image(crop, scale):
    width, height = crop.width * scale, crop.height * scale
    pixels = crop.resize((width, height), Image.Resampling.BICUBIC).tobytes()
    return stream(f"/Type /XObject /Subtype /Image /Width {width} /Height {height} "
                  "/ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode",
                  zlib.compress(pixels))


def controls(scan):
    # Only the original image samples are reused, never the searchable overlay.
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 288 64] /Contents 5 0 R "
        b"/Resources << /XObject << /Scan 7 0 R >> >> >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 368 72] /Contents 6 0 R "
        b"/Resources << /XObject << /Scan 8 0 R >> /Font << /F 9 0 R >> >> >>",
        stream("", b"q 264 0 0 46 12 9 cm /Scan Do Q\n"),
        stream("", b"BT /F 14 Tf 14 48 Td (Native heading) Tj ET\n"
                   b"q 340 0 0 30 14 10 cm /Scan Do Q\n"),
        image(scan.crop((88, 360, 352, 406)), 4),
        image(scan.crop((286, 320, 626, 350)), 2),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]
    data = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    xref = "xref\n0 10\n0000000000 65535 f \n"
    for number, body in enumerate(objects, 1):
        xref += f"{len(data):010} 00000 n \n"
        data.extend(f"{number} 0 obj\n".encode() + body + b"\nendobj\n")
    return bytes(data) + (xref + "trailer\n<< /Size 10 /Root 1 0 R >>\n"
                          f"startxref\n{len(data)}\n%%EOF\n").encode()


def main(source, out):
    raw = source.read_bytes()
    if hashlib.sha256(raw).hexdigest() != "8d77ce0271b7919147b5c879bcd3fd637b0fc576a93cdf7ddf17b092f89cd415":
        raise ValueError("Expected Federal Register, March 14, 1936")
    cover = pdf.PdfDocument(raw)[0]
    scan, = cover.get_objects(filter=[pdf.raw.FPDF_PAGEOBJ_IMAGE])
    document = controls(scan.get_bitmap().to_pil().convert("L"))
    out.mkdir(parents=True, exist_ok=True)
    (out / "controls.pdf").write_bytes(document)
    pages = pdf.PdfDocument(document)
    for i, (name, scale, text) in enumerate([("scan", 4, ""), ("mixed", 2, "Native heading")]):
        page = pages[i]
        assert page.get_textpage().get_text_bounded() == text
        pixels = page.render(scale=scale, grayscale=True).to_pil()
        assert pixels.mode == "L"
        (out / f"{name}.gray").write_bytes(pixels.tobytes())


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
