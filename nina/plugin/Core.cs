// BrightCAL's own code (Rust), reached through a few plain functions.
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;

namespace BrightCal {

    internal static unsafe class Core {
        [StructLayout(LayoutKind.Sequential)]
        public struct Frame {
            public byte* Px;
            public uint W, H, WaitMs;
            public int Pointer, Busy;
        }
        /// NINA's equipment, as three functions. The order is that of `Table` in host.rs.
        [StructLayout(LayoutKind.Sequential)]
        public struct Table {
            public delegate* unmanaged[Cdecl]<int, double*, delegate* unmanaged[Cdecl]<void*, byte*, nuint, void>, void*, int> State;
            public delegate* unmanaged[Cdecl]<int, int, double, double, delegate* unmanaged[Cdecl]<void*, byte*, nuint, void>, void*, int> Run;
            public delegate* unmanaged[Cdecl]<int, int, int, int, double, int, byte*, delegate* unmanaged[Cdecl]<void*, ushort*, uint, uint, uint, void>, delegate* unmanaged[Cdecl]<void*, byte*, nuint, void>, void*, int> Shoot;
        }

        private static readonly IntPtr lib = NativeLibrary.Load(Path.Combine(Path.GetDirectoryName(typeof(Core).Assembly.Location), "brightcal_nina.native"));
        private static IntPtr F(string n) => NativeLibrary.GetExport(lib, n);
        private static readonly delegate* unmanaged[Cdecl]<Table*, double, IntPtr> open = (delegate* unmanaged[Cdecl]<Table*, double, IntPtr>)F("bc_open");
        private static readonly delegate* unmanaged[Cdecl]<IntPtr, void> close = (delegate* unmanaged[Cdecl]<IntPtr, void>)F("bc_close");
        private static readonly delegate* unmanaged[Cdecl]<IntPtr, int, float, float, int, byte*, nuint, void> ev = (delegate* unmanaged[Cdecl]<IntPtr, int, float, float, int, byte*, nuint, void>)F("bc_event");
        private static readonly delegate* unmanaged[Cdecl]<IntPtr, uint, uint, float, Frame*, int> draw = (delegate* unmanaged[Cdecl]<IntPtr, uint, uint, float, Frame*, int>)F("bc_draw");
        private static readonly delegate* unmanaged[Cdecl]<IntPtr, int, byte*, nuint, nuint> text = (delegate* unmanaged[Cdecl]<IntPtr, int, byte*, nuint, nuint>)F("bc_text");
        private static readonly delegate* unmanaged[Cdecl]<IntPtr, uint*, void> theme = (delegate* unmanaged[Cdecl]<IntPtr, uint*, void>)F("bc_theme");
        private static readonly delegate* unmanaged[Cdecl]<int, double> simGet = (delegate* unmanaged[Cdecl]<int, double>)F("bc_sim_get");
        private static readonly delegate* unmanaged[Cdecl]<int, double, double, void> simSet = (delegate* unmanaged[Cdecl]<int, double, double, void>)F("bc_sim_set");
        private static readonly delegate* unmanaged[Cdecl]<int, int, int, int, double, delegate* unmanaged[Cdecl]<void*, ushort*, uint, uint, uint, void>, void*, void> simShoot = (delegate* unmanaged[Cdecl]<int, int, int, int, double, delegate* unmanaged[Cdecl]<void*, ushort*, uint, uint, uint, void>, void*, void>)F("bc_sim_shoot");

        public static IntPtr Open(Table t, double focal) {
            var s = open(&t, focal);
            if (s == IntPtr.Zero) throw new Exception("BrightCAL did not start.");
            return s;
        }
        public static void Close(IntPtr s) => close(s);
        public static void Event(IntPtr s, Input e) {
            var b = Encoding.UTF8.GetBytes(e.Text ?? "");
            fixed (byte* p = b) ev(s, e.Kind, e.A, e.B, e.C, p, (nuint)b.Length);
        }
        public static bool Draw(IntPtr s, int w, int h, double dpi, out Frame f) {
            Frame o;
            var ok = draw(s, (uint)w, (uint)h, (float)dpi, &o) == 1;
            f = ok ? o : default;
            return ok;
        }
        /// Background, text, button, its text, selected, border: each 0xRRGGBB.
        public static void Theme(IntPtr s, uint[] c) { fixed (uint* p = c) theme(s, p); }
        public static string Text(IntPtr s, int what) {
            var b = new byte[4096];
            fixed (byte* p = b) return Encoding.UTF8.GetString(b, 0, (int)Math.Min(text(s, what, p, (nuint)b.Length), (nuint)b.Length));
        }

        public static double SimGet(int what) => simGet(what);
        public static void SimSet(int what, double a, double b = 0) => simSet(what, a, b);
        private sealed class Shot { public ushort[] Data; public int W, H; }
        public static (ushort[] data, int w, int h) SimShoot(int x, int y, int w, int h, double exp) {
            var s = new Shot();
            var g = GCHandle.Alloc(s);
            try { simShoot(x, y, w, h, exp, &Take, (void*)GCHandle.ToIntPtr(g)); } finally { g.Free(); }
            return (s.Data, s.W, s.H);
        }
        [UnmanagedCallersOnly(CallConvs = new[] { typeof(System.Runtime.CompilerServices.CallConvCdecl) })]
        private static void Take(void* c, ushort* p, uint w, uint h, uint max) {
            var s = (Shot)GCHandle.FromIntPtr((IntPtr)c).Target;
            (s.W, s.H) = ((int)w, (int)h);
            s.Data = new Span<ushort>(p, (int)(w * h)).ToArray();
        }
    }

    /// Mouse or keyboard, numbered as in `Screen::event` (lib.rs).
    internal struct Input { public int Kind, C; public float A, B; public string Text; }
}
