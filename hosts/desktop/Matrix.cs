using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using Record = System.Collections.Generic.Dictionary<string, object>;

static partial class Probe {
    sealed class Sample {
        public string @case { get; set; }
        public string path { get; set; }
        public string sha256 { get; set; }
        public string[] phases { get; set; }
        public string[] actions { get; set; }
        public Record[] targets { get; set; }
    }

    static async Task Matrix(string folder, string output) {
        var requests = Json.Deserialize<Sample[]>(File.ReadAllText(Path.Combine(folder, "requests.json")));
        var build = string.Join("/", new[] { Dll, "Probe.exe", "cfi-map.js", "matrix.js" }
            .Select(name => Digest(Path.Combine(Base, name)).Substring(7)));
        string store = Directory.CreateDirectory(Path.Combine(output, "sidecars")).FullName;
        var script = File.ReadAllText(Path.Combine(Base, "matrix.js"));
        var font = Convert.ToBase64String(File.ReadAllBytes(Path.Combine(folder, "late.ttf")));
        var failures = new List<string>();
        foreach (var r in requests) {
            Console.WriteLine("M1 " + r.@case);
            try {
                Require(r.path == Path.GetFileName(r.path) && r.@case.All(char.IsLetterOrDigit), "fixture name");
                string file = Path.Combine(folder, r.path), prefix = Path.Combine(output, r.@case);
                string digest = Digest(file);
                Require(digest == "sha256:" + r.sha256, "input digest");
                var w = new Window(false);
                try {
                    var timer = Stopwatch.StartNew();
                    await w.Open(file, store);
                    timer.Stop();
                    Require(w.Book.revision["Stable"] == digest, "pinned revision");
                    await w.Screenshot(prefix + ".png");
                    var row = new Record {
                        {"host", "desktop"}, {"case", r.@case}, {"kind", "reading"}, {"status", "pass"},
                        {"build", build}, {"sha256", digest.Substring(7)}, {"readBytes", new FileInfo(file).Length},
                        {"firstPaintMs", timer.Elapsed.TotalMilliseconds}, {"frameSha256", Digest(prefix + ".png").Substring(7)},
                        {"config", new {
                            platform = Environment.OSVersion.ToString(),
                            backend = w.Book.epub ? "WebView2 " + w.Web.CoreWebView2.Environment.BrowserVersionString :
                                "WinForms " + Environment.Version + " / CPU RGBA8",
                            input = "local snapshot", permissions = "public", color = "sRGB",
                            font = w.Book.epub ? "Georgia / embedded / Liberation Sans" : "Helvetica substitute",
                            viewport = new[] { w.ClientSize.Width, w.ClientSize.Height },
                            dpr = w.Book.epub ? Json.Deserialize<double>(await w.Script("devicePixelRatio")) : 1
                        }}
                    };
                    var hits = new Record();
                    if (w.Book.epub) await EpubActions(w, r, script, row);
                    else await PdfActions(w, r, prefix, row);
                    foreach (string phase in r.phases) {
                        Console.WriteLine("{0} {1}", r.@case, phase);
                        if (phase == "reopen") {
                            int index = w.Index;
                            w.Dispose();
                            w = new Window(false);
                            await w.Open(file, store);
                            Require(w.Book.restored && w.Index == index, "wrong restored position");
                        }
                        if (w.Book.epub) hits[phase] = await EpubHits(w, r, script, font, phase, row);
                        else {
                            if (phase == "zoom") await Click(w, w.More);
                            if (phase == "rotate") await Click(w, w.Rotate);
                            hits[phase] = PdfHits(w, r);
                        }
                        await w.Screenshot(prefix + "-" + phase + ".png");
                    }
                    row["hits"] = hits;
                    Require(Digest(file) == digest, "input changed");
                    File.WriteAllText(prefix + ".json", Json.Serialize(row), Utf8);
                } finally { w.Dispose(); }
            } catch (Exception error) {
                failures.Add(r.@case);
                Console.Error.WriteLine("{0}: {1}", r.@case, error);
            }
            Require(hebi_outstanding().ToUInt64() == 0, "matrix leaked view or buffer");
        }
        await Race(folder, output);
        Require(failures.Count == 0, "failed: " + string.Join(", ", failures));
    }

    // A second STA owns its own real window, executor and FileStore handle.
    static Task<Marks> Writer(string path, string store, Task start, TaskCompletionSource<bool> ready,
                              TaskCompletionSource<bool> writing) {
        var result = new TaskCompletionSource<Marks>(TaskCreationOptions.RunContinuationsAsynchronously);
        var thread = new Thread(() => {
            using (var loop = new Form { ShowInTaskbar = false, Opacity = 0 }) {
                loop.Shown += async (s,e) => {
                    try {
                        Marks reply;
                        using (var peer = new Window(true)) {
                            await peer.Open(path, store);
                            peer.Canvas.Press(Center(peer.Page, 0));
                            peer.Canvas.Release(Center(peer.Page, 4));
                            Require(peer.Selection.start == 0 && peer.Selection.end == 5, "peer selection");
                            ready.SetResult(true);
                            await start;
                            writing.SetResult(true);
                            await Click(peer, peer.Save);
                            reply = peer.Notes;
                        }
                        Require(hebi_outstanding().ToUInt64() == 0, "peer leak");
                        result.SetResult(reply);
                    } catch (Exception error) {
                        ready.TrySetException(error);
                        writing.TrySetException(error);
                        result.TrySetException(error);
                    } finally { loop.Close(); }
                };
                Application.Run(loop);
            }
        });
        thread.IsBackground = true;
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        return result.Task;
    }

