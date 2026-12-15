using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Windows.Forms;
using System.Xml;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;
using Context = Microsoft.Web.WebView2.Core.CoreWebView2WebResourceContext;

static partial class Probe {
    static readonly string Base = AppDomain.CurrentDomain.BaseDirectory;
    static readonly string Map = File.ReadAllText(Path.Combine(Base, "cfi-map.js"));

    sealed class PageCanvas : PictureBox {
        // Exercise the same WinForms event path without taking over the desktop pointer.
        public void Press(Point p) { OnMouseDown(new MouseEventArgs(MouseButtons.Left, 1, p.X, p.Y, 0)); }
        public void Release(Point p) { OnMouseUp(new MouseEventArgs(MouseButtons.Left, 1, p.X, p.Y, 0)); }
    }

    sealed class Window : Form {
        public ulong Id, Token;
        public Meta Book;
        public Frame Page;
        public Marks Notes;
        public Span Selection;
        public int Index;
        public Task Last;
        public readonly TaskCompletionSource<bool> ClosedView = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        public readonly ComboBox Toc = new ComboBox { DropDownStyle = ComboBoxStyle.DropDownList, Width = 120 };
        public readonly Button Next = new Button(), Previous = new Button();
        public readonly Button More = new Button { Text = "+", Width = 36 };
        public readonly Button Rotate = new Button { Text = "Rotate" };
        public readonly Button Save = new Button { Text = "Highlight" };
        public readonly PageCanvas Canvas = new PageCanvas();
        public readonly HashSet<string> Served = new HashSet<string>();
        readonly FlowLayoutPanel bar = new FlowLayoutPanel { Dock = DockStyle.Top, AutoSize = true, Enabled = false };
        readonly Button less = new Button { Text = "-", Width = 36 };
        readonly Label status = new Label { AutoSize = true, Padding = new Padding(2, 6, 0, 0) };
        public WebView2 Web { get { return web; } }
        WebView2 web;
        int size = 100, rotation;
        TaskCompletionSource<bool> navigation;
        ulong navigationId;
        bool painted, progressSaved;
        ulong downFrame;
        Point down;

        public Window(bool right) {
            StartPosition = FormStartPosition.Manual;
            ClientSize = new Size(696, 630);
            Location = new Point(right ? Math.Max(0, Screen.PrimaryScreen.WorkingArea.Width - Width) : 0, 24);
            Controls.Add(bar);
            Previous.Click += (s,e) => Start(() => Render(Index - 1));
            Next.Click += (s,e) => Start(() => Render(Index + 1));
            Toc.SelectedIndexChanged += (s,e) => {
                if (bar.Enabled && Toc.SelectedIndex != Index) Start(() => Render(Toc.SelectedIndex));
            };
            less.Click += (s,e) => { size -= 25; Start(() => Render(Index)); };
            More.Click += (s,e) => { size += 25; Start(() => Render(Index)); };
            Rotate.Click += (s,e) => { rotation = (rotation + 90) % 360; Start(() => Render(Index)); };
            Save.Click += (s,e) => Start(Highlight);
        }

        public async Task Open(string path, string store) {
            using (var meta = Request(0, 0, new { type = "open", path, store })) {
                Id = meta.Owner;
                Require(Id != 0, "cannot open snapshot: " + path);
                Book = Json.Deserialize<Meta>(Utf8.GetString(meta.Copy(Id)));
            }
            Text = "Hebi | " + Path.GetFileName(path) + " | view " + Id;
            Console.WriteLine("open view={0} revision={1} pages={2} restored={3}", Id,
                Book.revision["Stable"], Book.toc.Length, Book.restored);
            for (int i = 0; i < Book.toc.Length; i++) Toc.Items.Add(Book.toc[i] ?? "Page " + (i + 1));
            Previous.Text = Book.rtl ? "Prev >" : "< Prev";
            Next.Text = Book.rtl ? "< Next" : "Next >";
            bar.Controls.AddRange(new Control[] { Book.rtl ? Next : Previous, Toc, Book.rtl ? Previous : Next,
                less, More, Rotate, Save, status });
            Rotate.Visible = !Book.epub;
            if (Book.epub) {
                web = new WebView2 { Dock = DockStyle.Fill, CreationProperties = new CoreWebView2CreationProperties {
                    UserDataFolder = Path.Combine(Base, "profile"), IsInPrivateModeEnabled = true } };
                Controls.Add(web);
                web.BringToFront();
            } else {
                var panel = new Panel { Dock = DockStyle.Fill, AutoScroll = true, BackColor = Color.DimGray };
                panel.Controls.Add(Canvas);
                Controls.Add(panel);
                panel.BringToFront();
                Canvas.Paint += (s,e) => {
                    painted = true;
                    if (Notes != null) foreach (object mark in Notes.marks) PaintRange(e.Graphics, Json.ConvertToType<Span>(mark), Color.Gold);
                    if (Selection != null) PaintRange(e.Graphics, Selection, Color.DeepSkyBlue);
                };
                Canvas.MouseDown += (s,e) => { down = e.Location; downFrame = Token; };
                Canvas.MouseUp += (s,e) => {
                    if (downFrame == Token) SelectGlyphs(down, e.Location);
                    downFrame = 0;
                };
            }
            Show();
            if (web != null) await InitWeb();
            Start(() => Render(Book.index));
            await Last;
        }

