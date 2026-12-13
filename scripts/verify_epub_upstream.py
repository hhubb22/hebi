"""Check EPUB 2 corpus expectations and drive the default browser reader."""

import argparse
import base64
from hashlib import sha256
from io import BytesIO
import json
import os
from pathlib import Path
import subprocess
from urllib.parse import unquote, urljoin
from xml.etree import ElementTree
from zipfile import ZipFile

from compat_inputs import external
from epub_samples import controls
from verify_compat import MODES, RAW, ROOT, WASM


# Hebi expectations, independent of the validator's assertions in *.feature.
EPUBCHECK = {
    "minimal": ("c8f0ab7a144889d2", "normal"),
    "ocf-minimal-valid.epub": ("e76e6fc329d53225", "normal"),
    "ncx-uid-spaces-valid": ("5cd161e977872cb7", "normal"),
    "ncx-id-duplicate-error": ("1f800790ef662b27", "normal"),
    "ncx-id-syntax-invalid-error": ("947e52304646aad8", "normal"),
    "ncx-pagetarget-type-error": ("37cbe6fe262e4186", "normal"),
    "ncx-uid-mismatch-error": ("10ca29463fb8a013", "normal"),
    "ncx-label-empty-valid": ("6d1eee0c582e7bbb", "navigation"),
    "ncx-link-to-non-ops-error": ("182a851d01a129fb", "navigation"),
    "ncx-missing-resource-error": ("a307b0d958d72a33", "navigation"),
    "opf-fallback-non-resolving-error": ("18d582ceb43506c3", "chapter"),
    "opf-spine-missing-error": ("10be30c4ee0b84bf", "package"),
    "opf-spine-toc-attribute-missing-error": ("7e7539ec7d642f7f", "package"),
    "opf-spine-toc-attribute-to-non-ncx-error": ("b459a9409aa3d0ed", "package"),
    "opf-spine-itemref-repeated-error": ("f761207ace06b48d", "normal"),
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def contents(data, key):
    """Read the expected linear spine and original navMap directly from the input."""
    with ZipFile(BytesIO(data)) as book:
        def xml(name):
            require(book.getinfo(name).file_size <= 4 << 20, "large XML")
            return ElementTree.fromstring(book.read(name))

        root = xml("META-INF/container.xml").find(".//{*}rootfile").attrib["full-path"]
        package = xml(root)
        require(package.get("version") == "2.0", "expected original EPUB 2")
        items = {el.attrib["id"]: unquote(urljoin(root, el.attrib["href"]))
                 for el in package.findall("{*}manifest/{*}item")}
        spine = package.find("{*}spine")
        pages = [items[el.attrib["idref"]] for el in spine if el.get("linear") != "no"]
        ncx = items[spine.attrib["toc"]]
        targets = []

        def visit(parent, depth):
            for point in parent.findall("{*}navPoint"):
                href, sep, fragment = point.find("{*}content").attrib["src"].partition("#")
                target = unquote(urljoin(ncx, href))
                label = point.findtext("{*}navLabel/{*}text").strip()
                index = pages.index(target) if target in pages else None
                if index is None:
                    require(target not in book.namelist(), "unexpected non-spine target")
                targets.append(dict(index=index, label=label, depth=depth,
                                    fragment=unquote(fragment) if sep else None))
                visit(point, depth + (index is not None))

        visit(xml(ncx).find("{*}navMap"), 0)
    lost = [i for i, entry in enumerate(targets) if entry["index"] is None]
    counts = (14, 22) if key == "calibre" else (32, 157)
    require((len(pages), len(targets)) == counts, "unexpected spine or NCX size")
    require(lost == ([0] if key in ("lost-cover", "legacy-zip", "local") else []), "unexpected missing links")
    return dict(pages=pages, toc=[t for t in targets if t["index"] is not None], missing=len(lost))


def probe(key, data, expected, book=None):
    encoded = base64.b64encode(data).decode()
    requests = [dict(id=key, mode=mode, checkToc=True, data=encoded) for mode in MODES]
    output = subprocess.check_output(["node", "scripts/compat.mjs", str(WASM)], cwd=ROOT,
                                     input=json.dumps(requests).encode(), stderr=subprocess.PIPE)
    for mode, line in zip(MODES, output.splitlines(), strict=True):
        row = json.loads(line)
        entries = row["diagnostics"]["entries"]
        causes = [e["cause"] for e in entries]
        status = f"{key} {mode}"
        require((row["id"], row["mode"]) == (key, mode), status)
        if key == "legacy-zip" and mode == "strict":
            require(row["stage"] == "open" and row["error"] == "epub_stored_flags" and
                    causes == ["stored_flags"] and entries[0]["stage"] == "probe", status)
        elif expected == "package":
            require(row["stage"] == "open" and entries[-1]["stage"] == "load_root" and
                    row["error"] == "invalid_document", status)
        elif expected == "chapter":
            require(row["stage"] == "render" and row["result"] == "rejected" and
                    causes == ["missing_manifest_item", "media_type", "no_text_anchor"], status)
        elif expected == "navigation" and mode == "strict":
            reason = entries[-1]
            link = reason["stage"] == "navigation" and reason["cause"] == "invalid_structure"
            flags = reason["stage"] == "probe" and reason["cause"] in ("stored_flags", "deflate_flags")
            require(row["stage"] == "open" and row["result"] == "rejected" and
                    (link or key == "local" and flags), status)
        else:
            require(row["result"] == "xhtml", status)
            if expected == "navigation":
                require(any(e["stage"] == "navigation" and e["outcome"] == "degraded"
                            and e["cause"] == "invalid_structure" for e in entries), status)
                if key == "legacy-zip":
                    recovered = {e["cause"] for e in entries if e["outcome"] == "recovered"}
                    require({"stored_flags", "deflate_flags"} <= recovered, status)
            else:
                require(not entries, status)
            if book:
                require(row["navigation"] == dict(pages=len(book["pages"]), toc=book["toc"]), status)
            else:
                label = "content_001" if key == "ncx-label-empty-valid" else "Loomings"
                pages = 3 if key == "opf-spine-itemref-repeated-error" else 1
                require(row["navigation"] == dict(pages=pages, toc=[
                    dict(index=0, depth=0, fragment=None, label=label)]), status)
        print(json.dumps(dict(case=key, mode=mode, result=row["result"],
                              diagnostics=[e["stage"] for e in entries])), flush=True)
    if book and key != "legacy-zip":
        request = dict(key=key, data=encoded, **book)
        subprocess.run(["node", "scripts/epub_browser.mjs"], cwd=ROOT, check=True,
                       input=json.dumps(request).encode(), stderr=subprocess.PIPE if key == "local" else None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--external", action="store_true", help="also require calibre and EPUBCheck inputs")
    group.add_argument("--local", action="store_true", help="only check HEBI_EPUB_LOCAL, without identifiers")
    args = parser.parse_args()
    if args.local:
        try:
            path = Path(os.environ["HEBI_EPUB_LOCAL"])
            require(path.stat().st_size <= 32 << 20, "size limit")
            data = path.read_bytes()
            probe("local", data, "navigation", contents(data, "local"))
        except Exception:
            # Never include paths, parser exceptions or browser assertion details.
            raise SystemExit("local EPUB check failed") from None
        return
    samples = {"valid": "2d7604dc62836079", "lost-cover": "29f33bcbb6bf2585",
               "legacy-zip": "e719023d7dccdf81"}
    for key, data in controls():
        digest = sha256(data).hexdigest()
        require(digest.startswith(samples.pop(key)), key)
        print(key, digest, flush=True)
        probe(key, data, "normal" if key == "valid" else "navigation", contents(data, key))
    require(not samples, "missing controls")
    if args.external:
        for key, (digest, expected) in EPUBCHECK.items():
            data = external(RAW / "epub/epubcheck/src/test/resources/epub2/files/epub" / key)
            require(sha256(data).hexdigest().startswith(digest), key)
            probe(key, data, expected)
        data = external(RAW / "epub/calibre/resources/quick_start/eng.epub")
        require(sha256(data).hexdigest().startswith("9cff6ebae4c0e1de"), "calibre")
        probe("calibre", data, "normal", contents(data, "calibre"))


if __name__ == "__main__":
    main()
