import UIKit
import XCTest
@testable import HebiHost

// Find the CSS reference square in the actual snapshot. The safe area and the
// content viewport can have different origins even at the same pixel scale.
func sampleBox(_ image: UIImage, _ rect: [Double], _ viewport: Double, _ mark: [Double]) throws -> CGRect {
    let bitmap = try XCTUnwrap(image.cgImage)
    let scale = Double(bitmap.width) / viewport
    let corner = try XCTUnwrap(bitmap.cropping(to: CGRect(x: 0, y: 0, width: 128, height: 128)))
    let w = corner.width, h = corner.height
    var pixels = [UInt8](repeating: 0, count: 4 * w * h)
    try pixels.withUnsafeMutableBytes { raw in
        let ctx = try XCTUnwrap(CGContext(data: raw.baseAddress, width: w, height: h,
                                         bitsPerComponent: 8, bytesPerRow: w * 4, space: CGColorSpaceCreateDeviceRGB(),
                                         bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        ctx.draw(corner, in: CGRect(x: 0, y: 0, width: w, height: h))
    }
    let dots = (0..<(w*h)).filter { i in
        pixels[4*i] > 200 && pixels[4*i+1] < 100 && pixels[4*i+2] > 200
    }
    XCTAssertEqual(Double(dots.count), 16 * scale * scale, accuracy: 8 * scale)
    let first = try XCTUnwrap(dots.first)
    let x = Double(first % w) + (rect[0] - mark[0]) * scale
    let y = Double(first / w) + (rect[1] - mark[1]) * scale
    let crop = CGRect(x: x, y: y, width: rect[2] * scale, height: rect[3] * scale).integral
    XCTAssertTrue(CGRect(x: 0, y: 0, width: bitmap.width, height: bitmap.height).contains(crop))
    return crop
}

// Use screenshot ink, not writing-mode, to distinguish upright and rotated glyphs.
func measureInk(_ image: UIImage, _ crop: CGRect) throws -> [[Int]] {
    let glyph = try XCTUnwrap(image.cgImage?.cropping(to: crop))
    let w = glyph.width, h = glyph.height
    var pixels = [UInt8](repeating: 255, count: w * h)
    try pixels.withUnsafeMutableBytes { raw in
        let ctx = try XCTUnwrap(CGContext(data: raw.baseAddress, width: w, height: h,
                                         bitsPerComponent: 8, bytesPerRow: w, space: CGColorSpaceCreateDeviceGray(),
                                         bitmapInfo: CGImageAlphaInfo.none.rawValue))
        ctx.draw(glyph, in: CGRect(x: 0, y: 0, width: w, height: h))
    }
    var rows = [Int](repeating: 0, count: h), cols = [Int](repeating: 0, count: w)
    for i in pixels.indices where pixels[i] < 140 {
        rows[i / w] += 1
        cols[i % w] += 1
    }
    return [rows, cols]
}

@MainActor
private struct Inspector {
    let page: PageSurface
    let view: UIImageView
    let data: Record

    init(_ book: ReadingView) throws {
        page = try XCTUnwrap(book.page)
        view = try XCTUnwrap(book.imageView)
        data = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(page.details.utf8)) as? Record)
        XCTAssertEqual(view.image?.cgImage?.width, Int(page.width))
        XCTAssertNotNil(view.window)
        XCTAssertTrue(page.rgba.contains { $0 < 240 })
    }

    func items(_ key: String) throws -> [Record] { try XCTUnwrap(data[key] as? [Record]) }

    func project(_ x: Double, _ y: Double) -> CGPoint {
        let m = page.matrix
        return CGPoint(x: (m[0]*x + m[2]*y + m[4]) / page.dpr,
                       y: (m[1]*x + m[3]*y + m[5]) / page.dpr)
    }

    func rgb(_ p: CGPoint) throws -> [Int] {
        let x = Int(p.x * page.dpr), y = Int(p.y * page.dpr)
        guard x >= 0, y >= 0, x < Int(page.width), y < Int(page.height) else { throw ReadingError.Invalid }
        let i = y * Int(page.stride) + x * 4
        return page.rgba[i..<(i+3)].map(Int.init)
    }

    func present(_ text: String?, at point: CGPoint) throws -> String? {
        view.viewWithTag(300)?.removeFromSuperview()
        guard let text else { return nil }
        let label = UILabel()
        label.text = text
        label.tag = 300
        label.backgroundColor = .yellow
        label.sizeToFit()
        label.center = point
        view.addSubview(label)
        let scroll = try XCTUnwrap(view.superview as? UIScrollView)
        scroll.scrollRectToVisible(label.convert(label.bounds, to: scroll), animated: false)
        XCTAssertNotNil(label.window)
        XCTAssertEqual(label.center.x, point.x, accuracy: 1 / page.dpr)
        XCTAssertEqual(label.center.y, point.y, accuracy: 1 / page.dpr)
        return label.text
    }

    func tap(_ point: CGPoint) throws -> Record? {
        for item in try items("notes") {
            let rect = try XCTUnwrap(item["rect"] as? [Double])
            let a = project(rect[0], rect[1]), b = project(rect[2], rect[3])
            if CGRect(x: a.x, y: a.y, width: b.x - a.x, height: b.y - a.y).standardized.contains(point) {
                let quad = try XCTUnwrap((item["quads"] as? [[[Double]]])?.first)
                return ["page": page.page, "annotation": try XCTUnwrap(item["annotation"]),
                        "quad": quad.flatMap { $0 }, "text": try XCTUnwrap(present(item["text"] as? String, at: point))]
            }
        }
        _ = try present(nil, at: point)
        return nil
    }

    func destination(_ item: Record) throws -> Record {
        let xyz = try XCTUnwrap(item["xyz"] as? [Double])
        return ["page": page.page, "outline": try XCTUnwrap(item["outline"]), "xyz": xyz,
                "text": try XCTUnwrap(present(item["text"] as? String, at: project(xyz[0], xyz[1])))]
    }

    func figure() throws -> Record {
        let item = try XCTUnwrap(items("figures").first)
        let quad = try XCTUnwrap(item["quad"] as? [[Double]])
        let a = quad[0], b = quad[2]
        var colors = Set<[Int]>()
        for i in 1..<30 {
            for j in 1..<20 {
                let x = a[0] + (b[0]-a[0]) * Double(i)/30
                let y = a[1] + (b[1]-a[1]) * Double(j)/20
                colors.insert(try rgb(project(x, y)))
            }
        }
        XCTAssertGreaterThan(colors.count, 2)
        let center = project((a[0]+b[0])/2, (a[1]+b[1])/2)
        return ["page": page.page, "structure": try XCTUnwrap(item["structure"]),
                "mcid": try XCTUnwrap(item["mcid"]), "bbox": (a+b).map { ($0*1000).rounded()/1000 },
                "text": try XCTUnwrap(present(item["text"] as? String, at: center)), "alt": try XCTUnwrap(item["alt"])]
    }
}

