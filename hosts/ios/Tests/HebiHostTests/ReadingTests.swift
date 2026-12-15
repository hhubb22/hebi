import XCTest
import UIKit
import WebKit
@testable import HebiHost

final class TestClock: SessionClock, @unchecked Sendable {
    private let lock = NSLock()
    private var time: UInt64 = 0
    func now() -> UInt64 { lock.withLock { time } }
    func expire() { lock.withLock { time = 60_000 } }
}

@MainActor
private final class SchemeTask: NSObject, WKURLSchemeTask {
    let request = URLRequest(url: URL(string: "hebi-reader://book/1/chapter.xhtml")!)
    var events: [String] = []
    var stop: (() -> Void)?
    func didReceive(_ response: URLResponse) { events.append("response"); stop?() }
    func didReceive(_ data: Data) { events.append("data") }
    func didFinish() { events.append("finished") }
    func didFailWithError(_ error: Error) { events.append("failed") }
}

final class ReadingTests: XCTestCase {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)

    override func tearDownWithError() throws {
        if FileManager.default.fileExists(atPath: directory.path) {
            try FileManager.default.removeItem(at: directory)
        }
    }

    func fixture(_ name: String) throws -> URL {
        let bundle = Bundle(for: ReadingTests.self)
        let url = bundle.url(forResource: (name as NSString).lastPathComponent, withExtension: nil,
                             subdirectory: name.contains("/") ? "fixtures/matrix" : "fixtures")
        if name == "rtl.epub" || name == "offset.pdf" {
            try XCTSkipIf(url == nil, "External sample not imported: \(name)")
        }
        return try XCTUnwrap(url, "Missing test resource: \(name)")
    }

    @MainActor
    func open(_ name: String, clock: SessionClock? = nil, expires: UInt64 = .max) async throws -> ReadingView {
        let file = try fixture(name)
        let window = try XCTUnwrap(UIApplication.shared.delegate?.window ?? nil)
        // A hard-coded top edge can put the reader under the status bar on newer phones.
        let top = max(60, window.safeAreaLayoutGuide.layoutFrame.minY)
        let book = try await ReadingView.open(file: file, directory: directory,
            frame: CGRect(x: 0, y: top, width: 320, height: 480), clock: clock, expires: expires)
        window.addSubview(book.view)
        try await book.show(index: book.index)
        XCTAssertFalse(book.view.isHidden)
        XCTAssertTrue(book.view.window === window)
        let usage = try await book.usage()
        XCTAssertEqual(usage.handles, 1)
        XCTAssertEqual(usage.leases, 0)
        XCTAssertGreaterThan(usage.reserved, 0)
        return book
    }

    @MainActor
    func drain(_ book: ReadingView) async throws {
        book.close()
        let usage = try await book.usage()
        XCTAssertEqual(usage, SessionUsage(handles: 0, leases: 0, reserved: 0))
        XCTAssertNil(book.view.window)
        XCTAssertTrue(book.view.subviews.isEmpty)
    }

    @MainActor
    func matrixImage(_ book: ReadingView) async throws -> UIImage {
        let view = book.view
        XCTAssertNotNil(view.window)
        XCTAssertFalse(view.isHidden)
        view.layoutIfNeeded()
        let image: UIImage
        if let web = book.webView {
            // Snapshot the mounted WebKit surface, not the entire app window.
            XCTAssertTrue(web.superview === view)
            XCTAssertEqual(web.frame, view.bounds)
            let config = WKSnapshotConfiguration()
            config.rect = web.bounds
            config.afterScreenUpdates = true
            image = try await withCheckedThrowingContinuation { result in
                web.takeSnapshot(with: config) { snapshot, error in
                    if let snapshot { result.resume(returning: snapshot) }
                    else { result.resume(throwing: error ?? URLError(.cannotDecodeContentData)) }
                }
            }
        } else {
            // Include the visible scroll viewport and its restored highlight layer.
            image = UIGraphicsImageRenderer(bounds: view.bounds).image { _ in
                XCTAssertTrue(view.drawHierarchy(in: view.bounds, afterScreenUpdates: true))
            }
        }
        return image
    }

    @MainActor
    func attachReopened(_ book: ReadingView, name: String) async throws {
        let image = try await matrixImage(book)
        let attachment = XCTAttachment(image: image, quality: .original)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    @MainActor
    func testStaticAssetsAndSelection() async throws {
        let book = try await open("styled.epub")
        defer { book.close() }
        let web = try XCTUnwrap(book.webView)
        XCTAssertFalse(web.configuration.websiteDataStore.isPersistent)
        XCTAssertFalse(web.configuration.defaultWebpagePreferences.allowsContentJavaScript)
        let loaded = try await web.callAsyncJavaScript("""
            const img = document.querySelector('img');
            await img.decode();
            const faces = await document.fonts.load('18px MoonFace', 'Blue');
            const style = getComputedStyle(document.querySelector('p'));
            return document.contentType === 'application/xhtml+xml' && !document.querySelector('script') &&
                document.querySelector('link').href.startsWith('hebi-reader://book/') &&
                img.src.startsWith('hebi-reader://book/') && img.naturalWidth === 2 && img.naturalHeight === 1 &&
                img.getBoundingClientRect().width === 80 && style.color === 'rgb(18, 52, 86)' &&
                style.fontFamily.includes('MoonFace') && faces.length === 1 && faces[0].status === 'loaded';
            """, arguments: [:], in: nil, contentWorld: .defaultClient)
        XCTAssertEqual(loaded as? Bool, true)
        let range = try await book.select("Blue moon")
        XCTAssertEqual(range.text, "Blue moon")
        XCTAssertEqual(range.selection, .epub(start: Endpoint(path: [3, 0, 0], offset: 3),
                                              end: Endpoint(path: [3, 0, 1, 0], offset: 4)))
        let selected = try await book.select()
        XCTAssertEqual(selected.selection, range.selection)
        try await book.save(selected)
        XCTAssertEqual(book.marks, [range.selection])
        let overlay = try await web.callAsyncJavaScript("""
            return [...document.querySelectorAll('[data-hebi-overlay]')].some(n => n.getBoundingClientRect().width > 0);
            """, arguments: [:], in: nil, contentWorld: .defaultClient)
        XCTAssertEqual(overlay as? Bool, true)
        try await drain(book)
    }

    @MainActor
    func testRTLReading() async throws {
        let original = try Data(contentsOf: fixture("rtl.epub"))
        let book = try await open("rtl.epub")
        defer { book.close() }
        XCTAssertTrue(book.info.rtl)
        XCTAssertEqual(book.info.toc, ["Page 1", "Page 2", "Page 3", "Page 4"])
        for (i, word) in ["first", "second", "third", "last"].enumerated() {
            if i > 0 { try await book.turn(left: true) }
            XCTAssertEqual(book.index, i)
            let found = try await book.select(word)
            XCTAssertEqual(found.text, word)
            XCTAssertGreaterThan(found.rect.width, 0)
        }
        try await book.show(index: XCTUnwrap(book.info.toc.firstIndex(of: "Page 3")))
        let before = try await book.select("third")
        XCTAssertEqual(before.selection, .epub(start: Endpoint(path: [3, 3, 0], offset: 22),
                                               end: Endpoint(path: [3, 3, 0], offset: 27)))
        try await book.save(before)
        book.view.frame.size.width = 230
        try await book.show(index: 2, fontSize: 30)
        let after = try await book.select("third")
        XCTAssertEqual(after.selection, before.selection)
        XCTAssertGreaterThan(after.rect.height, before.rect.height)
        XCTAssertEqual(book.marks, [before.selection])
        do { try await book.save(before); XCTFail("Accepted a previous mount") }
        catch ReadingError.Stale {}
        try await drain(book)
        let again = try await open("rtl.epub")
        defer { again.close() }
        XCTAssertTrue(again.info.restored)
        XCTAssertEqual(again.index, 2)
        XCTAssertEqual(again.marks, [before.selection])
        try await attachReopened(again, name: "reopened-rtl")
        let word = try await again.select("third")
        XCTAssertEqual(word.selection, before.selection)
        try await drain(again)
        XCTAssertEqual(try Data(contentsOf: fixture("rtl.epub")), original)
    }

    @MainActor
    func testTwoPageTurn() async throws {
        let book = try await open("two-pages.pdf")
        defer { book.close() }
        XCTAssertEqual(book.page?.page, 3)
        let first = try XCTUnwrap(book.page?.rgba)
        try await book.turn(left: false)
        XCTAssertEqual(book.page?.page, 4)
        XCTAssertNotEqual(book.page?.rgba, first)
        let second = try await book.select("Second page")
        XCTAssertEqual(second.text, "Second page")
        try await book.turn(left: true)
        XCTAssertEqual(book.page?.page, 3)
        XCTAssertEqual(book.page?.rgba, first)
        try await drain(book)
    }

    @MainActor
    func testOffsetReading() async throws {
        let original = try Data(contentsOf: fixture("offset.pdf"))
        let book = try await open("offset.pdf")
        defer { book.close() }
        let expected = BookSelection.pdf(start: 10, end: 17)
        var rects: [CGRect] = []
        for step in 0...2 {
            if step > 0 { try await book.show(index: 0, zoom: 1.5, rotation: step == 1 ? 0 : 90) }
            XCTAssertNil(book.webView)
            let page = try XCTUnwrap(book.page)
            XCTAssertEqual(page.header, 656)
            XCTAssertEqual(page.physicalXref, 4904)
            XCTAssertEqual(page.page, 4)
            XCTAssertGreaterThan(page.tiles, 1)
            XCTAssertEqual(page.rgba.count, Int(page.stride * page.height))
            XCTAssertTrue(page.rgba.contains { $0 != 255 })
            XCTAssertEqual(book.imageView?.image?.cgImage?.width, Int(page.width))
            XCTAssertNotNil(book.imageView?.window)
            XCTAssertEqual(page.glyphs.map(\.text).joined(), "This is a PDF 2.0 document")
            let hit = page.glyphs[10]
            XCTAssertEqual(hit.stream, 6)
            XCTAssertEqual(hit.index, 10)
            let center = CGPoint(x: (hit.quad[0].x + hit.quad[2].x) / (2 * page.dpr),
                                 y: (hit.quad[0].y + hit.quad[2].y) / (2 * page.dpr))
            let glyph = try await book.hitPDF(center)
            XCTAssertEqual(glyph.text, "P")
            XCTAssertEqual(glyph.selection, .pdf(start: 10, end: 11))
            let range = try await book.select("PDF 2.0")
            XCTAssertEqual(range.text, "PDF 2.0")
            XCTAssertEqual(range.selection, expected)
            rects.append(range.rect)
            if step == 0 { try await book.save(range) }
            XCTAssertEqual(book.marks, [expected])
        }
        XCTAssertGreaterThan(rects[1].width, rects[0].width)
        XCTAssertGreaterThan(rects[2].height, rects[2].width)
        try await drain(book)
        let again = try await open("offset.pdf")
        defer { again.close() }
        XCTAssertTrue(again.info.restored)
        XCTAssertEqual(again.marks, [expected])
        XCTAssertTrue(again.imageView?.layer.sublayers?.contains { $0.name == "hebi" } == true)
        try await attachReopened(again, name: "reopened-offset")
        try await drain(again)
        XCTAssertEqual(try Data(contentsOf: fixture("offset.pdf")), original)
    }

    @MainActor
    func testSuspendedExpiry() async throws {
        for name in ["styled.epub", "two-pages.pdf"] {
            let clock = TestClock()
            let book = try await open(name, clock: clock, expires: 60_000)
            defer { book.close() }
            let center = NotificationCenter.default
            center.post(name: UIApplication.willResignActiveNotification, object: UIApplication.shared)
            XCTAssertTrue(book.view.isHidden)
            XCTAssertTrue(book.view.subviews.isEmpty)
            center.post(name: UIApplication.didEnterBackgroundNotification, object: UIApplication.shared)
            clock.expire()
            center.post(name: UIApplication.didBecomeActiveNotification, object: UIApplication.shared)
            XCTAssertTrue(book.closed)
            XCTAssertTrue(book.view.isHidden)
            XCTAssertNil(book.imageView)
            XCTAssertNil(book.webView)
            try await drain(book)
        }
    }

    @MainActor
    func testSchemeCancellation() async throws {
        let worker = DispatchQueue(label: "hebi.test.scheme")
        let handler = ChapterScheme(worker: worker) { _ in WebAsset(mime: "text/html", bytes: Data([65])) }
        let web = handler.makeView(frame: .zero)
        let stopped = SchemeTask(), reentrant = SchemeTask(), control = SchemeTask()
        handler.webView(web, start: stopped)
        handler.webView(web, stop: stopped)
        reentrant.stop = { [weak reentrant] in
            if let reentrant { handler.webView(web, stop: reentrant) }
        }
        handler.webView(web, start: reentrant)
        handler.webView(web, start: control)
        await withCheckedContinuation { done in
            worker.async { DispatchQueue.main.async { done.resume() } }
        }
        XCTAssertTrue(stopped.events.isEmpty)
        XCTAssertEqual(reentrant.events, ["response"])
        XCTAssertEqual(control.events, ["response", "data", "finished"])
        handler.close()
    }

    @MainActor
    func testCloseDuringNavigation() async throws {
        let book = try await open("styled.epub")
        let web = try XCTUnwrap(book.webView)
        let scheme = try XCTUnwrap(web.configuration.urlSchemeHandler(forURLScheme: "hebi-reader") as? ChapterScheme)
        // Hold the response behind the real WKWebView reload, then retire it.
        book.worker.suspend()
        web.reloadFromOrigin()
        for _ in 0..<200 where scheme.pendingCount == 0 {
            try? await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertGreaterThan(scheme.pendingCount, 0)
        book.close()
        XCTAssertEqual(scheme.pendingCount, 0)
        book.worker.resume()
        try await drain(book)
        XCTAssertTrue(book.view.isHidden)
        XCTAssertNil(web.window)
        XCTAssertNil(book.webView)
    }

    func testHandshakeAndLeases() async throws {
        let path = try fixture("styled.epub").path
        let directory = self.directory.path
        try await DispatchQueue(label: "hebi.test.lease").readBook {
            let clock = TestClock()
            func create(_ version: UInt32) throws -> ReadingSession {
                try ReadingSession(requiredVersion: version, path: path, directory: directory, clock: clock, expires: 60_000)
            }
            try FileManager.default.createDirectory(atPath: directory, withIntermediateDirectories: true)
            XCTAssertThrowsError(try create(2)) { XCTAssertEqual($0 as? ReadingError, .UnsupportedVersion) }
            let session = try create(1)
            defer { session.close() }
            let layout = PageLayout(width: 320, height: 480, zoom: 1, rotation: 0, dpr: 2)
            let old = try session.render(index: 0, layout: layout)
            XCTAssertThrowsError(try session.render(index: 0, layout: layout))
            XCTAssertTrue(session.releaseFrame(lease: old.lease))
            let new = try session.render(index: 0, layout: layout)
            XCTAssertFalse(session.releaseFrame(lease: old.lease))
            XCTAssertThrowsError(try session.confirm(token: old.lease))
            XCTAssertNil(session.resource(token: new.lease, url: try XCTUnwrap(old.chapter?.url)))
            let url = try XCTUnwrap(new.chapter?.url)
            XCTAssertNotNil(session.resource(token: new.lease, url: url))
            XCTAssertNil(session.resource(token: new.lease, url: url + "?query"))
            clock.expire()
            XCTAssertNil(session.resource(token: new.lease, url: url))
            XCTAssertThrowsError(try session.confirm(token: new.lease))
            session.close()
            let held = try session.usage()
            XCTAssertGreaterThan(held.reserved, 0)
            XCTAssertEqual(held.leases, 1)
            XCTAssertTrue(session.releaseFrame(lease: new.lease))
            XCTAssertFalse(session.releaseFrame(lease: new.lease))
            XCTAssertEqual(try session.usage(), SessionUsage(handles: 0, leases: 0, reserved: 0))
        }
    }

    private func crc32(_ data: Data) -> UInt32 {
        var crc: UInt32 = 0xffff_ffff
        for byte in data {
            crc ^= UInt32(byte)
            for _ in 0..<8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & (0 &- (crc & 1)))
            }
        }
        return ~crc
    }

    private func storedZip(_ entries: [(String, Data)]) -> Data {
        var out = Data()
        var central = Data()
        func append16(_ target: inout Data, _ value: UInt16) {
            var v = value.littleEndian
            withUnsafeBytes(of: &v) { target.append(contentsOf: $0) }
        }
        func append32(_ target: inout Data, _ value: UInt32) {
            var v = value.littleEndian
            withUnsafeBytes(of: &v) { target.append(contentsOf: $0) }
        }
        for (name, data) in entries {
            let nameData = Data(name.utf8)
            let offset = UInt32(out.count)
            let crc = crc32(data)
            let len = UInt32(data.count)
            let nlen = UInt16(nameData.count)
            append32(&out, 0x0403_4b50)
            append16(&out, 20)
            append16(&out, 0)
            append16(&out, 0)
            append32(&out, 0)
            append32(&out, crc)
            append32(&out, len)
            append32(&out, len)
            append16(&out, nlen)
            append16(&out, 0)
            out.append(nameData)
            out.append(data)

            append32(&central, 0x0201_4b50)
            append16(&central, 20)
            append16(&central, 20)
            append16(&central, 0)
            append16(&central, 0)
            append32(&central, 0)
            append32(&central, crc)
            append32(&central, len)
            append32(&central, len)
            append16(&central, nlen)
            append16(&central, 0)
            append16(&central, 0)
            append16(&central, 0)
            append16(&central, 0)
            append32(&central, 0)
            append32(&central, offset)
            central.append(nameData)
        }
        let cdOffset = UInt32(out.count)
        let cdSize = UInt32(central.count)
        let count = UInt16(entries.count)
        out.append(central)
        append32(&out, 0x0605_4b50)
        append16(&out, 0)
        append16(&out, 0)
        append16(&out, count)
        append16(&out, count)
        append32(&out, cdSize)
        append32(&out, cdOffset)
        append16(&out, 0)
        return out
    }

    @MainActor
    func testInternalLinkNavigation() async throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = directory.appendingPathComponent("links.epub")
        let epub = storedZip([
            ("mimetype", Data("application/epub+zip".utf8)),
            ("META-INF/container.xml", Data("""
                <container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
                <rootfile full-path="EPUB/package.opf" media-type="application/oebps-package+xml"/>
                </rootfiles></container>
                """.utf8)),
            ("EPUB/package.opf", Data("""
                <package xmlns="http://www.idpf.org/2007/opf" version="3.0">
                <metadata><dc:title xmlns:dc="http://purl.org/dc/elements/1.1/">Links</dc:title></metadata>
                <manifest>
                  <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
                  <item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/>
                  <item id="c2" href="c2.xhtml" media-type="application/xhtml+xml"/>
                </manifest>
                <spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>
                """.utf8)),
            ("EPUB/nav.xhtml", Data("""
                <html xmlns="http://www.w3.org/1999/xhtml" xmlns:e="http://www.idpf.org/2007/ops">
                <body><nav e:type="toc"><ol><li><a href="c1.xhtml">One</a></li><li><a href="c2.xhtml">Two</a></li></ol></nav></body></html>
                """.utf8)),
            ("EPUB/c1.xhtml", Data("""
                <html xmlns="http://www.w3.org/1999/xhtml"><head><title>One</title></head><body>
                <p><a href="c2.xhtml#target">Jump</a></p></body></html>
                """.utf8)),
            ("EPUB/c2.xhtml", Data("""
                <html xmlns="http://www.w3.org/1999/xhtml"><head><title>Two</title></head><body>
                <p style="margin-bottom: 1200px">Intro</p><p id="target">Destination</p></body></html>
                """.utf8)),
        ])
        try epub.write(to: file)
        let window = try XCTUnwrap(UIApplication.shared.delegate?.window ?? nil)
        let top = max(60, window.safeAreaLayoutGuide.layoutFrame.minY)
        let book = try await ReadingView.open(file: file, directory: directory.appendingPathComponent("store"),
                                              frame: CGRect(x: 0, y: top, width: 320, height: 480))
        defer { book.close() }
        window.addSubview(book.view)
        try await book.show(index: 0)
        let web0 = try XCTUnwrap(book.webView)
        XCTAssertFalse(web0.configuration.defaultWebpagePreferences.allowsContentJavaScript)
        let href = try await web0.callAsyncJavaScript(
            "return document.querySelector('a[data-hebi-link=\"0\"]')?.getAttribute('href');",
            arguments: [:], in: nil, contentWorld: .defaultClient) as? String
        XCTAssertEqual(href, "#hebi-link-0")
        _ = try await web0.callAsyncJavaScript(
            "document.querySelector('a[data-hebi-link=\"0\"]').click(); return true;",
            arguments: [:], in: nil, contentWorld: .defaultClient)
        for _ in 0..<200 where book.index != 1 {
            try? await Task.sleep(for: .milliseconds(25))
        }
        XCTAssertEqual(book.index, 1)
        let web1 = try XCTUnwrap(book.webView)
        XCTAssertFalse(web1.configuration.defaultWebpagePreferences.allowsContentJavaScript)
        let scrolled = try await web1.callAsyncJavaScript(
            "return window.scrollY > 0 && document.getElementById('target')?.textContent === 'Destination';",
            arguments: [:], in: nil, contentWorld: .defaultClient) as? Bool
        XCTAssertEqual(scrolled, true)
        try await drain(book)
    }
}
