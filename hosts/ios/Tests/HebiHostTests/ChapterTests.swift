import XCTest
import UIKit
import WebKit
@testable import HebiHost

@MainActor
private final class Loaded: NSObject, WKNavigationDelegate {
    let ready = XCTestExpectation(description: "scheme response loaded")
    private(set) var outcome: Result<Void, Error>?

    private func finish(_ result: Result<Void, Error>) {
        guard outcome == nil else { return }
        outcome = result
        ready.fulfill()
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        finish(.success(()))
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        finish(.failure(error))
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        finish(.failure(error))
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        finish(.failure(NSError(domain: WKErrorDomain, code: WKError.Code.webContentProcessTerminated.rawValue)))
    }
}

final class ChapterTests: XCTestCase {
    @MainActor
    func testSchemeAndAnchor() async throws {
        let chapter = ChapterView(frame: CGRect(x: 0, y: 0, width: 220, height: 400))
        defer { chapter.close() }
        let window = try XCTUnwrap(UIApplication.shared.delegate?.window ?? nil)
        window.addSubview(chapter.webView)
        let listener = Loaded()
        chapter.webView.navigationDelegate = listener
        chapter.load()
        // Keep the weak navigation delegate alive and never query an unloaded DOM.
        await fulfillment(of: [listener.ready], timeout: 60)
        guard let outcome = listener.outcome else { return }
        try outcome.get()
        XCTAssertEqual(chapter.webView.url?.absoluteString, "hebi-reader://book/chapter.html")
        let rect = try await chapter.anchorRect()
        XCTAssertGreaterThan(rect.width, 0)
        XCTAssertGreaterThan(rect.height, 0)
        let painted = expectation(description: "CPU RGBA")
        chapter.draw { frame in
            XCTAssertEqual(frame.stride, 8)
            let row: [UInt8] = [10,20,30,255,255,255,255,255]
            XCTAssertEqual(frame.rgba, Data(row + row))
            painted.fulfill()
        }
        await fulfillment(of: [painted], timeout: 5)
    }

    @MainActor
    func testCloseWhileWorking() async {
        let late = expectation(description: "late presentation")
        late.isInverted = true
        weak var destroyed: ChapterView?
        do {
            let chapter = ChapterView(frame: .zero)
            destroyed = chapter
            chapter.load()
            chapter.draw { _ in late.fulfill() }
            chapter.close()
        }
        await fulfillment(of: [late], timeout: 0.5)
        XCTAssertNil(destroyed)
    }

    func testExplicitRelease() throws {
        let reader = ReaderView()
        let frame = try XCTUnwrap(reader.frame())
        XCTAssertNil(reader.frame())
        reader.close()
        XCTAssertTrue(reader.releaseFrame(lease: frame.lease))
        XCTAssertFalse(reader.releaseFrame(lease: frame.lease))
        XCTAssertNil(reader.resource(url: "hebi-reader://book/chapter.html"))
    }
}
