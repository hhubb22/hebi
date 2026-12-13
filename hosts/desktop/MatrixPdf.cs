using System;
using System.Collections.Generic;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows.Forms;
using Record = System.Collections.Generic.Dictionary<string, object>;

static partial class Probe {
    sealed class Details {
        public string title { get; set; }
        public string version { get; set; }
        public Record[] figures { get; set; }
        public Record[] notes { get; set; }
        public Record[] outline { get; set; }
        public Record[] streams { get; set; }
    }

    static Point Project(Frame f, double x, double y) {
        var m = f.matrix;
        return new Point((int)Math.Round(m[0]*x + m[2]*y + m[4]), (int)Math.Round(m[1]*x + m[3]*y + m[5]));
    }

    // Paint the inspector at the actual destination, in bitmap coordinates.
    static string Inspect(Window w, Point p, string label) {
        var old = w.Canvas.Controls["detail"];
        if (old != null) old.Dispose();
        if (label == null) return null;
        var popup = new Label { AutoSize = true, Name = "detail", Location = p, Text = label,
            UseMnemonic = false, BackColor = Color.Khaki };
        w.Canvas.Controls.Add(popup);
        ((Panel)w.Canvas.Parent).ScrollControlIntoView(popup);
        popup.Refresh();
        Require(popup.Visible && popup.Location == p && w.Canvas.ClientRectangle.Contains(p), "detail placement");
        return popup.Text;
    }

    static Record Tap(Window w, Point point) {
        var f = w.Page;
        w.Canvas.Press(point);
        w.Canvas.Release(point);
        foreach (var note in f.details.notes) {
            var rect = Json.ConvertToType<double[]>(note["rect"]);
            var a = Project(f, rect[0], rect[1]);
            var b = Project(f, rect[2], rect[3]);
            if (point.X < Math.Min(a.X,b.X) || point.X > Math.Max(a.X,b.X) ||
                point.Y < Math.Min(a.Y,b.Y) || point.Y > Math.Max(a.Y,b.Y)) continue;
            var quad = Json.ConvertToType<double[][][]>(note["quads"]).Single();
            return new Record { {"page", f.page}, {"annotation", note["annotation"]},
                {"quad", quad.SelectMany(pair => pair).ToArray()}, {"text", Inspect(w, point, (string)note["text"])} };
        }
        Inspect(w, point, null);
        return null;
    }

    static Record Destination(Window w, Record item) {
        var xyz = Json.ConvertToType<double[]>(item["xyz"]);
        var p = Project(w.Page, xyz[0], xyz[1]);
        return new Record { {"page", w.Page.page}, {"outline", item["outline"]}, {"xyz", xyz},
            {"text", Inspect(w, p, (string)item["text"])} };
    }

    static Record Figure(Window w) {
        var item = w.Page.details.figures.Single();
        var q = Json.ConvertToType<double[][]>(item["quad"]);
        var a = q[0];
        var b = q[2];
        var colors = new HashSet<int>();
        for (int i = 1; i < 30; i++) for (int j = 1; j < 20; j++) {
            var p = Project(w.Page, a[0]+(b[0]-a[0])*i/30, a[1]+(b[1]-a[1])*j/20);
            colors.Add(((Bitmap)w.Canvas.Image).GetPixel(p.X,p.Y).ToArgb());
        }
        Require(colors.Count > 2, "missing image");
        var middle = Project(w.Page, (a[0]+b[0])/2, (a[1]+b[1])/2);
        return new Record { {"page", w.Page.page}, {"structure", item["structure"]}, {"mcid", item["mcid"]},
            {"bbox", a.Concat(b).Select(n => Math.Round(n, 3)).ToArray()},
            {"text", Inspect(w, middle, (string)item["text"])}, {"alt", item["alt"]} };
    }

    static string Letters(IEnumerable<Glyph> glyphs) {
        return string.Concat(glyphs.Select(g => g.letter));
    }