        protected override void Dispose(bool disposing) {
            if (disposing && Id != 0) {
                ulong old = Id;
                Id = Token = 0;
                if (navigation != null) navigation.TrySetCanceled();
                if (Canvas.Image != null) Canvas.Image.Dispose();
                Canvas.Dispose();
                bool drained = hebi_close(old);
                ClosedView.TrySetResult(drained);
                Require(drained, "reader did not drain on close");
            }
            base.Dispose(disposing);
        }

        async void Start(Func<Task> operation) {
            bar.Enabled = false;
            try { Last = operation(); await Last; }
            catch (Exception error) {
                if (Id != 0) { Console.Error.WriteLine(error); Text = "Hebi | " + error.Message; }
                return;
            }
            if (Id != 0) bar.Enabled = true;
        }

        async Task Render(int index, string fragment = null) {
            Page = Call<Frame>(Id, Token, new { type = "render", index, scale = size / 100.0, rotation, fragment });
            ulong pending = Token = Page.frame;
            Selection = null;
            Notes = null;
            if (web != null) await Mount();
            else DrawTiles();
            Require(Id != 0 && Token == pending, "retired frame");
            Index = Toc.SelectedIndex = index;
            Previous.Enabled = index > 0;
            Next.Enabled = index + 1 < Book.toc.Length;
            less.Enabled = size > 50;
            More.Enabled = size < 200;
            var notes = Call<Marks>(Id, pending, new { type = "confirm" });
            progressSaved = notes.saved;
            await Overlay(notes);
            Console.WriteLine("display view={0} frame={1} index={2} size={3}% rotation={4} progress={5} notes={6} visible={7}",
                Id, Token, index, size, rotation, Notes.saved, Notes.count, Notes.marks.Length);
        }

        async Task Highlight() {
            ulong frame = Token;
            object selection = Selection == null ? null : new { pdf = Selection };
            if (web != null) {
                string endpoints = await Script(@"(() => {
                    const s = getSelection(); if (s.isCollapsed) return null;
                    const p = window.hebi.read(s.getRangeAt(0));
                    return p.kind === 'source' ? {epub:{start:p.start, end:p.end}} : null;
                })()");
                selection = Json.DeserializeObject(endpoints);
            }
            if (Id == 0 || Token != frame) return;
            if (selection == null) { status.Text = "Select text"; return; }
            await Overlay(Call<Marks>(Id, frame, new { type = "highlight", selection, nonce = Guid.NewGuid().ToString("N") }));
        }

