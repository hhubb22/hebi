using System;
using System.Drawing;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Security.Cryptography;
using System.Threading.Tasks;
using System.Windows.Forms;

static partial class Probe {
    static string Digest(string file) {
        using (var stream = File.OpenRead(file))
        using (var sha = SHA256.Create())
            return "sha256:" + BitConverter.ToString(sha.ComputeHash(stream)).Replace("-", "").ToLowerInvariant();
    }

    static async Task Click(Window w, Button button) {
        Require(button.Enabled && button.Visible, "disabled: " + button.Text);
        button.PerformClick();
        await w.Last;
    }

    static void Reject(ulong view, ulong frame, object request) {
        using (var result = Request(view, frame, request)) Require(result.Lease == 0, "unexpected delivery");
    }

    static void RejectTile(Buffer descriptor, int width, int height) {
        try { descriptor.Copy(descriptor.Owner, width, height); }
        catch (InvalidOperationException) { return; }
        throw new InvalidOperationException("malformed tile accepted");
    }

    static async Task Retire(Window w, Window survivor, object command, int y) {
        ulong view = w.Id, frame = w.Token;
        int width = w.Page.width, height = Math.Min(w.Page.rows, w.Page.height - y);
        Reject(survivor.Id, frame, command);
        Reject(view, frame, new { type = "confirm" });
        var held = Request(view, frame, command);
        using (held) {
            byte[] before = held.Copy(view, width, height);
            Require(!hebi_release(survivor.Id, held.Lease), "foreign lease");
            if (width > 0) {
                Require(before.Any(b => b < 128), "blank delayed tile");
                var bad = held;
                bad.Stride += 4;
                RejectTile(bad, width, height);
                bad = held;
                bad.Length = (UIntPtr)(before.Length - 1);
                RejectTile(bad, width, height);
                Console.WriteLine("rejected invalid stride and truncated tile");
            } else {
                // Retire a real WebView2 navigation before the presentation receipt.
                w.Next.PerformClick();
                Require(w.Token != frame && !w.Last.IsCompleted, "expected a pending chapter");
                Reject(view, frame, command);
            }
            var delayed = Task.Delay(25);
            w.Close();
            Require(await w.ClosedView.Task && !hebi_close(view), "duplicate close or live reservation");
            await delayed;
            if (width == 0) {
                try { await w.Last; } catch (OperationCanceledException) { }
                Require(w.Last.IsCanceled, "closed navigation was not canceled");
                Console.WriteLine("closed with next chapter pending, no presentation receipt");
            }
            Reject(view, frame, command);
            Reject(view, frame, new { type = "confirm" });
            Require(hebi_outstanding().ToUInt64() == 2 && before.SequenceEqual(held.Copy(view, width, height)), "late lease");
            Console.WriteLine("retired view={0} stale callbacks rejected, retained bytes={1}", view, before.Length);
        }
        Require(!hebi_release(view, held.Lease) && hebi_outstanding().ToUInt64() == 1, "double release");
    }

