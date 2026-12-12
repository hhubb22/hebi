import UIKit
import WebKit

// Kept separate from ChapterView because the configuration retains its handler.
@MainActor
private final class ChapterScheme: NSObject, WKURLSchemeHandler {
    let reader = ReaderView()
    let worker = DispatchQueue(label: "hebi.reader")
    private var pending: [UUID: WKURLSchemeTask] = [:]
    private(set) var closed = false

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        guard !closed, let url = task.request.url, task.request.httpMethod == "GET" else {
            task.didFailWithError(URLError(.unsupportedURL))
            return
        }
        let request = UUID()
        pending[request] = task
        worker.async { [weak self, reader] in
            let data = reader.resource(url: url.absoluteString)
            DispatchQueue.main.async { [weak self] in
                self?.reply(request, url, data)
            }
        }
    }

    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {
        if let id = pending.first(where: { $0.value === task })?.key {
            pending.removeValue(forKey: id)
        }
    }

    private func reply(_ request: UUID, _ url: URL, _ data: Data?) {
        guard let task = pending[request] else { return }
        guard let data else {
            pending.removeValue(forKey: request)
            task.didFailWithError(URLError(.noPermissionsToReadFile))
            return
        }
        task.didReceive(URLResponse(url: url, mimeType: "text/html",
                                   expectedContentLength: data.count, textEncodingName: "utf-8"))
        // WebKit may stop a task from inside either didReceive callback.
        pending[request]?.didReceive(data)
        pending.removeValue(forKey: request)?.didFinish()
    }

    func close() {
        guard !closed else { return }
        closed = true
        pending.removeAll()
        reader.close()
    }
}

@MainActor
public final class ChapterView {
    private let scheme = ChapterScheme()
    public let webView: WKWebView

    public init(frame: CGRect) {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = false
        config.setURLSchemeHandler(scheme, forURLScheme: "hebi-reader")
        webView = WKWebView(frame: frame, configuration: config)
    }

    public func load() {
        guard !scheme.closed else { return }
        webView.load(URLRequest(url: URL(string: "hebi-reader://book/chapter.html")!))
    }

    // The returned rect is in CSS viewport pixels. Re-query after layout changes.
    public func anchorRect() async throws -> CGRect {
        guard !scheme.closed, let source = scheme.reader.anchor() else {
            throw URLError(.cancelled)
        }
        let value = try await webView.callAsyncJavaScript("""
            const node = document.getElementById(element).firstChild;
            const range = document.createRange();
            range.setStart(node, start);
            range.setEnd(node, end);
            if (range.toString() !== 'anchor') throw new Error('stale anchor');
            const r = range.getBoundingClientRect();
            return [r.x, r.y, r.width, r.height];
            """, arguments: ["element": source.element, "start": Int(source.start),
                             "end": Int(source.end)], in: nil, contentWorld: .defaultClient)
        guard !scheme.closed, let v = value as? [NSNumber], v.count == 4 else {
            throw URLError(.cancelled)
        }
        return CGRect(x: v[0].doubleValue, y: v[1].doubleValue,
                      width: v[2].doubleValue, height: v[3].doubleValue)
    }

    // The callback consumes the frame synchronously. The host must copy pixels
    // if its surface will need them beyond this call.
    public func draw(_ present: @escaping (Frame) -> Void) {
        guard !scheme.closed else { return }
        scheme.worker.async { [weak self, reader = scheme.reader] in
            guard let frame = reader.frame() else { return }
            DispatchQueue.main.async { [weak self] in
                defer { _ = reader.releaseFrame(lease: frame.lease) }
                guard let self, !self.scheme.closed else { return }
                present(frame)
            }
        }
    }

    public func close() {
        webView.stopLoading()
        scheme.close()
        webView.removeFromSuperview()
    }
}