    static async Task Race(string folder, string output) {
        string store = Directory.CreateDirectory(Path.Combine(output, "race-store")).FullName;
        string path = Path.Combine(output, "race.pdf");
        File.Copy(Path.Combine(folder, "race.pdf"), path);
        var start = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var ready = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var writing = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var save = Writer(path, store, start.Task, ready, writing);
        await ready.Task;
        using (var w = new Window(false)) {
            await w.Open(path, store);
            ulong first = w.Token, pending;
            using (var gate = new FileStream(Directory.GetFiles(store, "*.lock").Single(), FileMode.Open,
                    FileAccess.ReadWrite, FileShare.ReadWrite | FileShare.Delete)) {
                gate.Lock(0, 1);
                start.SetResult(true);
                await writing.Task;
                w.Page = Call<Frame>(w.Id, first, new { type = "render", index = 1, scale = 1, rotation = 0 });
                pending = w.Token = w.Page.frame;
                Require(!save.IsCompleted, "file transaction did not queue");
                Reject(w.Id, pending, new { type = "hit", point = new[] { 32, 80 } });
                w.Page = Call<Frame>(w.Id, pending, new { type = "render", index = 1, scale = 1.25, rotation = 90 });
                w.Token = w.Page.frame;
                gate.Unlock(0, 1);
            }
            ulong rotated = w.Token;
            w.Toc.SelectedIndex = 2;
            await w.Last;
            var notes = await save;
            Require(notes.count == 1 && w.Index == 2 && w.Notes.marks.Length == 0, "late save changed C");
            foreach (var frame in new[] { first, pending, rotated, w.Token, w.Token })
                Reject(w.Id, frame, new { type = "confirm" });
            Reject(w.Id, rotated, new { type = "tile", y = 0 });
            Require(w.Hit(Center(w.Page, 0)) == 0, "C is not interactive");
            await w.Screenshot(Path.Combine(output, "race-C.png"));
            w.Hide();
            var revoked = Call<Record>(w.Id, w.Token, new { type = "revoke" });
            Require((bool)revoked["revoked"], "revocation");
            Reject(w.Id, w.Token, new { type = "tile", y = 0 });
            Reject(w.Id, w.Token, new { type = "hit", point = new[] { 32, 80 } });
        }
        File.Copy(Path.Combine(folder, "Simple PDF 2.0 file.pdf"), path, true);
        using (var changed = new Window(false)) {
            await changed.Open(path, store);
            Require(!changed.Book.restored && changed.Notes.count == 0, "revision isolation");
        }
        File.Copy(Path.Combine(folder, "race.pdf"), path, true);
        using (var again = new Window(false)) {
            await again.Open(path, store);
            Require(again.Index == 2 && again.Book.restored, "reopen at C");
            again.Toc.SelectedIndex = 0;
            await again.Last;
            await Click(again, again.More);
            await Click(again, again.Rotate);
            var mark = Json.ConvertToType<Span>(again.Notes.marks.Single());
            Require(again.Notes.count == 1 && mark.start == 0 && mark.end == 5, "one A highlight");
            await again.Screenshot(Path.Combine(output, "race-A.png"));
        }
        Console.WriteLine("PASS race: queued FileStore save, stale frames, duplicate confirms, revoke, revision, C and A");
    }

    static async Task<T> Evaluate<T>(Window w, string script, string action, object arg) {
        string expression = "(() => {try {\n" + script + "\nreturn probe(" + Json.Serialize(action) + "," +
            Json.Serialize(arg) + "); } catch(e) {return {failure:String(e)}}})()";
        string value = await w.Script(expression);
        Require(!value.StartsWith("{\"failure\":") && (value != "null" || action == "ready"), action + ": " + value);
        return Json.Deserialize<T>(value);
    }

