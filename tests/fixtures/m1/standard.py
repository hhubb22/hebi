"""Generate original CC0 PDF 2.0 controls with pikepdf 10.18.4 (qpdf 12.4.2).

All inputs, including the role labels, are public synthetic test data. No
clear PDF or user-supplied document is read or written. Salts and IVs vary.
"""

from pathlib import Path

import pikepdf as pdf


def generate(compressed):
    mode = pdf.ObjectStreamMode.generate if compressed else pdf.ObjectStreamMode.disable
    file = Path(__file__).with_name("objects-r6.pdf" if compressed else "page-r6.pdf")
    with pdf.Pdf.new() as book:
        page = book.add_blank_page(page_size=(200, 300))
        page.Contents = book.make_stream(b"0 0 1 rg 13 17 29 43 re f\n")
        book.docinfo.Title = "Blue rectangle"
        book.save(
            file,
            force_version="2.0",
            object_stream_mode=mode,
            encryption=pdf.Encryption(
                owner="test-owner", user="test-user", R=6,
                allow=pdf.Permissions(
                    extract=False, modify_annotation=True, modify_form=False,
                    modify_other=False, print_lowres=False, print_highres=False,
                ),
            ),
        )
    for role in ("user", "owner"):
        with pdf.open(file, password=f"test-{role}") as check:
            assert check.pdf_version == "2.0" and check.is_encrypted
            assert check.owner_password_matched == (role == "owner")
            assert str(check.docinfo.Title) == "Blue rectangle"
            assert check.pages[0].Contents.read_bytes() == b"0 0 1 rg 13 17 29 43 re f\n"


if __name__ == "__main__":
    generate(False)
    generate(True)
