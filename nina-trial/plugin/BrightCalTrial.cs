// Trial only: can NINA deliver small frames quickly enough for BrightCAL's
// live averaged picture? One panel, no turns, no focuser or mount moves.
using NINA.Core.Enum;
using NINA.Core.Model;
using NINA.Core.Utility;
using NINA.Equipment.Interfaces.Mediator;
using NINA.Equipment.Interfaces.ViewModel;
using NINA.Equipment.Model;
using NINA.Plugin;
using NINA.Plugin.Interfaces;
using NINA.Profile.Interfaces;
using NINA.WPF.Base.Interfaces.Mediator;
using System;
using System.Collections.Generic;
using System.ComponentModel.Composition;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Input;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Imaging;

[assembly: AssemblyTitle("BrightCAL trial")]
[assembly: AssemblyProduct("BrightCAL trial")]
[assembly: AssemblyCompany("BrightCAL")]
[assembly: AssemblyDescription("Speed trial: cropped star frames through NINA, averaged and measured by BrightCAL.")]
[assembly: AssemblyVersion("0.0.1.0")]
[assembly: AssemblyFileVersion("0.0.1.0")]
[assembly: Guid("5b0c6f0e-6f0c-4b59-9d0f-6f3f2f7c1a11")]
[assembly: ComVisible(false)]
[assembly: AssemblyMetadata("MinimumApplicationVersion", "3.2.0.9001")]
[assembly: AssemblyMetadata("License", "GPL-3.0-only")]
[assembly: AssemblyMetadata("LicenseURL", "https://www.gnu.org/licenses/gpl-3.0.html")]
[assembly: AssemblyMetadata("Repository", "")]
[assembly: AssemblyMetadata("Homepage", "")]
[assembly: AssemblyMetadata("Tags", "collimation")]
[assembly: AssemblyMetadata("LongDescription", "A speed trial. It only takes pictures; it never moves the focuser, the mount or anything else.")]

namespace BrightCalTrial {

    [Export(typeof(IPluginManifest))]
    public class Plugin : PluginBase { }

    /// BrightCAL's own measuring code (Rust).
    internal static unsafe class Core {
        [StructLayout(LayoutKind.Sequential)]
        public struct Reading {
            public float X, Y, R, OffX, OffY, Off;
            public uint Frames, Side, Clipped, State;
        }
        private static readonly IntPtr lib = NativeLibrary.Load(Path.Combine(Path.GetDirectoryName(typeof(Core).Assembly.Location), "brightcal_core.native"));
        private static IntPtr F(string n) => NativeLibrary.GetExport(lib, n);
        private static readonly delegate* unmanaged[Cdecl]<IntPtr> make = (delegate* unmanaged[Cdecl]<IntPtr>)F("bc_new");
        private static readonly delegate* unmanaged[Cdecl]<IntPtr, void> free = (delegate* unmanaged[Cdecl]<IntPtr, void>)F("bc_free");
        private static readonly delegate* unmanaged[Cdecl]<IntPtr, ushort*, uint, uint, ushort, float, uint, Reading*, int> frame = (delegate* unmanaged[Cdecl]<IntPtr, ushort*, uint, uint, ushort, float, uint, Reading*, int>)F("bc_frame");
        private static readonly delegate* unmanaged[Cdecl]<IntPtr, byte*, uint, uint> picture = (delegate* unmanaged[Cdecl]<IntPtr, byte*, uint, uint>)F("bc_picture");
        public static IntPtr New() => make();
        public static void Free(IntPtr c) => free(c);
        public static Reading Frame(IntPtr c, ushort[] d, int w, int h, ushort max, float r, uint keep) {
            if (d.Length < w * h) throw new Exception($"The frame has {d.Length} values, not {w} x {h}.");
            Reading o;
            fixed (ushort* p = d) {
                if (frame(c, p, (uint)w, (uint)h, max, r, keep, &o) != 0) throw new Exception("Measuring the frame failed.");
            }
            return o;
        }
        public static BitmapSource Picture(IntPtr c, uint side) {
            var b = new byte[side * side];
            fixed (byte* p = b) { if (picture(c, p, (uint)b.Length) != side) return null; }
            var s = BitmapSource.Create((int)side, (int)side, 96, 96, PixelFormats.Gray8, null, b, (int)side);
            s.Freeze();
            return s;
        }
    }