    static async Task<double> EpubMark(Window w) {
        Require(w.Index == 2 && w.Notes.count == 1 && w.Notes.marks.Length == 1, "EPUB progress and projection");
        string width = await w.Script(@"(() => {
            const range = [...CSS.highlights.get('hebi')][0];
            if (range.toString() !== 'third') return null;
            const rect = range.getBoundingClientRect();
            const hit = window.hebi.hit(rect.left + 1, rect.top + rect.height / 2);
            if (hit?.start?.occurrence !== 2 || hit.start.offset !== 22 || String(hit.start.node_path) !== '3,3,0') return null;
            return rect.width;
        })()");
        Require(width != "null", "EPUB caret after reflow");
        return Json.Deserialize<double>(width);
    }

    static async Task Epub(string dir, string original, string replacement) {
        string path = Path.Combine(dir, "book.epub");
        File.Copy(original, path);
        string store = Path.Combine(dir, "sidecars");
        var chapter = new { type = "resource", key = "chapter" };
        using (var a = new Window(false))
        using (var b = new Window(true)) {
            await a.Open(path, store);
            await b.Open(path, store);
            Require(a.Id != b.Id && a.Book.revision["Stable"] == Digest(original) && b.Book.revision["Stable"] == Digest(original), "EPUB revision");
            Require(b.Book.rtl && b.Next.Left < b.Previous.Left && b.Book.toc[2] == "Page 3" && !b.Previous.Enabled, "RTL controls");
            File.Copy(replacement, path, true);
            ulong first = b.Token;
            string[] names = { "first", "second", "third", "last" };
            for (int i = 0; i < names.Length; i++) {
                if (i > 0) await Click(b, b.Next);
                Require(b.Index == i && (await b.Script("document.querySelectorAll('p')[1].textContent")).Contains("appear " + names[i]), "wrong chapter");
            }
            Require(!b.Next.Enabled, "last page");
            b.Toc.SelectedIndex = 2;
            await b.Last;
            Reject(b.Id, first, chapter);
            Reject(b.Id, b.Token, new { type = "resource", key = "../package.opf" });
            string hit = await b.Script(@"(() => {
                const node = document.querySelectorAll('p')[1].firstChild;
                const range = document.createRange();
                range.setStart(node, 22); range.setEnd(node, 27);
                const s = getSelection(); s.removeAllRanges(); s.addRange(range);
                const p = window.hebi.read(s.getRangeAt(0));
                return p.start.resource === 'EPUB/content_003.xhtml' && s.toString() === 'third' && p;
            })()");
            Require(hit.StartsWith("{"), "TOC source selection");
            Console.WriteLine("EPUB DOM hit={0}", hit);
            await Click(b, b.Save);
            double before = await EpubMark(b);
            await b.Screenshot(Path.Combine(dir, "rtl-saved.png"));
            ulong old = b.Token;
            await Click(b, b.More);
            double after = await EpubMark(b);
            Require(after > before && b.Notes.saved, "EPUB reflow");
            Console.WriteLine("RTL pages=1,2,3,4,toc:3 range width={0}->{1}", before, after);
            Reject(b.Id, old, new { type = "confirm" });
            await Click(a, a.Next);
            Require(!a.Notes.saved && a.Notes.marks.Length == 0 && a.Index == 1 && b.Index == 2, "older writer or cross-page mark");
            await a.Screenshot(Path.Combine(dir, "rtl-peer.png"));
            await b.Screenshot(Path.Combine(dir, "rtl-reflow.png"));
            await Retire(b, a, chapter, 0);
            using (var changed = new Window(true)) {
                await changed.Open(path, store);
                Require(!changed.Book.restored && changed.Notes.count == 0 && changed.Book.revision["Stable"] == Digest(replacement), "EPUB revision isolation");
                Require(changed.Served.Contains("text/css") && changed.Served.Contains("font/otf") &&
                    await changed.Script("[...document.fonts].some(f=>f.status==='loaded')") == "true", "stylesheet and font load");
                string key = changed.Page.assets.Keys.First();
                Reject(a.Id, a.Token, new { type = "resource", key });
                await Click(changed, changed.Next);
                Reject(changed.Id, changed.Token, new { type = "resource", key });
                Require((await a.Script("document.body.innerText")).Contains("appear second"), "surviving EPUB");
            }
            File.Copy(original, path, true);
            using (var reopened = new Window(true)) {
                await reopened.Open(path, store);
                Require(reopened.Book.restored && await EpubMark(reopened) == before, "EPUB recovery");
                await reopened.Screenshot(Path.Combine(dir, "rtl-reopen.png"));
            }
        }
        File.Delete(path);
        Require(hebi_outstanding().ToUInt64() == 0, "EPUB leak");
        Console.WriteLine("PASS RTL: independent pages, CFI reflow, writer fencing, revision isolation, recovered mark");
    }

    static Point Center(Frame frame, int index) {
        var q = frame.glyphs[index].quad;
        return new Point((int)((q[0][0] + q[2][0]) / 2), (int)((q[0][1] + q[2][1]) / 2));
    }

    static void CheckPdf(Window w, bool marked) {
        Frame f = w.Page;
        Require(f.page == 4 && f.header == 656 && f.startxref == 4248 && f.physicalXref == 4904, "offset xref");
        string text = string.Concat(f.glyphs.Select(g => g.letter));
        Require(text == "This is a PDF 2.0 document" && w.Hit(Point.Empty) == null, "PDF text or background");
        for (int i = 10; i < 17; i++) Require(w.Hit(Center(f, i)) == i, "PDF glyph hit");
        var image = (Bitmap)w.Canvas.Image;
        var center = Center(f, 10);
        int ink = 0;
        for (int y = center.Y-10; y < center.Y+10; y++)
            for (int x = center.X-10; x < center.X+10; x++)
                if (image.GetPixel(x,y).R < 128) ink++;
        Require(ink > 0, "no ink at the hit");
        if (marked) {
            var mark = Json.ConvertToType<Span>(w.Notes.marks.Single());
            Require(w.Notes.count == 1 && mark.start == 10 && mark.end == 17, "PDF projection");
        }
        Console.WriteLine("offset xref={0}+{1}={2} RGBA8 {3}x{4} stride={5} hit=[10,17) ink={6}",
            f.header, f.startxref, f.physicalXref, f.width, f.height, f.width*4, ink);
    }

    static async Task Pdf(string dir, string original, string replacement) {
        string path = Path.Combine(dir, "book.pdf");
        File.Copy(original, path);
        string store = Path.Combine(dir, "sidecars");
        using (var a = new Window(false))
        using (var b = new Window(true)) {
            await a.Open(path, store);
            await b.Open(path, store);
            Require(a.Book.revision["Stable"] == Digest(original) && b.Book.revision["Stable"] == Digest(original), "PDF revision");
            Require(!b.Next.Enabled && !b.Previous.Enabled, "single page boundary");
            File.Copy(replacement, path, true);
            CheckPdf(b, false);
            b.Canvas.Press(Center(b.Page, 10));
            b.Canvas.Release(Center(b.Page, 16));
            Require(b.Selection != null && b.Selection.start == 10 && b.Selection.end == 17, "PDF pointer selection");
            await Click(b, b.Save);
            CheckPdf(b, true);
            await b.Screenshot(Path.Combine(dir, "offset-saved.png"));
            ulong old = b.Token;
            // The stale coordinates would hit both endpoints on the new frame.
            var center = Center(b.Page, 10);
            var shifted = new Point(center.X * 5 / 4, center.Y * 5 / 4);
            b.Canvas.Press(shifted);
            await Click(b, b.More);
            b.Canvas.Release(Center(b.Page, 16));
            Require(b.Hit(shifted) == 10 && b.Selection == null, "cross-frame pointer selection");
            Console.WriteLine("PDF mouse events: selected [10,17), discarded release after zoom");
            CheckPdf(b, true);
            Require(b.Page.width > a.Page.width, "zoom");
            await Click(b, b.Rotate);
            CheckPdf(b, true);
            Require(b.Page.width < b.Page.height && a.Page.width > a.Page.height, "independent rotation");
            Reject(b.Id, old, new { type = "hit", point = new[] { 1, 1 } });
            Reject(b.Id, b.Token, new { type = "tile", y = 1 });
            await b.Screenshot(Path.Combine(dir, "offset-rotated.png"));
            int y = Center(a.Page, 10).Y / a.Page.rows * a.Page.rows;
            await Retire(a, b, new { type = "tile", y }, y);
            using (var changed = new Window(false)) {
                await changed.Open(path, store);
                Require(!changed.Book.restored && changed.Notes.count == 0 && changed.Book.revision["Stable"] == Digest(replacement), "PDF revision isolation");
                int first = changed.Page.page;
                await Click(changed, changed.Next);
                Require(changed.Page.page != first && !changed.Next.Enabled, "PDF next");
                changed.Toc.SelectedIndex = 0;
                await changed.Last;
                Require(changed.Page.page == first, "PDF page list");
                await Click(b, b.Rotate);
                CheckPdf(b, true);
            }
            File.Copy(original, path, true);
            using (var reopened = new Window(false)) {
                await reopened.Open(path, store);
                Require(reopened.Book.restored, "PDF progress");
                CheckPdf(reopened, true);
                await reopened.Screenshot(Path.Combine(dir, "offset-reopen.png"));
            }
        }
        File.Delete(path);
        Require(hebi_outstanding().ToUInt64() == 0, "PDF leak");
        Console.WriteLine("PASS PDF: offset, zoom, rotation, hit, revision isolation, two-page turn, recovered mark");
    }

    // The original EPUB fixtures have no bitmap. Add a captured page only to
    // a separate resource control, never to the books under test.
    static async Task ImageControl(string dir, string original) {
        string path = Path.Combine(dir, "image-control.epub");
        File.Copy(original, path);
        using (var zip = ZipFile.Open(path, ZipArchiveMode.Update)) {
            zip.CreateEntryFromFile(Path.Combine(dir, "offset-saved.png"), "EPUB/page.png");
            foreach (string name in new[] { "EPUB/package.opf", "EPUB/page_001.xhtml" }) {
                var entry = zip.GetEntry(name);
                string text;
                using (var reader = new StreamReader(entry.Open())) text = reader.ReadToEnd();
                entry.Delete();
                using (var writer = new StreamWriter(zip.CreateEntry(name).Open()))
                    writer.Write(text.Replace("</manifest>", "<item id='capture' href='page.png' media-type='image/png'/></manifest>")
                        .Replace("</body>", "<img src='page.png'/><script>window.untrusted=true</script></body>"));
            }
        }
        using (var w = new Window(false)) {
            await w.Open(path, Path.Combine(dir, "sidecars"));
            string loaded = await w.Script("!window.untrusted && document.images[0].complete && document.images[0].naturalWidth > 0");
            Require(loaded == "true" && w.Served.Contains("image/png"), "decoded image and script isolation");
            Console.WriteLine("PASS resource control: " + string.Join(", ", w.Served));
        }
        File.Delete(path);
    }

    static async Task LinkNavigationControl(string dir, string original) {
        string sample = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head>" +
            "<link rel=\"stylesheet\" href=\"hebi-resource:1-0\"/></head><body>" +
            "<img src=\"hebi-resource:1-1\"/><a data-hebi-link=\"0\" href=\"#hebi-link-0\">Go</a></body></html>";
        string mapped = Utf8.GetString(Window.MapUrls(Utf8.GetBytes(sample), "application/xhtml+xml"));
        Require(mapped.Contains("href=\"./hebi-resource:1-0\"") &&
            mapped.Contains("src=\"./hebi-resource:1-1\"") &&
            mapped.Contains("href=\"#hebi-link-0\"") &&
            !mapped.Contains("href=\"./#hebi-link-0\""), "MapUrls must preserve #hebi-link-<idx>");

        string path = Path.Combine(dir, "link-control.epub");
        File.Copy(original, path);
        using (var zip = ZipFile.Open(path, ZipArchiveMode.Update)) {
            var entry = zip.GetEntry("EPUB/content_001.xhtml");
            string text;
            using (var reader = new StreamReader(entry.Open())) text = reader.ReadToEnd();
            entry.Delete();
            using (var writer = new StreamWriter(zip.CreateEntry("EPUB/content_001.xhtml").Open()))
                writer.Write(text.Replace("</body>", "<p><a href=\"content_002.xhtml\">Jump</a></p></body>"));
        }
        using (var w = new Window(false)) {
            await w.Open(path, Path.Combine(dir, "sidecars"));
            Require(!w.Web.CoreWebView2.Settings.IsScriptEnabled, "IsScriptEnabled must stay false");
            Require(w.Index == 0 && w.Page.chapter.links != null && w.Page.chapter.links.Length == 1 &&
                w.Page.chapter.links[0].index == 1, "resolved link metadata");
            string href = await w.Script("document.querySelector('a[data-hebi-link=\"0\"]')?.getAttribute('href')");
            Require(href == "\"#hebi-link-0\"", "inert fragment href");
            Task previous = w.Last;
            await w.Script("document.querySelector('a[data-hebi-link=\"0\"]').click()");
            for (int i = 0; i < 100 && (w.Last == previous || w.Index != 1); i++) await Task.Delay(25);
            if (w.Last != previous) await w.Last;
            Require(w.Index == 1 && !w.Web.CoreWebView2.Settings.IsScriptEnabled, "NavigationStarting link navigation");
            Console.WriteLine("PASS link control: MapUrls preserved fragment href and navigated to chapter 1");
        }
        File.Delete(path);
    }

    static async Task Check(string epub, string pdf) {
        string dir = Directory.CreateDirectory(Path.Combine(Base, "check-" + Guid.NewGuid().ToString("N"))).FullName;
        string store = Directory.CreateDirectory(Path.Combine(dir, "sidecars")).FullName;
        Console.WriteLine("evidence=" + dir);
        string rtl = Path.Combine(epub, "pkg-spine-progression_rtl.epub");
        string fixedBook = Path.Combine(epub, "lay-fxl-page-spread-right.epub");
        string offset = Path.Combine(pdf, "PDF 2.0 with offset start.pdf");
        string twoPages = Path.Combine(pdf, "PDF 2.0 with page level output intent.pdf");
        string[] inputs = { rtl, fixedBook, offset, twoPages };
        var hashes = inputs.Select(Digest).ToArray();
        var bytes = Utf8.GetBytes(Json.Serialize(new { type = "open", path = rtl, store }));
        Require(hebi_call(1, 0, 0, bytes, (UIntPtr)bytes.Length).Lease == 0 &&
            hebi_call(Version, 0, 0, bytes, (UIntPtr)(bytes.Length - 1)).Lease == 0, "ABI version or truncated request");
        await Epub(dir, rtl, fixedBook);
        await Pdf(dir, offset, twoPages);
        await ImageControl(dir, fixedBook);
        await LinkNavigationControl(dir, rtl);
        Require(inputs.Select(Digest).SequenceEqual(hashes), "input changed");
    }

    static async Task Read(string path) {
        string store = Directory.CreateDirectory(Path.Combine(Base, "sidecars")).FullName;
        using (var a = new Window(false))
        using (var b = new Window(true)) {
            await a.Open(path, store);
            await b.Open(path, store);
            Require(await a.ClosedView.Task && await b.ClosedView.Task, "reader teardown");
        }
    }

    [STAThread] static int Main(string[] args) {
        Application.EnableVisualStyles();
        int code = 1;
        using (var loop = new Form { ShowInTaskbar = false, Opacity = 0 }) {
            loop.Shown += async (s,e) => {
                try {
                    if (args.Length == 1) await Read(args[0]);
                    else {
                        var test = args[0] == "--matrix" ? Matrix(args[1], args[2]) : Check(args[0], args[1]);
                        if (await Task.WhenAny(test, Task.Delay(args[0] == "--matrix" ? 480000 : 90000)) != test) throw new TimeoutException();
                        await test;
                    }
                    Require(hebi_outstanding().ToUInt64() == 0, "leaked views or buffers");
                    Console.WriteLine("PASS: two windows, zero live handles and buffers");
                    code = 0;
                } catch (Exception error) { Console.Error.WriteLine(error); }
                finally { loop.Close(); }
            };
            Application.Run(loop);
        }
        return code;
    }
}
