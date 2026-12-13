import CryptoKit
import UIKit
import WebKit
import XCTest
@testable import HebiHost

typealias Record = [String: Any]

private func digest(_ data: Data) -> String {
    SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
}

struct MatrixRequest: Decodable {
    let path, sha256, `case`: String
    let actions, phases: [String]
    let targets: [[String: Target]]

    enum Target: Decodable {
        case number(Int), path([Int])
        init(from decoder: Decoder) throws {
            let c = try decoder.singleValueContainer()
            if let n = try? c.decode(Int.self) { self = .number(n) }
            else { self = .path(try c.decode([Int].self)) }
        }
        var value: Any {
            switch self {
            case .number(let n): return n
            case .path(let p): return p
            }
        }
    }

    var points: [Record] { targets.map { $0.mapValues(\.value) } }
}

extension ReadingTests {
    private func matrixFolders() throws -> (URL, URL) {
        let bundle = Bundle(for: ReadingTests.self)
        let root = try XCTUnwrap(bundle.resourceURL).appendingPathComponent("fixtures/matrix")
        try XCTSkipUnless(FileManager.default.fileExists(atPath: root.path), "No external matrix")
        let id = try String(contentsOf: root.appendingPathComponent("run-id"), encoding: .utf8)
        _ = try XCTUnwrap(UUID(uuidString: id))
        let output = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("matrix-" + id)
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        return (root, output)
    }

    @MainActor
    func testNativeMatrix() async throws {
        let (root, output) = try matrixFolders()
        let requests = try JSONDecoder().decode([MatrixRequest].self, from: Data(contentsOf: root.appendingPathComponent("requests.json")))
        XCTAssertEqual(requests.count, 9)
        let executable = try XCTUnwrap(Bundle(for: ReadingTests.self).executableURL)
        let build = digest(try Data(contentsOf: executable))
        for request in requests {
            do {
                try await measure(request, root, output, build)
            } catch {
                XCTFail("\(request.case) failed: \(error)")
            }
        }
    }

    @MainActor
    private func measure(_ req: MatrixRequest, _ root: URL, _ out: URL, _ build: String) async throws {
        let name = req.case
        let file = root.appendingPathComponent(req.path)
        let input = try Data(contentsOf: file)
        XCTAssertEqual(digest(input), req.sha256)
        let start = CACurrentMediaTime()
        var book = try await open("matrix/" + req.path)
        defer { book.close() }
        let first = (CACurrentMediaTime() - start) * 1000
        if name == "simple" {
            // Inspect one-unit strokes on an integral two-pixel grid.
            let width = book.view.bounds.width * UIScreen.main.scale
            try await book.show(index: 0, zoom: 1224 / width)
        }
        let image = try await matrixImage(book)
        let png = try XCTUnwrap(image.pngData())
        try png.write(to: out.appendingPathComponent(name + ".png"))
        let web = book.webView
        var backend = "UIKit RGBA " + UIDevice.current.systemVersion
        if let web {
            let ua = try await web.callAsyncJavaScript("return navigator.userAgent;", arguments: [:], in: nil, contentWorld: .defaultClient)
            backend = "WKWebView " + (ua as? String ?? UIDevice.current.systemVersion)
        }
        let config: Record = [
            "platform": UIDevice.current.systemName + " " + UIDevice.current.systemVersion + " Simulator",
            "backend": backend,
            "viewport": [book.view.bounds.width, book.view.bounds.height], "dpr": UIScreen.main.scale,
            "permissions": "local test grant", "input": "bundle snapshot", "color": "DeviceRGB",
            "font": web == nil ? "Helvetica substitute" : "WebKit, embedded fonts, Liberation Sans"
        ]
        var row: Record = [
            "case": name, "host": "ios", "sha256": digest(input), "build": build,
            "frameSha256": digest(png), "config": config, "firstPaintMs": first,
            "readBytes": input.count, "kind": "reading", "status": "pass"
        ]
        var hits = [String: [Record]]()
        let source = try String(contentsOf: root.appendingPathComponent("matrix.js"), encoding: .utf8)
        let late = try Data(contentsOf: root.appendingPathComponent("late.ttf")).base64EncodedString()
        if web != nil { try await epubActions(book, req, source, out, &row) }
        else { try await pdfActions(book, req, out, &row) }
        var savedIndex = book.index
        for phase in req.phases {
            if phase == "reopen" {
                savedIndex = book.index
                try await drain(book)
                book = try await open("matrix/" + req.path)
                XCTAssertTrue(book.info.restored)
                XCTAssertEqual(book.index, savedIndex)
            }
            if web != nil {
                hits[phase] = try await epubHits(book, req, phase, source, late, &row)
            } else {
                if phase == "zoom" || phase == "rotate" {
                    try await book.show(index: 0, zoom: 1.5, rotation: phase == "rotate" ? 90 : 0)
                }
                hits[phase] = try await pdfHits(book, req)
            }
            print("M1 \(name) \(phase) \(hits[phase]?.count ?? 0)")
        }
        try await attachReopened(book, name: "matrix-" + name)
        try await drain(book)
        XCTAssertEqual(try Data(contentsOf: file), input)
        row["hits"] = hits
        try JSONSerialization.data(withJSONObject: row).write(to: out.appendingPathComponent(name + ".json"))
    }