    [Export(typeof(ResourceDictionary))]
    public class Templates : ResourceDictionary {
        public Templates() {
            const string xaml = @"<DataTemplate xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation'>
<ScrollViewer VerticalScrollBarVisibility='Auto'><StackPanel Margin='10' TextElement.Foreground='{DynamicResource PrimaryBrush}'>
<TextBlock TextWrapping='Wrap' Text='This panel only takes pictures: it moves nothing. The speed test needs no star. For the live picture, point at a bright star and defocus it to a ring first.'/>
<StackPanel Orientation='Horizontal' Margin='0,8,0,0'><TextBlock Text='Exposure (s) ' VerticalAlignment='Center'/><TextBox Width='60' Text='{Binding Exposure, UpdateSourceTrigger=LostFocus}'/></StackPanel>
<Button Margin='0,8,0,0' Height='32' Command='{Binding LiveCommand}'><TextBlock Text='{Binding LiveText}' Foreground='{DynamicResource ButtonForegroundBrush}' Margin='8,0'/></Button>
<Button Margin='0,6,0,0' Height='32' Command='{Binding TestCommand}'><TextBlock Text='Speed test' Foreground='{DynamicResource ButtonForegroundBrush}' Margin='8,0'/></Button>
<TextBlock Margin='0,10,0,0' FontSize='22' Text='{Binding Headline}'/>
<TextBlock TextWrapping='Wrap' Text='{Binding Status}'/>
<Image Margin='0,8,0,0' MaxHeight='420' Stretch='Uniform' Source='{Binding Picture}'/>
<TextBlock Margin='0,8,0,0' FontFamily='Consolas' TextWrapping='Wrap' Text='{Binding Results}'/>
</StackPanel></ScrollViewer></DataTemplate>";
            Add(typeof(Panel).FullName + "_Dockable", XamlReader.Parse(xaml));
        }
    }

    internal sealed class Cmd : ICommand {
        private readonly Action run;
        public Cmd(Action a) { run = a; }
        public event EventHandler CanExecuteChanged { add { } remove { } }
        public bool CanExecute(object p) => true;
        public void Execute(object p) => run();
    }

    [Export(typeof(IDockableVM))]
    [PartCreationPolicy(CreationPolicy.Shared)]
    public sealed class Panel : BaseINPC, IDockableVM {
        private readonly ICameraMediator camera;
        private readonly IImagingMediator imaging;
        private readonly IProfileService profiles;
        private readonly IApplicationMediator app;
        private readonly Progress<ApplicationStatus> quiet = new Progress<ApplicationStatus>();
        private CancellationTokenSource running;
        private readonly string rehearsal;

        [ImportingConstructor]
        public Panel(ICameraMediator camera, IImagingMediator imaging, IProfileService profiles, IApplicationMediator app) {
            (this.camera, this.imaging, this.profiles, this.app) = (camera, imaging, profiles, app);
            LiveCommand = new Cmd(() => Toggle(Live));
            TestCommand = new Cmd(() => Toggle(SpeedTest));
            HideCommand = new Cmd(() => Hide(null));
            ImageGeometry = new GeometryGroup();
            ImageGeometry.Children.Add(Geometry.Parse("M10,0 A10,10 0 1 0 10,20 A10,10 0 1 0 10,0 M10,6 A4,4 0 1 0 10,14 A4,4 0 1 0 10,6"));
            ImageGeometry.Freeze();
            rehearsal = Environment.GetEnvironmentVariable("BRIGHTCAL_NINA_REHEARSAL");
            if (string.IsNullOrEmpty(rehearsal)) rehearsal = null;
            if (rehearsal != null) _ = Rehearse(rehearsal);
        }

        // -- what the panel shows -------------------------------------------
        private string exposure = "0.5", status = "", headline = "", results = "", liveText = "Start";
        private BitmapSource picture;
        private bool visible = true;
        public string Exposure { get => exposure; set { exposure = value; RaisePropertyChanged(); } }
        public string Status { get => status; set { status = value; RaisePropertyChanged(); } }
        public string Headline { get => headline; set { headline = value; RaisePropertyChanged(); } }
        public string Results { get => results; set { results = value; RaisePropertyChanged(); } }
        public string LiveText { get => liveText; set { liveText = value; RaisePropertyChanged(); } }
        public BitmapSource Picture { get => picture; set { picture = value; RaisePropertyChanged(); } }
        public ICommand LiveCommand { get; }
        public ICommand TestCommand { get; }
        public string ContentId => typeof(Panel).FullName;
        public string Title { get; set; } = "BrightCAL trial";
        public bool CanClose { get; set; } = true;
        public bool IsClosed { get; set; }
        public bool HasSettings { get; set; }
        public bool IsTool => false;
        public bool IsVisible { get => visible; set { visible = value; RaisePropertyChanged(); } }
        public GeometryGroup ImageGeometry { get; set; }
        public ICommand HideCommand { get; }
        public void Hide(object o) { IsVisible = !IsVisible; }