extension ReadingTests {
    @MainActor
    func pdfActions(_ book: ReadingView, _ req: MatrixRequest, _ out: URL, _ row: inout Record) async throws {
        let info = try Inspector(book)
        let page = info.page
        if req.case == "annotation" {
            let note = try XCTUnwrap(info.items("notes").first)
            var popups = [Any]()
            for action in req.actions {
                let xy = action.dropFirst(4).split(separator: ",").compactMap { Double($0) }
                let point = info.project(xy[0], xy[1])
                let hit = try info.tap(point)
                popups.append(hit?["text"] ?? NSNull())
                if hit != nil {
                    row["screen"] = ["rect": try XCTUnwrap(note["rect"]), "appearance": try XCTUnwrap(note["appearance"]),
                                     "rgb": try info.rgb(point)]
                }
            }
            row["operation"] = ["popups": popups]
        } else if req.case == "utf8" {
            let outline = try info.items("outline").map { try info.destination($0) }
            let figure = try info.figure()
            let title = try XCTUnwrap(info.data["title"] as? String)
            book.view.accessibilityLabel = title
            row["screen"] = ["title": try XCTUnwrap(book.view.accessibilityLabel),
                             "image": try XCTUnwrap(info.items("figures").first?["image"]),
                             "heading": page.glyphs.filter { $0.mcid == 0 }.map(\.text).joined()]
            row["operation"] = ["outlineTop": try outline.map { try XCTUnwrap($0["xyz"] as? [Double])[1] },
                                "figureStructure": try XCTUnwrap(figure["structure"])]
        } else {
            let text = page.glyphs.map(\.text).joined()
            let value = try await book.select(String(req.actions[0].dropFirst(7)))
            try await book.save(value)
            let streams = try info.items("streams")
            row["screen"] = ["text": text]
            if req.case == "simple" {
                try page.rgba.write(to: out.appendingPathComponent("simple.rgba"))
                row["raster"] = [page.width as Any, page.height as Any, page.matrix as Any]
                row["operation"] = ["selection": value.text, "streams": streams.compactMap { $0["id"] }]
            } else if req.case == "incremental" {
                let counts = req.actions.map { text.components(separatedBy: String($0.dropFirst(7))).count - 1 }
                row["operation"] = ["version": try XCTUnwrap(info.data["version"]),
                                    "streamOffset": try XCTUnwrap(streams.first?["offset"]), "searchCounts": counts]
            } else {
                row["operation"] = ["physicalXref": page.physicalXref, "selection": value.text]
            }
        }
    }