    @MainActor
    func probe(_ book: ReadingView, _ source: String, _ action: String, _ arg: Any = "") async throws -> Any? {
        let web = try XCTUnwrap(book.webView)
        return try await web.callAsyncJavaScript(source + "\nreturn probe(action,arg);",
            arguments: ["action": action, "arg": arg], in: nil, contentWorld: .defaultClient)
    }

    @MainActor
    private func epubActions(_ book: ReadingView, _ req: MatrixRequest, _ source: String,
                             _ out: URL, _ row: inout Record) async throws {
        if req.case == "font" {
            let value = try await probe(book, source, "font") as? Record
            let result = try XCTUnwrap(value)
            row["family"] = result["family"]
            row["screen"] = Record()
            row["operation"] = ["selected": try XCTUnwrap(result["selected"])]
            return
        }
        var pages = [book.index + 1], flows = [String]()
        func flow(_ selector: String) async throws -> String {
            let direction = try await probe(book, source, "flow", selector)
            return try XCTUnwrap(direction as? String)
        }
        if req.case == "writing" { flows.append(try await flow("p:last-of-type")) }
        let rtl = req.case == "rtl"
        // Lay out the actual chapter controls in the test reader, then inspect their positions.
        let strip = UIStackView(frame: CGRect(x: 0, y: 544, width: 320, height: 36))
        defer { strip.removeFromSuperview() }
        if rtl {
            XCTAssertTrue(book.info.rtl)
            strip.distribution = .fillEqually
            strip.semanticContentAttribute = book.info.rtl ? .forceRightToLeft : .forceLeftToRight
            for (i, title) in book.info.toc.enumerated() {
                let label = UILabel()
                label.text = title
                label.tag = i + 1
                strip.addArrangedSubview(label)
            }
            book.view.window?.addSubview(strip)
            strip.layoutIfNeeded()
            let slots = strip.arrangedSubviews.sorted { $0.frame.minX < $1.frame.minX }
            XCTAssertTrue(slots.allSatisfy { $0.window != nil && $0.frame.width > 0 })
            let axis = try await flow("p")
            row["screen"] = ["slotsLeftToRight": slots.map(\.tag), "textAxis": String(axis.prefix(while: { $0 != "-" }))]
        }
        for command in req.actions {
            if command == "next" || command == "previous" {
                try await book.turn(left: (command == "next") == book.info.rtl)
            } else if command.hasPrefix("toc:") {
                let n = try XCTUnwrap(Int(command.dropFirst(4)))
                let slot = try XCTUnwrap(strip.arrangedSubviews.first { $0.tag == n })
                try await book.show(index: slot.tag - 1)
            } else { continue }
            pages.append(book.index + 1)
            if req.case == "writing" && flows.count <= book.index { flows.append(try await flow("p:last-of-type")) }
        }
        if rtl {
            let target = try XCTUnwrap(req.points.first { ($0["occurrence"] as? Int) == book.index })
            let value = try await probe(book, source, "select", target) as? Record
            row["operation"] = ["pages": pages, "tocTarget": try XCTUnwrap(value?["resource"])]
        } else if req.case == "writing" {
            row["screen"] = ["lineDirections": flows]
            row["operation"] = ["pages": pages]
        } else {
            row["screen"] = ["columns": try await flow("p:nth-of-type(2)")]
            var ink = [[[Int]]](), boxes = [[CGFloat]]()
            for (index, target) in req.points.enumerated() {
                XCTAssertEqual(target["occurrence"] as? Int, book.index)
                let value = try await probe(book, source, "ink", target) as? Record
                let rect = try XCTUnwrap(value?["rect"] as? [Double])
                let viewport = try XCTUnwrap(value?["viewport"] as? [Double])
                let mark = try XCTUnwrap(value?["mark"] as? [Double])
                let image = try await matrixImage(book)
                let file = out.appendingPathComponent("ink-\(index).png")
                try XCTUnwrap(image.pngData()).write(to: file)
                let box = try sampleBox(image, rect, viewport[0], mark)
                boxes.append([box.minX, box.minY, box.width, box.height])
                ink.append(try measureInk(image, box))
            }
            row["ink"] = ink
            row["pixelBoxes"] = boxes
        }
    }