        // -- running --------------------------------------------------------
        private void Toggle(Func<CancellationToken, Task> job) {
            if (running != null) { Logger.Info("BrightCAL trial: stop pressed"); running.Cancel(); return; }
            _ = Run(job);
        }
        private async Task Run(Func<CancellationToken, Task> job) {
            if (!camera.GetInfo().Connected) { Status = "Connect the camera in NINA first."; return; }
            if (!camera.IsFreeToCapture(this)) { Status = "NINA is using the camera. Stop the sequence or loop first."; return; }
            running = new CancellationTokenSource();
            camera.RegisterCaptureBlock(this);
            LiveText = "Stop";
            try {
                await Task.Run(() => job(running.Token));
            } catch (OperationCanceledException e) {
                Status = running.IsCancellationRequested ? "Stopped." : "NINA stopped the capture.";
                Logger.Info("BrightCAL trial: " + Status + (running.IsCancellationRequested ? "" : " " + e));
            } catch (Exception e) {
                Logger.Error(e);
                Status = "It stopped: " + e.Message;
            } finally {
                camera.ReleaseCaptureBlock(this);
                running.Dispose();
                running = null;
                LiveText = "Start";
            }
        }
        private double Seconds() {
            if (!double.TryParse(Exposure.Replace(',', '.'), NumberStyles.Float, CultureInfo.InvariantCulture, out var s) || s <= 0 || s > 30) throw new Exception("The exposure must be between 0 and 30 seconds.");
            return s;
        }

        private sealed class Frame { public ushort[] Data; public int W, H; public ushort Max; public double Ms; }

        /// One picture through NINA. `crop` in sensor pixels, null = all of it.
        private async Task<Frame> Shoot(double exp, Int32Rect? crop, CancellationToken ct) {
            var q = new CaptureSequence(exp, CaptureSequence.ImageTypes.SNAPSHOT, null, null, 1) { Gain = -1, Offset = -1 };
            if (crop is Int32Rect c) {
                q.EnableSubSample = true;
                q.SubSambleRectangle = new ObservableRectangle(c.X, c.Y, c.Width, c.Height);
            }
            var t = Stopwatch.StartNew();
            var data = await imaging.CaptureImage(q, ct, quiet);
            var img = await data.ToImageData(quiet, ct);
            var p = img.Properties;
            var bits = Math.Clamp(p.BitDepth, 8, 16);
            return new Frame { Data = img.Data.FlatArray, W = p.Width, H = p.Height, Max = (ushort)((1 << bits) - 1), Ms = t.Elapsed.TotalMilliseconds };
        }

        private static Int32Rect Around(double x, double y, int size, int w, int h) {
            (int, int) Lim(double c, int max) {
                var s = Math.Min(size, max) / 16 * 16;
                return ((int)Math.Clamp(c - s / 2.0, 0, max - s) / 16 * 16, s);
            }
            var (x0, cw) = Lim(x, w);
            var (y0, ch) = Lim(y, h);
            return new Int32Rect(x0, y0, cw, ch);
        }

        private async Task<(Core.Reading star, int w, int h)> Find(double exp, bool need, CancellationToken ct) {
            Status = "Looking for the star in a full frame…";
            var c = Core.New();
            try {
                var f = await Shoot(exp, null, ct);
                var r = Core.Frame(c, f.Data, f.W, f.H, f.Max, 50, 1);
                if (r.State == 0 && need) throw new Exception("No star was found in the frame.");
                return (r, f.W, f.H);
            } finally { Core.Free(c); }
        }

