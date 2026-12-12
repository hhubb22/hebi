import Foundation

// Exercise the generated Swift API without requiring UIKit or WebKit.
@main
struct AbiProbe {
    static func main() {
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
    }
}
