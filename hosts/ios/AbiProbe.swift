import Foundation

private final class ProbeClock: SessionClock, @unchecked Sendable {
    private let lock = NSLock()
    private var tick: UInt64 = 0
    func now() -> UInt64 { lock.withLock { tick } }
    func expire() { lock.withLock { tick = 100 } }
}

// Exercise the generated Swift API without requiring UIKit or WebKit.
@main
struct AbiProbe {
    static func main() throws {
        var retained = Data()
        do {
            let reader = ReaderView()
            let url = "hebi-reader://book/chapter.html"
            precondition(reader.resource(url: url + "?query") == nil)
            let html = String(decoding: reader.resource(url: url)!, as: UTF8.self)
            let point = reader.anchor()!
            let paragraph = html.components(separatedBy: "id=\"\(point.element)\">")[1] as NSString
            let range = NSRange(location: Int(point.start), length: Int(point.end - point.start))
            precondition(paragraph.substring(with: range) == "anchor")
            let tile = reader.frame()!
            precondition(tile.width == 2 && tile.height == 2 && tile.stride == 8)
            retained = tile.rgba
            precondition(reader.frame() == nil)
            reader.close()
            precondition(reader.anchor() == nil && reader.resource(url: url) == nil)
            precondition(reader.releaseFrame(lease: tile.lease))
            precondition(!reader.releaseFrame(lease: tile.lease))
            precondition(reader.frame() == nil)
        }
        let row: [UInt8] = [10, 20, 30, 255, 255, 255, 255, 255]
        precondition(retained == Data(row + row))
        print("PASS Swift/UniFFI: resource, UTF-16 anchor, RGBA8, close and delayed release")
        guard CommandLine.arguments.count == 2 else { return }
        let fixtures = URL(fileURLWithPath: CommandLine.arguments[1])
        let store = fixtures.deletingLastPathComponent().appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: store, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: store) }
        let clock = ProbeClock()
        func open(_ name: String, version: UInt32 = 1) throws -> ReadingSession {
            try ReadingSession(requiredVersion: version, path: fixtures.appendingPathComponent(name).path,
                               directory: store.path, clock: clock, expires: 100)
        }
        do { _ = try open("rtl.epub", version: 2); fatalError("accepted unknown protocol") }
        catch ReadingError.UnsupportedVersion {}
        let layout = PageLayout(width: 320, height: 480, zoom: 1, rotation: 0, dpr: 2)
        let book = try open("rtl.epub")
        let info = try book.info()
        precondition(info.rtl && info.toc == ["Page 1", "Page 2", "Page 3", "Page 4"])
        let frame = try book.render(index: 2, layout: layout)
        let chapter = frame.chapter!
        let html = book.resource(token: frame.lease, url: chapter.url)!
        precondition(html.mime == "application/xhtml+xml" && String(decoding: html.bytes, as: UTF8.self).contains("third"))
        precondition(book.resource(token: frame.lease, url: chapter.url + "?stale") == nil)
        let source = chapter.texts.first { $0.text.contains("third") }!
        let third = (source.text as NSString).range(of: "third")
        let range = BookSelection.epub(start: Endpoint(path: source.path, offset: UInt64(third.location)),
                                       end: Endpoint(path: source.path, offset: UInt64(NSMaxRange(third))))
        _ = try book.confirm(token: frame.lease)
        let marks = try book.highlight(token: frame.lease, selection: range, nonce: "test")
        precondition(marks == [range])
        book.close()
        let outstanding = try book.usage()
        precondition(outstanding.leases == 1 && outstanding.reserved > 0)
        precondition(book.releaseFrame(lease: frame.lease) && !book.releaseFrame(lease: frame.lease))
        let reopened = try open("rtl.epub")
        let saved = try reopened.info()
        precondition(saved.restored && saved.initial == 2)
        let next = try reopened.render(index: saved.initial, layout: layout)
        let restored = try reopened.confirm(token: next.lease)
        precondition(restored == marks)
        precondition(reopened.releaseFrame(lease: next.lease))

        let pdf = try open("offset.pdf")
        var expected: BookSelection?
        for rotation: UInt16 in [0, 90] {
            var options = layout
            options.rotation = rotation
            options.zoom = rotation == 0 ? 1 : 1.5
            let rendered = try pdf.render(index: 0, layout: options)
            let page = rendered.page!
            precondition(page.header == 656 && page.physicalXref == 4904 && page.tiles > 1)
            precondition(page.rgba.contains { $0 < 255 } && page.glyphs.map(\.text).joined() == "This is a PDF 2.0 document")
            let visible = try pdf.confirm(token: rendered.lease)
            let selected = pdf.findPdf(token: rendered.lease, text: "PDF 2.0")!
            precondition(selected == .pdf(start: 10, end: 17))
            let quad = page.glyphs[10].quad
            let hit = pdf.hitPdf(token: rendered.lease, x: (quad[0].x + quad[2].x) / 2, y: (quad[0].y + quad[2].y) / 2)
            precondition(hit == 10)
            if let expected { precondition(visible == [expected]) }
            else { expected = try pdf.highlight(token: rendered.lease, selection: selected, nonce: "test").first }
            precondition(pdf.releaseFrame(lease: rendered.lease))
        }
        clock.expire()
        precondition(reopened.resource(token: next.lease, url: next.chapter!.url) == nil)
        for session in [book, reopened, pdf] {
            session.close()
            let usage = try session.usage()
            precondition(usage.handles == 0 && usage.leases == 0 && usage.reserved == 0)
        }
        print("PASS Swift/UniFFI: RTL XHTML, rotated PDF tiles, source selection, sidecars, expiry and zero leases")
    }
}