        private async Task Live(CancellationToken ct) {
            var exp = Seconds();
            var (s, w, h) = await Find(exp, true, ct);
            double x = s.X, y = s.Y, r = s.R;
            var c = Core.New();
            var times = new Queue<double>();
            var clock = Stopwatch.StartNew();
            try {
                while (true) {
                    ct.ThrowIfCancellationRequested();
                    var roi = Around(x, y, (int)Math.Clamp(r * 6, 384, 1600), w, h);
                    var f = await Shoot(exp, roi, ct);
                    if (f.W != roi.Width || f.H != roi.Height) throw new Exception($"NINA delivered {f.W} x {f.H} instead of the crop asked for, {roi.Width} x {roi.Height}.");
                    var o = Core.Frame(c, f.Data, f.W, f.H, f.Max, (float)r, 8);
                    if (o.State == 0) throw new Exception("The star was lost.");
                    (x, y, r) = (roi.X + o.X, roi.Y + o.Y, o.R);
                    times.Enqueue(clock.Elapsed.TotalSeconds);
                    if (times.Count > 10) times.Dequeue();
                    var fps = times.Count > 1 ? (times.Count - 1) / (times.Last() - times.First()) : 0;
                    Show(c, o, $"{fps:0.0} frames a second at {exp:0.###} s, crop {f.W} x {f.H}, average of the last {Math.Min(o.Frames, 8)}");
                }
            } finally { Core.Free(c); }
        }
        private void Show(IntPtr c, Core.Reading o, string text) {
            Picture = Core.Picture(c, o.Side);
            Headline = o.State == 2 ? $"Shadow {o.Off:0.0} % off centre" : "Not a clean ring yet";
            Status = text + (o.Clipped != 0 ? ". Overexposed: use a shorter exposure" : "") + $". Star {2 * o.R:0} px wide.";
        }

        private static double Median(IEnumerable<double> v) { var a = v.OrderBy(q => q).ToArray(); return a[a.Length / 2]; }

