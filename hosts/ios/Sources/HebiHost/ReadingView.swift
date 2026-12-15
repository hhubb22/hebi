import UIKit
import WebKit

// ContinuousClock advances during device sleep. The callback can also run on
// the Rust executor, including while it waits for a sidecar transaction.
final class ReadingClock: SessionClock {
    private let start = ContinuousClock.now

    func now() -> UInt64 {
        let elapsed = start.duration(to: .now).components
        return UInt64(elapsed.seconds) * 1000 + UInt64(elapsed.attoseconds / 1_000_000_000_000_000)
    }
}

@MainActor
public final class ReadingView: NSObject, WKNavigationDelegate {
    let worker: DispatchQueue
    let session: ReadingSession
    private let clock: SessionClock
    private let expires: UInt64
    private var timer: Task<Void, Never>?
    private var suspended = false
    private var resumeAfterLoad = false
    private var loading = false
    private var navigation: CheckedContinuation<Void, Error>?
    private var chapterURL: URL?
    private var chapterLinks: [ChapterLink] = []
    private var scheme: ChapterScheme?
    private(set) var token: UInt64?
    private(set) var page: PageSurface?
    private(set) var imageView: UIImageView?
    public private(set) var webView: WKWebView?
    public private(set) var closed = false
    public private(set) var index: Int
    public private(set) var marks: [BookSelection] = []
    public private(set) var lastStatus: String?
    public let info: BookInfo
    public let view: UIView

    public static func open(file: URL, directory: URL, frame: CGRect, requiredVersion: UInt32 = 1,
                            clock: SessionClock? = nil, expires: UInt64 = .max) async throws -> ReadingView {
        guard file.isFileURL, directory.isFileURL else { throw URLError(.unsupportedURL) }
        let worker = DispatchQueue(label: "hebi.reading")
        let time = clock ?? ReadingClock()
        let (session, info) = try await worker.readBook {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            let session = try ReadingSession(requiredVersion: requiredVersion, path: file.path,
                                             directory: directory.path, clock: time, expires: expires)
            return (session, try session.info())
        }
        guard time.now() < expires else {
            worker.async { session.close() }
            throw ReadingError.Stale
        }
        return ReadingView(session: session, info: info, worker: worker, frame: frame, clock: time, expires: expires)
    }

