using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;

static class Probe {
    [StructLayout(LayoutKind.Sequential)]
    struct Buffer {
        public ulong Lease;
        public IntPtr Data;
        public UIntPtr Length;
        public uint Width, Height, Stride;
        public byte[] Copy() {
            Require(Lease != 0 && Data != IntPtr.Zero && Length.ToUInt64() <= 4096, "bad buffer");
            var bytes = new byte[(int)Length.ToUInt64()];
            Marshal.Copy(Data, bytes, 0, bytes.Length);
            return bytes;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    struct Anchor { public uint Start, End; }

    [DllImport(Dll)] static extern Anchor hebi_anchor(ulong view);
    const string Dll = "desktop_probe.dll";
    [DllImport(Dll)] static extern ulong hebi_open(uint version);
    [DllImport(Dll)] static extern Buffer hebi_read(ulong view, uint resource);
    [DllImport(Dll)] [return: MarshalAs(UnmanagedType.I1)] static extern bool hebi_close(ulong view);
    [DllImport(Dll)] [return: MarshalAs(UnmanagedType.I1)] static extern bool hebi_release(ulong lease);
    [DllImport(Dll)] static extern UIntPtr hebi_outstanding();

    static void Require(bool condition, string reason) {
        if (!condition) throw new InvalidOperationException(reason);
    }

    static async Task Load(WebView2 view, ulong id) {
        await view.EnsureCoreWebView2Async(null);
        var core = view.CoreWebView2;
        var url = "https://book-" + id + ".invalid/chapter";
        var ready = new TaskCompletionSource<bool>();
        int served = 0;
        core.Settings.IsScriptEnabled = false;
        core.Settings.AreHostObjectsAllowed = false;
        core.Settings.IsWebMessageEnabled = false;
        core.NavigationStarting += (s, e) => { e.Cancel = e.Uri != url; };
        core.NewWindowRequested += (s, e) => { e.Handled = true; };
        core.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All);
        core.WebResourceRequested += (s, e) => {
            if (e.Request.Uri != url || e.Request.Method != "GET" ||
                e.ResourceContext != CoreWebView2WebResourceContext.Document) {
                e.Response = core.Environment.CreateWebResourceResponse(null, 403, "Denied", "");
                return;
            }
            var body = hebi_read(id, 1);
            try {
                var stream = new MemoryStream(body.Copy(), false);
                e.Response = core.Environment.CreateWebResourceResponse(stream, 200, "OK",
                    "Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'none'; base-uri 'none'; form-action 'none'");
                served++;
            } catch (Exception error) {
                e.Response = core.Environment.CreateWebResourceResponse(null, 410, "Gone", "");
                ready.TrySetException(error);
            } finally { if (body.Lease != 0) hebi_release(body.Lease); }
        };
        core.NavigationCompleted += (s, e) => {
            view.BeginInvoke(new Action(() => ready.TrySetResult(e.IsSuccess)));
        };
        core.Navigate(url);
        Require(await ready.Task && served == 1, "resource bridge");
        // The host script maps the source text node and UTF-16 offset, then
        // compares two layouts. Publication scripts are disabled.
        var anchor = hebi_anchor(id);
        Require(anchor.End > anchor.Start, "missing source anchor");
        string result = await core.ExecuteScriptAsync(@"((start, end) => {
            const p = document.getElementById('p'), t = p.firstChild;
            const r = document.createRange();
            r.setStart(t, start); r.setEnd(t, end);
            const measure = w => {
                p.style.width = w + 'px';
                const box = r.getBoundingClientRect();
                return [box.x,box.y,box.width,box.height];
            };
            const wide = measure(520), narrow = measure(105);
            return !window.untrusted && r.toString() === 'anchor' &&
                wide[2]>0 && narrow[3]>0 && narrow[1]>wide[1] && {wide,narrow};
        })(" + anchor.Start + "," + anchor.End + ")");
        Console.WriteLine("WebView2 {0} view={1} anchor={2}", core.Environment.BrowserVersionString, id, result);
        Require(result.StartsWith("{"), "DOM reflow or script isolation");
    }

    static WebView2 Create(Form window) {
        var view = new WebView2();
        view.CreationProperties = new CoreWebView2CreationProperties {
            UserDataFolder = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "profile"),
            IsInPrivateModeEnabled = true
        };
        view.Dock = DockStyle.Fill;
        window.Controls.Add(view);
        return view;
    }

    static async Task Run(Form window) {
        Require(hebi_open(2) == 0, "unsupported version");
        ulong first = hebi_open(1), second = hebi_open(1);
        Require(first != 0 && second != 0 && first != second, "view IDs");
        File.WriteAllText(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "chapter.html"), "replacement");
        using (var other = new Form { ShowInTaskbar = false, Opacity = 0, Width = 640, Height = 480 })
        using (var a = Create(window))
        using (var b = Create(other)) {
            other.Show();
            await Load(a, first);
            await Load(b, second);
            Require(hebi_read(first, 99).Lease == 0, "unknown resource");
            var tile = hebi_read(first, 2);
            try {
                Require(tile.Width == 2 && tile.Height == 2 && tile.Stride == 8 &&
                    tile.Length.ToUInt64() == 16, "RGBA8 descriptor");
                var delayed = Task.Delay(25);
                a.Dispose();
                Require(hebi_close(first) && !hebi_close(first), "duplicate close");
                await delayed;
                Require(hebi_read(first, 1).Lease == 0 && hebi_anchor(first).End == 0, "late resource callback");
                Require(await b.CoreWebView2.ExecuteScriptAsync("document.querySelector('#p') !== null") == "true", "other view");
                // Verify a delayed return without presenting a retired frame.
                Require(BitConverter.ToString(tile.Copy()) ==
                    "14-5A-A0-FF-00-00-00-00-14-5A-A0-FF-00-00-00-00", "pixel bytes");
            } finally {
                Require(hebi_release(tile.Lease) && !hebi_release(tile.Lease), "release");
            }
        }
        Require(hebi_close(second) && hebi_outstanding().ToUInt64() == 0, "leaked handles");
        Console.WriteLine("PASS: two windows, source replacement, script isolation, reflow, RGBA8, late callback, zero live handles");
    }

    [STAThread] static int Main() {
        int code = 1;
        using (var frame = new Form { ShowInTaskbar = false, Opacity = 0, Width = 640, Height = 480 }) {
            frame.Shown += async (s,e) => {
                try {
                    var test = Run(frame);
                    if (await Task.WhenAny(test, Task.Delay(30000)) != test) throw new TimeoutException();
                    await test;
                    code = 0;
                } catch (Exception error) { Console.Error.WriteLine(error); }
                finally { frame.Close(); }
            };
            Application.Run(frame);
        }
        return code;
    }
}
