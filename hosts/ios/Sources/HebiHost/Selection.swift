import UIKit
import WebKit

public struct ReadingRange {
    let token: UInt64
    public let selection: BookSelection
    public let text: String
    // CSS viewport units for XHTML, local image points for PDF.
    public let rect: CGRect
}

extension ReadingView {
    // Pass nil to read the user's current selection. A query first makes a
    // real DOM selection, then reads it back through the same source mapper.
    public func select(_ query: String? = nil) async throws -> ReadingRange {
        guard let token, current(token) else { throw ReadingError.Stale }
        if let page, let query {
            let match = try await worker.readBook { [session] in session.findPdf(token: token, text: query) }
            guard current(token), let match else { throw ReadingError.Invalid }
            let range = try pdfRange(match, page, token)
            try await drawMarks(marks, token, selected: match)
            return range
        }
        guard let webView else { throw ReadingError.Invalid }
        let result = try await webView.callAsyncJavaScript("""
            const selection = window.getSelection();
            if (query) {
                const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
                const nodes = [];
                let text = '';
                while (walker.nextNode()) {
                    const node = walker.currentNode;
                    nodes.push({node, base: text.length});
                    text += node.data;
                }
                const start = text.indexOf(query), end = start + query.length;
                if (start < 0) throw new Error('not found');
                const a = nodes.find(p => p.base + p.node.length > start);
                const b = nodes.find(p => p.base + p.node.length >= end);
                const range = document.createRange();
                range.setStart(a.node, start - a.base);
                range.setEnd(b.node, end - b.base);
                selection.removeAllRanges();
                selection.addRange(range);
            }
            if (selection.rangeCount !== 1) throw new Error('no selection');
            const source = window.hebi.read(selection.getRangeAt(0));
            if (source.kind !== 'source' || !source.end) throw new Error('unmapped');
            const range = window.hebi.project(source.start, source.end);
            const rect = range.getBoundingClientRect();
            return { start: source.start, end: source.end, text: range.toString(),
                     rect: [rect.x, rect.y, rect.width, rect.height] };
            """, arguments: ["query": query ?? ""], in: nil, contentWorld: .defaultClient)
        guard current(token), let value = result as? [String: Any], let text = value["text"] as? String,
              let r = value["rect"] as? [NSNumber], r.count == 4, r[2].doubleValue > 0, r[3].doubleValue > 0
        else { throw ReadingError.Stale }
        func endpoint(_ key: String) throws -> Endpoint {
            guard let point = value[key] as? [String: Any], let path = point["node_path"] as? [NSNumber],
                  let offset = point["offset"] as? NSNumber else { throw ReadingError.Invalid }
            return Endpoint(path: path.map(\.uint32Value), offset: offset.uint64Value)
        }
        let selection = try BookSelection.epub(start: endpoint("start"), end: endpoint("end"))
        return ReadingRange(token: token, selection: selection, text: text,
                            rect: CGRect(x: r[0].doubleValue, y: r[1].doubleValue,
                                         width: r[2].doubleValue, height: r[3].doubleValue))
    }

    public func hitPDF(_ point: CGPoint) async throws -> ReadingRange {
        guard let token, current(token), let page else { throw ReadingError.Stale }
        let index = try await worker.readBook { [session] in
            session.hitPdf(token: token, x: point.x * page.dpr, y: point.y * page.dpr)
        }
        guard current(token), let index else { throw ReadingError.Invalid }
        return try pdfRange(.pdf(start: index, end: index + 1), page, token)
    }

    private func pdfRange(_ mark: BookSelection, _ page: PageSurface, _ token: UInt64) throws -> ReadingRange {
        guard case let .pdf(start, end) = mark, start < end, Int(end) <= page.glyphs.count else {
            throw ReadingError.Invalid
        }
        let glyphs = page.glyphs[Int(start)..<Int(end)]
        let rect = glyphs.flatMap(\.quad).reduce(CGRect.null) { box, point in
            box.union(CGRect(x: point.x / page.dpr, y: point.y / page.dpr, width: 0, height: 0))
        }
        return ReadingRange(token: token, selection: mark, text: glyphs.map(\.text).joined(), rect: rect)
    }

    func drawMarks(_ saved: [BookSelection], _ lease: UInt64, selected: BookSelection? = nil) async throws {
        guard current(lease) else { throw ReadingError.Stale }
        if let page, let imageView {
            imageView.layer.sublayers?.filter { $0.name == "hebi" }.forEach { $0.removeFromSuperlayer() }
            for selection in saved + [selected].compactMap({ $0 }) {
                guard case let .pdf(start, end) = selection, start < end, Int(end) <= page.glyphs.count
                else { throw ReadingError.Invalid }
                let path = UIBezierPath()
                for glyph in page.glyphs[Int(start)..<Int(end)] {
                    for (i, p) in glyph.quad.enumerated() {
                        let point = CGPoint(x: p.x / page.dpr, y: p.y / page.dpr)
                        if i == 0 { path.move(to: point) } else { path.addLine(to: point) }
                    }
                    path.close()
                }
                let overlay = CAShapeLayer()
                overlay.name = "hebi"
                overlay.path = path.cgPath
                let color: UIColor = selection == selected ? .systemBlue : .systemYellow
                overlay.fillColor = color.withAlphaComponent(0.35).cgColor
                guard current(lease) else { throw ReadingError.Stale }
                imageView.layer.addSublayer(overlay)
            }
            return
        }
        guard let webView else { throw ReadingError.Stale }
        let highlights: [[[String: Any]]] = try saved.map { mark in
            guard case let .epub(a, b) = mark else { throw ReadingError.Invalid }
            return [a, b].map { ["path": $0.path, "offset": $0.offset] }
        }
        // Never wrap, split or replace a publication Text node for decoration.
        _ = try await webView.callAsyncJavaScript("""
            document.querySelectorAll('[data-hebi-overlay]').forEach(node => node.remove());
            for (const [a,b] of highlights) {
                const range = window.hebi.project(window.endpoint(a,'After'), window.endpoint(b,'Before'));
                if (!range) throw new Error('stale projection');
                for (const r of range.getClientRects()) {
                    const el = document.createElementNS('http://www.w3.org/1999/xhtml', 'div');
                    el.setAttribute('data-hebi-overlay', '');
                    el.style.cssText = `position:absolute;pointer-events:none;background:rgba(255,210,0,.35);
                        left:${r.left + scrollX}px;top:${r.top + scrollY}px;width:${r.width}px;height:${r.height}px`;
                    document.body.appendChild(el);
                }
            }
            window.getSelection().removeAllRanges();
            return true;
            """, arguments: ["highlights": highlights], in: nil, contentWorld: .defaultClient)
    }
}