    private init(session: ReadingSession, info: BookInfo, worker: DispatchQueue, frame: CGRect,
                 clock: SessionClock, expires: UInt64) {
        self.worker = worker
        self.session = session
        self.info = info
        self.index = Int(info.initial)
        self.clock = clock
        self.expires = expires
        view = UIView(frame: frame)
        super.init()
        view.clipsToBounds = true
        let notifications = NotificationCenter.default
        notifications.addObserver(self, selector: #selector(cover(_:)), name: UIApplication.willResignActiveNotification, object: nil)
        notifications.addObserver(self, selector: #selector(cover(_:)), name: UIApplication.didEnterBackgroundNotification, object: nil)
        notifications.addObserver(self, selector: #selector(resume(_:)), name: UIApplication.didBecomeActiveNotification, object: nil)
        if expires != .max {
            timer = Task { [weak self] in
                while !Task.isCancelled {
                    let now = clock.now()
                    guard now < expires else { self?.close(); return }
                    try? await Task.sleep(for: .milliseconds(Int(min(expires - now, 86_400_000))))
                }
            }
        }
    }

    deinit { timer?.cancel() }

    private var active: Bool { !closed && !suspended && clock.now() < expires }

    func current(_ lease: UInt64) -> Bool { token == lease && active }

    // Remove every old surface synchronously, before UIKit snapshots the app.
    @objc private func cover(_ notification: Notification) {
        resumeAfterLoad = false
        guard !closed, !suspended else { return }
        suspended = true
        clear()
    }

    @objc private func resume(_ notification: Notification) {
        restart()
    }

    private func restart() {
        guard !closed, suspended else { return }
        guard clock.now() < expires else { close(); return }
        // A cancelled mount still owns its frame until show returns.
        if loading { resumeAfterLoad = true; return }
        resumeAfterLoad = false
        suspended = false
        Task { [weak self] in
            guard let self, self.active else { return }
            do { try await self.show(index: self.index) }
            catch { if !self.suspended { self.close() } }
        }
    }

    private func clear() {
        view.isHidden = true
        token = nil
        chapterURL = nil
        chapterLinks = []
        navigation?.resume(throwing: URLError(.cancelled))
        navigation = nil
        webView?.navigationDelegate = nil
        webView?.stopLoading()
        scheme?.close()
        scheme = nil
        webView = nil
        imageView = nil
        page = nil
        marks = []
        view.subviews.forEach { $0.removeFromSuperview() }
    }

    public func close() {
        guard !closed else { return }
        closed = true
        timer?.cancel()
        NotificationCenter.default.removeObserver(self)
        clear()
        view.removeFromSuperview()
        worker.async { [session] in session.close() }
    }

    public func usage() async throws -> SessionUsage {
        try await worker.readBook { [session] in try session.usage() }
    }

    // The table of contents is in logical order, independently of page progression.
    public func turn(left: Bool) async throws {
        try await show(index: index + (left == info.rtl ? 1 : -1))
    }

    public func show(index: Int, fragment: String? = nil, fontSize: Double = 18, zoom: Double = 1, rotation: UInt16 = 0) async throws {
        guard active, !loading, let window = view.window, info.toc.indices.contains(index) else {
            throw ReadingError.Stale
        }
        loading = true
        defer {
            loading = false
            if resumeAfterLoad { restart() }
        }
        clear()
        let layout = PageLayout(width: view.bounds.width, height: view.bounds.height, zoom: zoom,
                                rotation: rotation, dpr: window.screen.scale)
        let frame = try await worker.readBook { [session] in
            try session.render(index: UInt32(index), layout: layout, fragment: fragment)
        }
        let lease = frame.lease
        defer { worker.async { [session] in _ = session.releaseFrame(lease: lease) } }
        guard active, view.window === window else { throw ReadingError.Stale }
        token = lease
        do {
            if let chapter = frame.chapter {
                try await mount(chapter, lease, fontSize)
            } else if let page = frame.page {
                try present(page, lease)
            } else { throw ReadingError.Invalid }
            guard current(lease), view.window === window else { throw ReadingError.Stale }
            self.index = index
            view.isHidden = false
            let saved = try await worker.readBook { [session] in try session.confirm(token: lease) }
            try await display(saved, lease)
        } catch {
            if token == lease { clear() }
            throw error
        }
    }

    private func mount(_ chapter: ChapterMount, _ lease: UInt64, _ fontSize: Double) async throws {
        let handler = ChapterScheme(worker: worker, available: { [weak self] in self?.current(lease) == true }) {
            [session] url in session.resource(token: lease, url: url)
        }
        scheme = handler
        let web = handler.makeView(frame: view.bounds)
        webView = web
        web.navigationDelegate = self
        view.addSubview(web)
        guard let url = URL(string: chapter.url) else { throw URLError(.badURL) }
        chapterURL = url
        chapterLinks = chapter.links
        try await withCheckedThrowingContinuation { continuation in
            navigation = continuation
            if web.load(URLRequest(url: url)) == nil { finish(web, .failure(URLError(.badURL))) }
        }
        guard current(lease), web.url == url else { throw ReadingError.Stale }
        let texts: [[String: Any]] = chapter.texts.map { ["path": $0.path, "text": $0.text] }
        let focus: Any = chapter.focus.map { ["path": $0.path, "offset": $0.offset] } ?? NSNull()
        // The mapper is bundled host code. The publication only supplies data.
        _ = try await web.callAsyncJavaScript(chapter.mapper + """

            window.hebi = new CfiMap(document.documentElement, { occurrence, resource, texts });
            window.endpoint = (point, bias) => ({ occurrence, resource, bias, unit: 'Utf16CodeUnit',
                                                 node_path: point.path, offset: point.offset });
            const style = document.createElementNS(document.documentElement.namespaceURI, 'style');
            style.textContent = 'a[data-hebi-link]:focus-visible { outline: 2px solid #1d4ed8; outline-offset: 2px; }';
            document.head.append(style);
            document.body.style.fontSize = size + 'px';
            document.body.getBoundingClientRect();
            await document.fonts.ready;
            if (focus) {
                const range = window.hebi.project(window.endpoint(focus, 'After'));
                if (!range) throw Error('unmapped chapter focus');
                window.hebi.reveal(range);
            }
            if (!texts.some(t => t.text.trim())) {
                const images = Array.from(document.images);
                const decoded = await Promise.allSettled(images.map(img => img.decode()));
                if (!images.some((img, i) => {
                    if (decoded[i].status !== 'fulfilled' || !img.naturalWidth || !img.naturalHeight) return false;
                    if (getComputedStyle(img).visibility !== 'visible') return false;
                    for (let node = img; node; node = node.parentElement) {
                        if (getComputedStyle(node).opacity === '0') return false;
                    }
                    const r = img.getBoundingClientRect();
                    return r.width > 0 && r.height > 0 && r.right > 0 && r.bottom > 0 &&
                        r.left < innerWidth && r.top < innerHeight;
                })) throw Error('no visible image');
            }
            return true;
            """, arguments: ["occurrence": chapter.occurrence, "resource": chapter.resource,
                             "texts": texts, "size": fontSize, "focus": focus], in: nil, contentWorld: .defaultClient)
    }

    private func present(_ page: PageSurface, _ lease: UInt64) throws {
        guard let provider = CGDataProvider(data: page.rgba as CFData),
              let image = CGImage(width: Int(page.width), height: Int(page.height), bitsPerComponent: 8,
                                  bitsPerPixel: 32, bytesPerRow: Int(page.stride), space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                                  provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
        else { throw ReadingError.Invalid }
        let imageView = UIImageView(image: UIImage(cgImage: image, scale: page.dpr, orientation: .up))
        let scroll = UIScrollView(frame: view.bounds)
        scroll.backgroundColor = .secondarySystemBackground
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.contentSize = CGSize(width: max(scroll.bounds.width, imageView.bounds.width),
                                    height: max(scroll.bounds.height, imageView.bounds.height))
        imageView.center = CGPoint(x: scroll.contentSize.width / 2, y: scroll.contentSize.height / 2)
        scroll.addSubview(imageView)
        guard current(lease) else { throw ReadingError.Stale }
        self.page = page
        self.imageView = imageView
        view.addSubview(scroll)
    }

    public func save(_ range: ReadingRange) async throws {
        guard current(range.token) else { throw ReadingError.Stale }
        let saved = try await worker.readBook { [session] in
            try session.highlight(token: range.token, selection: range.selection, nonce: UUID().uuidString)
        }
        try await display(saved, range.token)
    }

    private func display(_ saved: [BookSelection], _ lease: UInt64) async throws {
        guard current(lease) else { throw ReadingError.Stale }
        try await drawMarks(saved, lease)
        guard current(lease) else { throw ReadingError.Stale }
        marks = saved
    }

    private func finish(_ web: WKWebView, _ result: Result<Void, Error>) {
        guard web === webView else { return }
        navigation?.resume(with: result)
        navigation = nil
    }

    public func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        guard active, webView === self.webView, let chapterURL, let requestURL = action.request.url,
              action.targetFrame?.isMainFrame == true else { return .cancel }
        if requestURL == chapterURL {
            return .allow
        }
        if action.navigationType == .linkActivated,
           var components = URLComponents(url: requestURL, resolvingAgainstBaseURL: false),
           let fragment = components.fragment,
           fragment.hasPrefix("hebi-link-") {
            components.fragment = nil
            if components.url == chapterURL {
                let suffix = fragment.dropFirst("hebi-link-".count)
                if let idx = Int(suffix), chapterLinks.indices.contains(idx),
                   let targetIndex = chapterLinks[idx].index {
                    let targetFragment = chapterLinks[idx].fragment
                    Task { @MainActor [weak self] in
                        guard let self, self.active else { return }
                        do {
                            try await self.show(index: Int(targetIndex), fragment: targetFragment)
                        } catch {
                            self.lastStatus = "Unavailable link"
                        }
                    }
                } else {
                    lastStatus = "Unavailable link"
                }
            }
            return .cancel
        }
        return .cancel
    }

    public func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        finish(webView, .success(()))
    }

    public func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        finish(webView, .failure(error))
    }

    public func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        finish(webView, .failure(error))
    }

    public func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        if webView === self.webView { close() }
    }
}