        /// Time spent on top of the exposure, for several crop sizes.
        private async Task SpeedTest(CancellationToken ct) {
            var info = camera.GetInfo();
            var log = new StringBuilder();
            var exp = Seconds();
            log.AppendLine($"{DateTime.Now:yyyy-MM-dd HH:mm}  {info.Name}  {info.XSize} x {info.YSize}, {info.BitDepth} bit, crops {(info.CanSubSample ? "yes" : "NO")}, live view {(info.CanShowLiveView ? "yes" : "no")}");
            var (s, w, h) = await Find(exp, false, ct);
            // speed needs no star: a capped camera or daylight will do
            var star = s.State == 2;
            if (!star) (s.X, s.Y, s.R) = (w / 2f, h / 2f, 50);
            log.AppendLine(star ? $"star at {s.X:0}, {s.Y:0}, radius {s.R:0.0} px" : "no star: speed only, crops from the middle of the frame");
            log.AppendLine($"{"crop",-12}{"exp s",6}{"extra ms",10}{"worst",8}{"measure",9}{"per s",7}  placed");
            var last = default(Core.Reading);
            var c = IntPtr.Zero;
            try {
                foreach (var size in new[] { 0, 1600, 800, 400 }) {
                    foreach (var e in size == 0 ? new[] { exp } : new[] { exp, Math.Max(0.1, info.ExposureMin) }.Distinct()) {
                        if (c != IntPtr.Zero) Core.Free(c);
                        c = Core.New();
                        Int32Rect? roi = size == 0 ? null : Around(s.X, s.Y, size, w, h);
                        var (ms, own) = (new List<double>(), new List<double>());
                        var n = size == 0 ? 4 : 12;
                        string placed = "";
                        for (var i = 0; i <= n; i++) {
                            ct.ThrowIfCancellationRequested();
                            Status = $"Speed test: {(size == 0 ? "full frame" : size + " px crop")}, {e:0.###} s, picture {i + 1} of {n + 1}";
                            var f = await Shoot(e, roi, ct);
                            var t = Stopwatch.StartNew();
                            var o = Core.Frame(c, f.Data, f.W, f.H, f.Max, s.R, 8);
                            if (star && o.State != 0) Show(c, last = o, Status);
                            // the first one after a change of crop sets up the camera
                            if (i > 0) { ms.Add(f.Ms - e * 1000); own.Add(t.Elapsed.TotalMilliseconds); }
                            if (i == n) {
                                var (dx, dy) = ((roi?.X ?? 0) + o.X - s.X, (roi?.Y ?? 0) + o.Y - s.Y);
                                placed = roi != null && (f.W != roi.Value.Width || f.H != roi.Value.Height) ? $"WRONG SIZE {f.W} x {f.H}" : !star ? "right size" : o.State == 0 ? "NO STAR IN CROP" : Math.Abs(dx) + Math.Abs(dy) < s.R ? "right" : $"star moved {dx:0}, {dy:0}";
                            }
                        }
                        log.AppendLine($"{(size == 0 ? "full" : size.ToString()),-12}{e,6:0.###}{Median(ms),10:0}{ms.Max(),8:0}{Median(own),9:0}{1000 / (e * 1000 + Median(ms) + Median(own)),7:0.0}  {placed}");
                        Results = log.ToString();
                    }
                }
                if (last.State == 2) log.AppendLine($"shadow offset {last.Off:0.0} % (average of {Math.Min(last.Frames, 8)})");
            } finally {
                if (c != IntPtr.Zero) Core.Free(c);
                Results = log.ToString();
                var file = Path.Combine(rehearsal ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments), "BrightCAL"), "nina-speed-test.txt");
                try {
                    Directory.CreateDirectory(Path.GetDirectoryName(file));
                    File.AppendAllText(file, log + Environment.NewLine);
                    Status = "Done. Saved to " + file;
                } catch (Exception x) { Status = "Done, but the results were not saved: " + x.Message; }
            }
        }

        // -- rehearsal without a camera, only in a profile made for it ------
        private async Task Rehearse(string folder) {
            var say = new StringBuilder();
            void Note(string t) { say.AppendLine($"{DateTime.Now:HH:mm:ss} {t}"); File.WriteAllText(Path.Combine(folder, "rehearsal.txt"), say.ToString()); }
            try {
                Note("plugin loaded");
                var ui = Application.Current.Dispatcher;
                for (var i = 0; i < 60 && !await ui.InvokeAsync(() => Application.Current.MainWindow?.IsLoaded == true && Application.Current.MainWindow.ActualWidth > 600); i++) await Task.Delay(1000);
                await Task.Delay(4000);
                if (profiles.ActiveProfile.Name != "BrightCAL trial") { Note("wrong profile, doing nothing: " + profiles.ActiveProfile.Name); return; }
                await ui.InvokeAsync(() => app.ChangeTab(ApplicationTab.IMAGING));
                await camera.Rescan();
                Note("connect: " + await camera.Connect() + ", " + camera.GetInfo().Name);
                dynamic dev = camera.GetDevice();
                if ((string)dev.Id != "4C0BBF74-0D95-41F6-AAD8-D6D58668CF2C") { Note("not the simulator, stopping"); return; }
                object set = dev.Settings;
                object Get(object o, string n) => o.GetType().GetProperty(n).GetValue(o);
                void Set(object o, string n, object v) => o.GetType().GetProperty(n).SetValue(o, v);
                var type = set.GetType().GetProperty("Type");
                type.SetValue(set, Enum.Parse(type.PropertyType, "DIRECTORY"));
                Set(Get(set, "DirectorySettings"), "DirectoryPath", Path.Combine(folder, "frames"));
                Set(Get(set, "RandomSettings"), "ImageWidth", 6224);
                Set(Get(set, "RandomSettings"), "ImageHeight", 4168);
                // the size is read when connecting
                await camera.Disconnect();
                await camera.Connect();
                for (var i = 0; i < 15 && camera.GetInfo().XSize != 6224; i++) await Task.Delay(1000);
                Note("camera size " + camera.GetInfo().XSize);
                await await ui.InvokeAsync(() => Run(SpeedTest));
                Note(Status); Note(Results);
                var live = await ui.InvokeAsync(() => Run(Live));
                await Task.Delay(12000);
                Note("live: " + Headline + " | " + Status);
                await ui.InvokeAsync(() => Shot(Path.Combine(folder, "nina.png")));
                running?.Cancel();
                await live;
                Note("after stop: " + Status + ", free again: " + camera.IsFreeToCapture(new object()));
                await camera.Disconnect();
                Note("finished");
            } catch (Exception e) { Note("FAILED " + e); }
        }
        private static void Shot(string file) {
            var w = Application.Current.MainWindow;
            var b = new RenderTargetBitmap((int)w.ActualWidth, (int)w.ActualHeight, 96, 96, PixelFormats.Pbgra32);
            b.Render(w);
            var p = new PngBitmapEncoder();
            p.Frames.Add(BitmapFrame.Create(b));
            using var s = File.Create(file);
            p.Save(s);
        }
    }
}
