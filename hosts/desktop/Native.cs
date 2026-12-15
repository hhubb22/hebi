using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using System.Web.Script.Serialization;

static partial class Probe {
    const string Dll = "desktop_probe.dll";
    const uint Version = 2;
    static readonly JavaScriptSerializer Json = new JavaScriptSerializer { MaxJsonLength = 32 << 20 };
    static readonly UTF8Encoding Utf8 = new UTF8Encoding(false, true);

    [DllImport(Dll)] static extern Buffer hebi_call(uint version, ulong view, ulong frame, [In] byte[] data, UIntPtr length);
    [DllImport(Dll)] [return: MarshalAs(UnmanagedType.I1)] static extern bool hebi_close(ulong view);
    [DllImport(Dll)] [return: MarshalAs(UnmanagedType.I1)] static extern bool hebi_release(ulong view, ulong lease);
    [DllImport(Dll)] static extern UIntPtr hebi_outstanding();

    static void Require(bool condition, string reason) {
        if (!condition) throw new InvalidOperationException(reason);
    }

    [StructLayout(LayoutKind.Sequential)]
    struct Buffer : IDisposable {
        public ulong Owner, Lease;
        public IntPtr Data;
        public UIntPtr Length;
        public uint Width, Height, Stride;

        public byte[] Copy(ulong owner, int width = 0, int height = 0) {
            ulong length = Length.ToUInt64();
            Require(owner != 0 && Owner == owner && Lease != 0 && Data != IntPtr.Zero &&
                length > 0 && length <= (32 << 20), "invalid lease or length");
            Require(width == Width && height == Height && Stride == checked(4 * width) &&
                (width == 0 ? height == 0 : height > 0 && length == (ulong)Stride * Height), "invalid RGBA8 layout");
            var bytes = new byte[(int)length];
            Marshal.Copy(Data, bytes, 0, bytes.Length);
            return bytes;
        }

        public void Dispose() {
            if (Lease != 0) Require(hebi_release(Owner, Lease), "release failed");
        }
    }

    static Buffer Request(ulong id, ulong frame, object command) {
        var bytes = Utf8.GetBytes(Json.Serialize(command));
        return hebi_call(Version, id, frame, bytes, (UIntPtr)bytes.Length);
    }

    static T Call<T>(ulong id, ulong frame, object command) {
        using (var result = Request(id, frame, command)) {
            Require(result.Lease != 0, "command rejected: " + typeof(T).Name + " view=" + id + " frame=" + frame);
            return Json.Deserialize<T>(Utf8.GetString(result.Copy(id)));
        }
    }

    sealed class Meta {
        public bool epub { get; set; }
        public bool rtl { get; set; }
        public string[] toc { get; set; }
        public int index { get; set; }
        public bool restored { get; set; }
        public Dictionary<string,string> revision { get; set; }
    }

    sealed class ChapterLink {
        public int index { get; set; }
        public string fragment { get; set; }
    }

    sealed class ChapterData {
        public int occurrence { get; set; }
        public string resource { get; set; }
        public object[] texts { get; set; }
        public ChapterLink[] links { get; set; }
        public object focus { get; set; }
    }

    sealed class Frame {
        public ulong frame { get; set; }
        public Dictionary<string,string> assets { get; set; }
        public ChapterData chapter { get; set; }
        public int width { get; set; }
        public int height { get; set; }
        public int rows { get; set; }
        public int page { get; set; }
        public long header { get; set; }
        public long startxref { get; set; }
        public long physicalXref { get; set; }
        public double[] matrix { get; set; }
        public Details details { get; set; }
        public Glyph[] glyphs { get; set; }
    }

    sealed class Glyph {
        public int index { get; set; }
        public int stream { get; set; }
        public int? mcid { get; set; }
        public double[] origin { get; set; }
        public string letter { get; set; }
        public float[][] quad { get; set; }
    }

    sealed class Marks {
        public int count { get; set; }
        public object[] marks { get; set; }
        public bool saved { get; set; }
    }

    sealed class Span {
        public int start { get; set; }
        public int end { get; set; }
    }
}