    @MainActor
    private func epubHits(_ book: ReadingView, _ req: MatrixRequest, _ phase: String, _ source: String,
                          _ late: String, _ row: inout Record) async throws -> [Record] {
        let small = phase == "viewport" || phase == "fontLoad"
        book.view.frame.size.width = small ? 245 : 320
        var output = [Record](), pairs = [String]()
        var mounted: Int?
        for target in req.points {
            let i = try XCTUnwrap(target["occurrence"] as? Int)
            if mounted != i {
                try await book.show(index: i, fontSize: phase == "initial" || phase == "reopen" ? 18 : 24)
                mounted = i
                if phase == "fontLoad" {
                    _ = try await probe(book, source, "load", late)
                    var ready = false
                    for _ in 0..<100 {
                        let value = try await probe(book, source, "ready")
                        if let loaded = value as? Bool { ready = loaded; break }
                        try await Task.sleep(for: .milliseconds(20))
                    }
                    XCTAssertTrue(ready, "Late font did not invalidate layout")
                }
            }
            let value = try await probe(book, source, "select", target) as? Record
            let hit = try XCTUnwrap(value?["hit"] as? Record)
            let range = try await book.select()
            if phase == "initial" {
                if req.case == "orientation" {
                    if output.count % 2 == 0 { pairs.append("") }
                    pairs[pairs.count - 1] += range.text
                }
                try await book.save(range)
            }
            XCTAssertTrue(book.marks.contains(range.selection))
            output.append(hit)
        }
        if !pairs.isEmpty {
            row["operation"] = ["selectedPairs": pairs]
        }
        return output
    }
}

extension ReadingTests {
    @MainActor
    func testNativeHeap() async throws {
        let (_, output) = try matrixFolders()
        var samples = [Record]()
        for (name, last) in [("pkg-spine-progression_rtl.epub", 3), ("race.pdf", 0)] {
            let baseline = simulatorHeap(reset: true)
            let book = try await open("matrix/" + name)
            defer { book.close() }
            XCTAssertEqual(book.index, 0)
            for index in [1, 2, last] {
                try await book.show(index: index)
                XCTAssertEqual(book.index, index)
            }
            let peak = simulatorHeap(reset: false)
            XCTAssertGreaterThan(peak, baseline)
            samples.append(["file": name, "baselineBytes": baseline, "peakBytes": peak])
            try await drain(book)
        }
        try JSONSerialization.data(withJSONObject: samples).write(to: output.appendingPathComponent("heap.json"))
    }

    @MainActor
    func testNativeRace() async throws {
        let (_, output) = try matrixFolders()
        let clock = TestClock()
        let reader = try await open("matrix/race.pdf", clock: clock, expires: 60_000)
        defer { reader.close() }
        let range = try await reader.select("Alpha")
        // Queue the real file transaction before replacing the frame, then deliver it late.
        let transaction = AsyncThrowingStream<[BookSelection], Error> { continuation in
            reader.worker.async { [session = reader.session, token = range.token, selection = range.selection] in
                do {
                    let saved = try session.highlight(token: token, selection: selection, nonce: "race-A")
                    continuation.yield(saved)
                    continuation.finish()
                } catch { continuation.finish(throwing: error) }
            }
        }
        try await reader.show(index: 1)
        try await reader.show(index: 2, zoom: 1.5, rotation: 90)
        var receipts = transaction.makeAsyncIterator()
        let receipt = try await receipts.next()
        XCTAssertEqual(receipt, [range.selection])
        XCTAssertFalse(reader.current(range.token))
        XCTAssertEqual(reader.index, 2)
        XCTAssertTrue(reader.marks.isEmpty)
        let current = try XCTUnwrap(reader.token)
        for token in [range.token, current, current] {
            do { _ = try reader.session.confirm(token: token); XCTFail("accepted duplicate or stale display") }
            catch ReadingError.Stale {}
        }
        for _ in 0..<2 {
            do { try await reader.save(range); XCTFail("accepted a stale selection") }
            catch ReadingError.Stale {}
        }
        try await drain(reader)
        // The same document name with a different revision must not inherit A or C.
        let replacement = directory.appendingPathComponent("race.pdf")
        try FileManager.default.copyItem(at: fixture("two-pages.pdf"), to: replacement)
        let changed = try await ReadingView.open(file: replacement, directory: directory,
            frame: CGRect(x: 0, y: 60, width: 320, height: 480))
        defer { changed.close() }
        let window = try XCTUnwrap(UIApplication.shared.delegate?.window ?? nil)
        window.addSubview(changed.view)
        try await changed.show(index: changed.index)
        XCTAssertFalse(changed.info.restored)
        XCTAssertTrue(changed.marks.isEmpty)
        try await drain(changed)
        let again = try await open("matrix/race.pdf", clock: clock, expires: 60_000)
        defer { again.close() }
        XCTAssertEqual(again.index, 2)
        XCTAssertTrue(again.info.restored)
        XCTAssertTrue(again.marks.isEmpty)
        try await again.show(index: 0)
        XCTAssertEqual(again.marks, [range.selection])
        let count = again.marks.count
        let last = try XCTUnwrap(again.token)
        again.view.isHidden = true
        try again.session.revoke()
        XCTAssertNil(again.session.hitPdf(token: last, x: 32, y: 80))
        XCTAssertThrowsError(try again.session.confirm(token: last))
        clock.expire()
        do { try await again.show(index: 1); XCTFail("accepted an expired grant") }
        catch ReadingError.Stale {}
        try await drain(again)
        let result = ["reopenedIndex": again.info.initial, "highlightsOnA": UInt32(count)]
        try JSONSerialization.data(withJSONObject: result).write(to: output.appendingPathComponent("race.json"))
    }
}