        async Task Overlay(Marks notes) {
            Notes = notes;
            status.Text = size + "% | " + notes.count + (notes.count == 1 ? " mark" : " marks") + (progressSaved ? "" : " | other writer");
            Selection = null;
            if (web == null) { Canvas.Refresh(); return; }
            string result = await Script(@"(marks => {
                getSelection().removeAllRanges();
                const ranges = marks.map(m => window.hebi.project(m.start,m.end));
                if (ranges.some(r => !r)) return false;
                CSS.highlights.set('hebi', new Highlight(...ranges));
                return true;
            })(" + Json.Serialize(notes.marks) + ")");
            Require(result == "true", "stale CFI projection");
        }

        public string Prefix { get { return "https://book-" + Id + ".invalid/" + Token + "/"; } }

        async Task InitWeb() {
            await web.EnsureCoreWebView2Async(null);
            var core = web.CoreWebView2;
            Console.WriteLine("WebView2 {0} view={1}", core.Environment.BrowserVersionString, Id);
            core.Settings.IsScriptEnabled = false;
            core.Settings.AreHostObjectsAllowed = false;
            core.Settings.IsWebMessageEnabled = false;
            core.Settings.AreDefaultContextMenusEnabled = false;
            core.NewWindowRequested += (s,e) => e.Handled = true;
            core.NavigationStarting += (s,e) => {
                string linkPrefix = Prefix + "chapter#hebi-link-";
                if (Id != 0 && navigation == null && e.Uri.StartsWith(linkPrefix, StringComparison.Ordinal)) {
                    e.Cancel = true;
                    int idx;
                    if (int.TryParse(e.Uri.Substring(linkPrefix.Length), out idx) &&
                        Page != null && Page.chapter != null && Page.chapter.links != null &&
                        idx >= 0 && idx < Page.chapter.links.Length && Page.chapter.links[idx] != null) {
                        var target = Page.chapter.links[idx];
                        BeginInvoke(new Action(() => {
                            if (Id != 0 && bar.Enabled) Start(() => Render(target.index, target.fragment));
                        }));
                    } else {
                        BeginInvoke(new Action(() => { if (Id != 0) status.Text = "Unavailable link"; }));
                    }
                    return;
                }
                e.Cancel = Id == 0 || navigation == null || navigationId != 0 || e.Uri != Prefix + "chapter";
                if (!e.Cancel) navigationId = e.NavigationId;
            };
            core.NavigationCompleted += (s,e) => {
                var pending = navigation;
                if (Id != 0 && pending != null && e.NavigationId == navigationId) {
                    bool success = e.IsSuccess;
                    BeginInvoke(new Action(() => pending.TrySetResult(success)));
                }
            };
            core.AddWebResourceRequestedFilter("*", Context.All, CoreWebView2WebResourceRequestSourceKinds.All);
            core.WebResourceRequested += (s,e) => {
                var env = core.Environment;
                e.Response = env.CreateWebResourceResponse(null, 403, "Denied", "");
                if (Id == 0 || e.Request.Method != "GET" || !e.Request.Uri.StartsWith(Prefix, StringComparison.Ordinal)) return;
                string key = e.Request.Uri.Substring(Prefix.Length), mime;
                if (key == "chapter" && e.ResourceContext == Context.Document) mime = "application/xhtml+xml";
                else if (!Page.assets.TryGetValue(key, out mime) || e.ResourceContext != (mime == "text/css" ? Context.Stylesheet :
                    mime.StartsWith("image/", StringComparison.Ordinal) ? Context.Image : Context.Font)) return;
                try {
                    using (var buffer = Request(Id, Token, new { type = "resource", key })) {
                        var bytes = MapUrls(buffer.Copy(Id), mime);
                        var stream = new MemoryStream(bytes, false);
                        e.Response = env.CreateWebResourceResponse(stream, 200, "OK", "Content-Type: " + mime +
                            "\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: " +
                            "default-src 'none'; base-uri 'none'; form-action 'none'; style-src 'self' 'unsafe-inline'; img-src 'self'; font-src 'self'");
                        Served.Add(mime);
                    }
                } catch (Exception error) {
                    if (navigation != null) navigation.TrySetException(error);
                    else Console.Error.WriteLine(error);
                }
            };
        }

        // Resolve only the core's opaque identifiers relative to this frame.
        // Replacing strings in the full XML could corrupt the source text map.
        public static byte[] MapUrls(byte[] bytes, string mime) {
            Func<string,string> css = s => s.Replace("url('hebi-resource:", "url('./hebi-resource:");
            if (mime == "text/css") return Utf8.GetBytes(css(Utf8.GetString(bytes)));
            if (mime != "application/xhtml+xml") return bytes;
            var xml = new XmlDocument { PreserveWhitespace = true, XmlResolver = null };
            xml.LoadXml(Utf8.GetString(bytes));
            foreach (XmlAttribute a in xml.SelectNodes("//@src | //@href")) {
                if (a.Value.StartsWith("hebi-resource:", StringComparison.Ordinal)) a.Value = "./" + a.Value;
            }
            foreach (XmlNode n in xml.SelectNodes("//@style | //*[local-name()='style']")) n.InnerText = css(n.InnerText);
            return Utf8.GetBytes(xml.OuterXml);
        }

        public Task<string> Script(string script) { return web.CoreWebView2.ExecuteScriptAsync(script); }

        async Task Mount() {
            Served.Clear();
            navigationId = 0;
            navigation = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            var core = web.CoreWebView2;
            string url = Prefix + "chapter";
            core.Navigate(url);
            Require(await navigation.Task && core.Source == url && Served.Contains("application/xhtml+xml"), "chapter navigation");
            navigation = null;
            string result = await Script("(() => {\n" + Map + @"
                const chapter = " + Json.Serialize(Page.chapter) + @";
                window.hebi = new CfiMap(document.documentElement, chapter);
                const style = document.createElementNS(document.documentElement.namespaceURI, 'style');
                style.textContent = 'body { margin: 32px; color: #24332f; font: " + size / 5 + @"px/1.6 Georgia, serif; }' +
                    '::highlight(hebi) { background: #ffdf72; color: #202020; }' +
                    'a[data-hebi-link]:focus-visible { outline: 2px solid #1d4ed8; outline-offset: 2px; }';
                document.head.append(style);
                if (document.contentType !== 'application/xhtml+xml') return false;
                if (chapter.focus) {
                    const range = window.hebi.project(chapter.focus);
                    if (!range) return false;
                    window.hebi.reveal(range);
                }
                if (chapter.texts.some(t => t.text.trim())) {
                    document.body.style.fontSize = '" + size / 5 + @"px';
                    return document.body.getBoundingClientRect().height > 0;
                }
                return Array.from(document.images).some(img => {
                    if (!img.complete || !img.naturalWidth || !img.naturalHeight ||
                        !img.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
                    const r = img.getBoundingClientRect();
                    return r.width > 0 && r.height > 0 && r.right > 0 && r.bottom > 0 &&
                        r.left < innerWidth && r.top < innerHeight;
                });
            })()");
            Require(result == "true", "chapter source map or layout");
            using (var stream = new MemoryStream()) await core.CapturePreviewAsync(CoreWebView2CapturePreviewImageFormat.Png, stream);
        }

        void DrawTiles() {
            int w = Page.width, h = Page.height;
            Require(w > 0 && h > 0 && w <= 8192 && h <= 8192 && w*h <= (8 << 20) && Page.rows > 0 && Page.rows <= 8192, "page limits");
            var bitmap = new Bitmap(w, h, PixelFormat.Format32bppArgb);
            try {
                var bits = bitmap.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.WriteOnly, bitmap.PixelFormat);
                try {
                    Require(bits.Stride == w * 4, "bitmap stride");
                    for (int y = 0; y < h; y += Page.rows) {
                        using (var tile = Request(Id, Token, new { type = "tile", y })) {
                            var bytes = tile.Copy(Id, w, Math.Min(Page.rows, h-y));
                            for (int i = 0; i < bytes.Length; i += 4) {
                                byte red = bytes[i]; bytes[i] = bytes[i+2]; bytes[i+2] = red;
                            }
                            Marshal.Copy(bytes, 0, IntPtr.Add(bits.Scan0, checked(y * bits.Stride)), bytes.Length);
                        }
                    }
                } finally { bitmap.UnlockBits(bits); }
            } catch { bitmap.Dispose(); throw; }
            var previous = Canvas.Image;
            Canvas.Size = bitmap.Size;
            Canvas.Image = bitmap;
            if (previous != null) previous.Dispose();
            painted = false;
            Canvas.Refresh();
            Require(painted, "bitmap was not presented");
        }

        void PaintRange(Graphics graphics, Span span, Color color) {
            using (var brush = new SolidBrush(Color.FromArgb(104, color))) {
                for (int i = span.start; i < span.end; i++)
                    graphics.FillPolygon(brush, Page.glyphs[i].quad.Select(p => new PointF(p[0], p[1])).ToArray());
            }
        }

        public int? Hit(Point p) {
            return Call<Dictionary<string,int?>>(Id, Token, new { type = "hit", point = new[] { p.X, p.Y } })["hit"];
        }

        void SelectGlyphs(Point a, Point b) {
            if (!bar.Enabled) return;
            int? first = Hit(a), last = Hit(b);
            Selection = first.HasValue && last.HasValue ? new Span { start = Math.Min(first.Value, last.Value),
                end = Math.Max(first.Value, last.Value) + 1 } : null;
            Canvas.Refresh();
        }

        public async Task Screenshot(string file) {
            using (var image = new Bitmap(ClientSize.Width, ClientSize.Height)) {
                bar.DrawToBitmap(image, bar.Bounds);
                if (web != null) {
                    using (var stream = new MemoryStream()) {
                        await web.CoreWebView2.CapturePreviewAsync(CoreWebView2CapturePreviewImageFormat.Png, stream);
                        stream.Position = 0;
                        using (var document = Image.FromStream(stream))
                        using (var g = Graphics.FromImage(image)) g.DrawImage(document, web.Bounds);
                    }
                } else Canvas.Parent.DrawToBitmap(image, Canvas.Parent.Bounds);
                image.Save(file, ImageFormat.Png);
            }
        }
    }
}
