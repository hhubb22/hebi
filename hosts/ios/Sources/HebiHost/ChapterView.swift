import UIKit
import WebKit

extension DispatchQueue {
    func readBook<T>(_ task: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            async { continuation.resume(with: Result(catching: task)) }
        }
    }
}

// Kept separate from ChapterView because the configuration retains its handler.
@MainActor
final class ChapterScheme: NSObject, WKURLSchemeHandler {
    let worker: DispatchQueue
    private let available: () -> Bool
    private let fetch: @Sendable (String) -> WebAsset?
    private var pending: [UUID: WKURLSchemeTask] = [:]
    var pendingCount: Int { pending.count }
    private(set) var closed = false

    init(worker: DispatchQueue, available: @escaping () -> Bool = { true },
         fetch: @escaping @Sendable (String) -> WebAsset?) {
        self.worker = worker
        self.available = available
        self.fetch = fetch
    }

    func makeView(frame: CGRect) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = false
        config.setURLSchemeHandler(self, forURLScheme: "hebi-reader")
        return WKWebView(frame: frame, configuration: config)
    }

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        guard !closed, available(), let url = task.request.url, task.request.httpMethod == "GET" else {
            task.didFailWithError(URLError(.unsupportedURL))
            return
        }
        let request = UUID()
        pending[request] = task
        worker.async { [weak self, fetch] in
            let data = fetch(url.absoluteString)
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

    private func reply(_ request: UUID, _ url: URL, _ asset: WebAsset?) {
        guard let task = pending[request] else { return }
        guard available(), let asset else {
            pending.removeValue(forKey: request)
            task.didFailWithError(URLError(.noPermissionsToReadFile))
            return
        }
        var headers = ["Content-Type": asset.mime, "Cache-Control": "no-store", "X-Content-Type-Options": "nosniff",
                       "Content-Security-Policy": "default-src 'none'; style-src 'unsafe-inline' hebi-reader:; img-src hebi-reader:; font-src hebi-reader:"]
        // WebKit may treat a custom scheme as an opaque origin for font loads.
        if asset.mime.hasPrefix("font/") || asset.mime.hasPrefix("application/font-") || asset.mime == "application/vnd.ms-opentype" {
            headers["Access-Control-Allow-Origin"] = "*"
        }
        guard let response = HTTPURLResponse(url: url, statusCode: 200, httpVersion: nil, headerFields: headers) else {
            pending.removeValue(forKey: request)?.didFailWithError(URLError(.badServerResponse))
            return
        }
        task.didReceive(response)
        // WebKit may stop a task from inside either didReceive callback.
        guard available() else {
            pending.removeValue(forKey: request)?.didFailWithError(URLError(.cancelled))
            return
        }
        pending[request]?.didReceive(asset.bytes)
        pending.removeValue(forKey: request)?.didFinish()
    }

    func close() {
        guard !closed else { return }
        closed = true
        pending.removeAll()
    }
}

@MainActor
public final class ChapterView {
    private let reader = ReaderView()
    private let scheme: ChapterScheme
    public let webView: WKWebView

    public init(frame: CGRect) {
        scheme = ChapterScheme(worker: DispatchQueue(label: "hebi.reader")) { [reader] url in
            reader.resource(url: url).map { WebAsset(mime: "text/html", bytes: $0) }
        }
        webView = scheme.makeView(frame: frame)
    }

    public func load() {
        guard !scheme.closed else { return }
        webView.load(URLRequest(url: URL(string: "hebi-reader://book/chapter.html")!))
    }

    // The returned rect is in CSS viewport pixels. Re-query after layout changes.
    public func anchorRect() async throws -> CGRect {
        let anchor = try await scheme.worker.readBook { [reader] in reader.anchor() }
        guard !scheme.closed, let source = anchor else {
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
        let worker = scheme.worker
        worker.async { [weak self, reader] in
            guard let frame = reader.frame() else { return }
            DispatchQueue.main.async { [weak self] in
                defer { worker.async { _ = reader.releaseFrame(lease: frame.lease) } }
                guard let self, !self.scheme.closed else { return }
                present(frame)
            }
        }
    }

    public func close() {
        webView.stopLoading()
        scheme.close()
        scheme.worker.async { [reader] in reader.close() }
        webView.removeFromSuperview()
    }
}