    @MainActor
    func pdfHits(_ book: ReadingView, _ req: MatrixRequest) async throws -> [Record] {
        let info = try Inspector(book), page = info.page
        if ["simple", "incremental", "offset"].contains(req.case) {
            XCTAssertEqual(book.marks.count, 1)
            XCTAssertTrue(info.view.layer.sublayers?.contains { $0.name == "hebi" } == true)
        }
        var hits = [Record]()
        for target in req.points {
            if let interval = target["glyphs"] as? [Int] {
                func hit(_ index: Int) async throws -> Int {
                    let glyph = try XCTUnwrap(page.glyphs.first {
                        Int($0.index) == index && Int($0.stream) == target["stream"] as? Int &&
                            $0.mcid.map(Int.init) == target["mcid"] as? Int
                    })
                    let a = glyph.quad[0], b = glyph.quad[2]
                    let tapped = try await book.hitPDF(CGPoint(x: (a.x+b.x)/(2*page.dpr), y: (a.y+b.y)/(2*page.dpr)))
                    guard case let .pdf(start, _) = tapped.selection else { throw ReadingError.Invalid }
                    return Int(start)
                }
                let a = try await hit(interval[0]), b = try await hit(interval[1]-1)
                guard a <= b else { throw ReadingError.Invalid }
                let first = page.glyphs[a], last = page.glyphs[b]
                var entry: Record = ["page": page.page, "stream": first.stream,
                    "glyphs": [first.index, last.index+1], "text": page.glyphs[a...b].map(\.text).joined(),
                    "origin": first.origin.map { ($0*1000).rounded()/1000 }]
                entry["mcid"] = first.mcid
                hits.append(entry)
            } else if let id = target["outline"] as? Int {
                let item = try XCTUnwrap(info.items("outline").first { $0["outline"] as? Int == id })
                hits.append(try info.destination(item))
            } else if target["annotation"] != nil {
                let note = try XCTUnwrap(info.items("notes").first)
                let rect = try XCTUnwrap(note["rect"] as? [Double])
                hits.append(try XCTUnwrap(info.tap(info.project((rect[0]+rect[2])/2, (rect[1]+rect[3])/2))))
            } else { hits.append(try info.figure()) }
        }
        return hits
    }
}