    static async Task PdfActions(Window w, Sample r, string prefix, Record row) {
        Frame f = w.Page;
        Details d = f.details;
        var bitmap = (Bitmap)w.Canvas.Image;
        if (r.@case == "annotation") {
            var note = d.notes.Single();
            var popups = new List<string>();
            foreach (string action in r.actions) {
                int[] xy = action.Substring(4).Split(',').Select(int.Parse).ToArray();
                Point point = Project(f, xy[0], xy[1]);
                var hit = Tap(w, point);
                popups.Add(hit == null ? null : (string)hit["text"]);
                if (hit != null) {
                    var c = bitmap.GetPixel(point.X, point.Y);
                    row["screen"] = new { appearance = note["appearance"], rgb = new int[] { c.R,c.G,c.B }, rect = note["rect"] };
                }
            }
            row["operation"] = new { popups };
        } else if (r.@case == "utf8") {
            w.Text = d.title;
            var tops = new List<double>();
            foreach (string action in r.actions.Where(s => s.StartsWith("toc:"))) {
                var dest = Destination(w, d.outline[int.Parse(action.Substring(4))-1]);
                tops.Add(((double[])dest["xyz"])[1]);
            }
            var figure = Figure(w);
            row["screen"] = new { title = w.Text, image = d.figures.Single()["image"],
                heading = Letters(f.glyphs.Where(g => g.mcid == 0)) };
            row["operation"] = new { outlineTop = tops, figureStructure = figure["structure"] };
        } else {
            string text = Letters(f.glyphs);
            string query = r.actions[0].Substring(7);
            int start = text.IndexOf(query, StringComparison.Ordinal);
            Require(start >= 0, "not found: " + query);
            w.Canvas.Press(Center(f, start));
            w.Canvas.Release(Center(f, start + query.Length - 1));
            var range = w.Selection;
            Require(range != null, "missing PDF selection");
            string selection = Letters(f.glyphs.Skip(range.start).Take(range.end - range.start));
            await Click(w, w.Save);
            row["screen"] = new { text };
            if (r.@case == "simple") {
                // Preserve the actual displayed pixels independently of the mark overlay.
                var pixels = new byte[f.width * f.height * 4];
                int pos = 0;
                for (int y = 0; y < f.height; y++) for (int x = 0; x < f.width; x++) {
                    var c = bitmap.GetPixel(x,y);
                    pixels[pos++] = c.R; pixels[pos++] = c.G; pixels[pos++] = c.B; pixels[pos++] = c.A;
                }
                File.WriteAllBytes(prefix + ".rgba", pixels);
                row["raster"] = new object[] { f.width, f.height, f.matrix };
                row["operation"] = new { selection, streams = d.streams.Select(s => s["id"]).ToArray() };
            } else if (r.@case == "incremental") {
                var counts = r.actions.Select(s => text.Split(new[] { s.Substring(7) }, StringSplitOptions.None).Length-1).ToArray();
                row["operation"] = new { d.version, streamOffset = d.streams.First()["offset"], searchCounts = counts };
            } else row["operation"] = new { f.physicalXref, selection };
        }
    }

    static List<Record> PdfHits(Window w, Sample r) {
        Frame f = w.Page;
        var output = new List<Record>();
        if (r.actions[0].StartsWith("search:")) {
            var note = Json.ConvertToType<Span>(w.Notes.marks.Single());
            Require(Letters(f.glyphs.Skip(note.start).Take(note.end-note.start)) == r.actions[0].Substring(7), "wrong PDF mark");
        }
        foreach (var t in r.targets) {
            if (t.ContainsKey("glyphs")) {
                var interval = Json.ConvertToType<int[]>(t["glyphs"]);
                int? mcid = t.ContainsKey("mcid") ? (int?)t["mcid"] : null;
                Func<int,int> index = n => Array.FindIndex(f.glyphs, g =>
                    g.index == n && g.stream == (int)t["stream"] && g.mcid == mcid);
                w.Canvas.Press(Center(f, index(interval[0])));
                w.Canvas.Release(Center(f, index(interval[1]-1)));
                var span = w.Selection;
                Require(span != null, "glyph hit");
                var first = f.glyphs[span.start];
                var last = f.glyphs[span.end-1];
                var entry = new Record { {"page", f.page}, {"stream", first.stream},
                    {"glyphs", new[] {first.index,last.index+1}}, {"origin", first.origin.Select(n => Math.Round(n,3)).ToArray()},
                    {"text", Letters(f.glyphs.Skip(span.start).Take(span.end-span.start))} };
                if (first.mcid.HasValue) entry["mcid"] = first.mcid;
                output.Add(entry);
            } else if (t.ContainsKey("outline"))
                output.Add(Destination(w, f.details.outline.Single(o => Equals(o["outline"], t["outline"]))));
            else if (t.ContainsKey("annotation")) {
                var rect = Json.ConvertToType<double[]>(f.details.notes.Single()["rect"]);
                output.Add(Tap(w, Project(f, (rect[0]+rect[2])/2, (rect[1]+rect[3])/2)));
            } else output.Add(Figure(w));
        }
        return output;
    }
}