    static async Task EpubActions(Window w, Sample r, string js, Record row) {
        if (r.@case == "font") {
            var font = await Evaluate<Record>(w, js, "font", null);
            Require(w.Served.Any(m => m.StartsWith("font/")), "no served font");
            row["family"] = font["family"];
            row["screen"] = new Record();
            row["operation"] = new { selected = font["selected"] };
            return;
        }
        var pages = new List<int> { w.Index + 1 };
        var flows = new List<string>();
        using (var strip = new FlowLayoutPanel { Dock = DockStyle.Bottom, Height = 32, WrapContents = false,
                FlowDirection = w.Book.rtl ? FlowDirection.RightToLeft : FlowDirection.LeftToRight }) {
            if (r.@case == "rtl") {
                Require(w.Next.Left < w.Previous.Left, "RTL buttons");
                foreach (var title in w.Book.toc) {
                    int i = strip.Controls.Count;
                    var b = new Button { Text = title, Tag = i + 1, Width = 90 };
                    b.Click += (s,e) => w.Toc.SelectedIndex = i;
                    strip.Controls.Add(b);
                }
                w.Controls.Add(strip);
                strip.BringToFront();
                strip.PerformLayout();
                var slots = strip.Controls.Cast<Button>().OrderBy(b => b.Left).ToArray();
                Require(slots.All(b => b.Visible) && slots.Select(b => b.Left).Distinct().Count() == slots.Length, "slots");
                var flow = await Evaluate<string>(w, js, "flow", "p");
                row["screen"] = new { slotsLeftToRight = slots.Select(b => b.Tag).ToArray(), textAxis = flow.Split('-')[0] };
            } else if (r.@case == "writing") flows.Add(await Evaluate<string>(w, js, "flow", "p:last-of-type"));
            foreach (var command in r.actions) {
                if (command.StartsWith("toc:")) await Click(w, (Button)strip.Controls[int.Parse(command.Substring(4)) - 1]);
                else if (command == "next" || command == "previous") await Click(w, command == "next" ? w.Next : w.Previous);
                else continue;
                pages.Add(w.Index + 1);
                if (r.@case == "writing" && flows.Count <= w.Index)
                    flows.Add(await Evaluate<string>(w, js, "flow", "p:last-of-type"));
            }
            if (r.@case == "rtl") {
                var item = r.targets.First(t => (int)t["occurrence"] == w.Index);
                var range = await Evaluate<Record>(w, js, "select", item);
                row["operation"] = new { pages, tocTarget = range["resource"] };
            } else if (r.@case == "writing") {
                row["operation"] = new { pages };
                row["screen"] = new { lineDirections = flows };
            } else row["screen"] = new { columns = await Evaluate<string>(w, js, "flow", "p:nth-of-type(2)") };
        }
    }

    static async Task<int[][]> Ink(Window w, Record selection) {
        var rect = Json.ConvertToType<double[]>(selection["rect"]);
        var viewport = Json.ConvertToType<double[]>(selection["viewport"]);
        using (var stream = new MemoryStream()) {
            await w.Web.CoreWebView2.CapturePreviewAsync(Microsoft.Web.WebView2.Core.CoreWebView2CapturePreviewImageFormat.Png, stream);
            stream.Position = 0;
            using (var bitmap = new Bitmap(stream)) {
                var scale = bitmap.Width / viewport[0];
                int x = (int)(rect[0]*scale), y = (int)(rect[1]*scale);
                var rows = new int[(int)Math.Ceiling(rect[3]*scale)];
                var cols = new int[(int)Math.Ceiling(rect[2]*scale)];
                for (int i = 0; i < rows.Length; i++)
                    for (int j = 0; j < cols.Length; j++)
                        if (bitmap.GetPixel(x+j, y+i).GetBrightness() < .55) { rows[i]++; cols[j]++; }
                return new[] { rows, cols };
            }
        }
    }

    static async Task<List<Record>> EpubHits(Window w, Sample r, string js, string font, string phase, Record row) {
        var hits = new List<Record>();
        var pairs = new List<string>();
        var ink = new List<int[][]>();
        if (phase == "fontSize") await Click(w, w.More);
        if (phase == "viewport") {
            int width = w.Web.Width;
            w.ClientSize = new Size(470, 710);
            Require(w.Web.Width < width, "unchanged viewport");
        }
        int mounted = -1;
        foreach (Record target in r.targets) {
            int i = (int)target["occurrence"];
            if (w.Index != i) { w.Toc.SelectedIndex = i; await w.Last; }
            if (mounted != i && phase == "fontLoad") {
                await Evaluate<bool>(w, js, "load", font);
                bool? ready = null;
                for (int j = 0; j < 100 && ready == null; j++) {
                    await Task.Delay(20);
                    ready = await Evaluate<bool?>(w, js, "ready", null);
                }
                Require(ready == true, "late font did not reflow");
            }
            mounted = i;
            var found = await Evaluate<Record>(w, js, "select", target);
            var hit = Json.ConvertToType<Record>(found["hit"]);
            if (phase == "initial" && r.@case == "orientation") {
                ink.Add(await Ink(w, found));
                if (hits.Count % 2 == 0) pairs.Add("");
                pairs[pairs.Count-1] += (string)hit["text"];
            }
            if (phase == "initial") await Click(w, w.Save);
            else {
                var ok = await w.Script(@"[...CSS.highlights.get('hebi')].some(r => {
                    const s = getSelection().getRangeAt(0);
                    return !r.compareBoundaryPoints(Range.START_TO_START,s) && !r.compareBoundaryPoints(Range.END_TO_END,s);
                })");
                Require(ok == "true", "missing restored range");
            }
            hits.Add(hit);
        }
        if (ink.Count > 0) { row["ink"] = ink; row["operation"] = new { selectedPairs = pairs }; }
        Require(w.Notes.count == r.targets.Length, "saved range count");
        return hits;
    }
}
