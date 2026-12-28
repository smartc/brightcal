// The panel in NINA's Imaging tab. BrightCAL draws its own screens; this shows
// them and passes on the mouse and the keyboard.
using NINA.Core.Utility;
using NINA.Equipment.Interfaces.Mediator;
using NINA.Equipment.Interfaces.ViewModel;
using NINA.Plugin;
using NINA.Plugin.Interfaces;
using NINA.Profile.Interfaces;
using NINA.WPF.Base.Interfaces.Mediator;
using System;
using System.Collections.Concurrent;
using System.ComponentModel.Composition;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Imaging;

[assembly: AssemblyTitle("BrightCAL")]
[assembly: AssemblyProduct("BrightCAL")]
[assembly: AssemblyCompany("BrightCAL")]
[assembly: AssemblyDescription("Star test collimation: defocuses a star and guides the last fine turns of the mirrors, screw by screw.")]
[assembly: AssemblyVersion("0.1.0.0")]
[assembly: AssemblyFileVersion("0.1.0.0")]
[assembly: Guid("c1b5a7f2-3a0e-4c57-9a55-8b0f4f5e2d10")]
[assembly: ComVisible(false)]
[assembly: AssemblyMetadata("MinimumApplicationVersion", "3.2.0.9001")]
[assembly: AssemblyMetadata("License", "GPL-3.0-only")]
[assembly: AssemblyMetadata("LicenseURL", "https://www.gnu.org/licenses/gpl-3.0.html")]
[assembly: AssemblyMetadata("Repository", "")]
[assembly: AssemblyMetadata("Homepage", "")]
[assembly: AssemblyMetadata("Tags", "collimation,star test,Ritchey-Chretien")]
[assembly: AssemblyMetadata("LongDescription", "BrightCAL's star test inside NINA, with the equipment that is connected there. Open the Imaging tab and look for the BrightCAL panel. It moves the focuser, the filter wheel and the mount, but only after you press a button that says so. It never touches the dome or roof.")]

namespace BrightCal {

    [Export(typeof(IPluginManifest))]
    public class Plugin : PluginBase { }

    [Export(typeof(ResourceDictionary))]
    public class Templates : ResourceDictionary {
        public Templates() {
            Add(typeof(Panel).FullName + "_Dockable", new DataTemplate { VisualTree = new FrameworkElementFactory(typeof(Surface)) });
        }
    }

    internal sealed class Cmd : ICommand {
        private readonly Action run;
        public Cmd(Action a) { run = a; }
        public event EventHandler CanExecuteChanged { add { } remove { } }
        public bool CanExecute(object p) => true;
        public void Execute(object p) => run();
    }

    /// Where the picture is shown.
    public sealed class Surface : FrameworkElement {
        public Surface() {
            Focusable = true;
            FocusVisualStyle = null;
            ClipToBounds = true;
            UseLayoutRounding = true;
            RenderOptions.SetBitmapScalingMode(this, BitmapScalingMode.NearestNeighbor);
            DataContextChanged += (_, _) => Attach();
            Loaded += (_, _) => Attach();
            Unloaded += (_, _) => P?.Detach(this);
            IsVisibleChanged += (_, _) => P?.Wake();
        }
        private Panel P => DataContext as Panel;
        private void Attach() { if (IsLoaded) P?.Attach(this); }
        public double Dpi => VisualTreeHelper.GetDpi(this).DpiScaleX;

        protected override Size MeasureOverride(Size s) => new Size(double.IsInfinity(s.Width) ? 1000 : s.Width, double.IsInfinity(s.Height) ? 700 : s.Height);
        protected override void OnRenderSizeChanged(SizeChangedInfo i) { base.OnRenderSizeChanged(i); P?.Resize(this); }
        protected override void OnRender(DrawingContext d) {
            // also makes the empty part take the mouse
            d.DrawRectangle(Brushes.Black, null, new Rect(RenderSize));
            if (P?.Bitmap is WriteableBitmap b) d.DrawImage(b, new Rect(0, 0, b.PixelWidth / Dpi, b.PixelHeight / Dpi));
        }

        internal Point? TestPoint;
        private void Pass(int kind, MouseEventArgs e, int c = 0, float wheel = 0) {
            var p = TestPoint ?? e.GetPosition(this);
            var k = Dpi;
            P?.Send(new Input { Kind = kind, A = (float)(p.X * k), B = kind == 4 ? wheel : (float)(p.Y * k), C = c });
        }
        protected override void OnMouseMove(MouseEventArgs e) => Pass(0, e);
        protected override void OnMouseLeave(MouseEventArgs e) { if (!IsMouseCaptured) Pass(3, e); }
        protected override void OnMouseDown(MouseButtonEventArgs e) {
            if (e.ChangedButton is not (MouseButton.Left or MouseButton.Right)) return;
            Focus();
            CaptureMouse();
            Mods();
            Pass(1, e, e.ChangedButton == MouseButton.Right ? 1 : 0);
            e.Handled = true;
        }
        protected override void OnMouseUp(MouseButtonEventArgs e) {
            if (e.ChangedButton is not (MouseButton.Left or MouseButton.Right)) return;
            Pass(2, e, e.ChangedButton == MouseButton.Right ? 1 : 0);
            if (e.LeftButton == MouseButtonState.Released && e.RightButton == MouseButtonState.Released) ReleaseMouseCapture();
            e.Handled = true;
        }
        protected override void OnMouseWheel(MouseWheelEventArgs e) { Pass(4, e, 0, e.Delta * 0.4f); e.Handled = true; }
        protected override void OnGotKeyboardFocus(KeyboardFocusChangedEventArgs e) => P?.Send(new Input { Kind = 8, C = 1 });
        protected override void OnLostKeyboardFocus(KeyboardFocusChangedEventArgs e) => P?.Send(new Input { Kind = 8, C = 0 });
        protected override void OnTextInput(TextCompositionEventArgs e) {
            if (!string.IsNullOrEmpty(e.Text)) { P?.Send(new Input { Kind = 5, Text = e.Text }); e.Handled = true; }
        }
        private static int ModBits() {
            var m = Keyboard.Modifiers;
            return (m.HasFlag(ModifierKeys.Control) ? 1 : 0) | (m.HasFlag(ModifierKeys.Shift) ? 2 : 0) | (m.HasFlag(ModifierKeys.Alt) ? 4 : 0);
        }
        private void Mods() => P?.Send(new Input { Kind = 9, C = ModBits() });
        private static string Name(Key k) => k switch {
            Key.Back => "Backspace", Key.Delete => "Delete", Key.Left => "ArrowLeft", Key.Right => "ArrowRight", Key.Up => "ArrowUp", Key.Down => "ArrowDown",
            Key.Enter => "Enter", Key.Tab => "Tab", Key.Home => "Home", Key.End => "End", Key.Escape => "Escape", Key.PageUp => "PageUp", Key.PageDown => "PageDown",
            Key.A => "A", Key.Z => "Z", _ => null
        };
        protected override void OnKeyDown(KeyEventArgs e) {
            Mods();
            var ctrl = Keyboard.Modifiers == ModifierKeys.Control;
            if (ctrl && e.Key == Key.V) { try { P?.Send(new Input { Kind = 10, Text = Clipboard.GetText() }); } catch (ExternalException) { } e.Handled = true; return; }
            if (ctrl && e.Key == Key.C) { P?.Send(new Input { Kind = 11 }); e.Handled = true; return; }
            if (Name(e.Key) is string n && (ctrl || e.Key is not (Key.A or Key.Z))) { P?.Send(new Input { Kind = 6, Text = n }); e.Handled = true; }
        }
        protected override void OnKeyUp(KeyEventArgs e) {
            Mods();
            if (Name(e.Key) is string n) P?.Send(new Input { Kind = 7, Text = n });
        }
    }

    [Export(typeof(IDockableVM))]
    [PartCreationPolicy(CreationPolicy.Shared)]
    public sealed class Panel : BaseINPC, IDockableVM {
        private readonly Equipment gear;
        private readonly IProfileService profiles;
        private readonly ConcurrentQueue<Input> inputs = new ConcurrentQueue<Input>();
        private readonly AutoResetEvent wake = new AutoResetEvent(false);
        private readonly System.Windows.Threading.Dispatcher ui = Application.Current.Dispatcher;
        private Surface surface;
        private Thread worker;
        private volatile bool quit, seen;
        private (int w, int h, double dpi) size;
        private readonly object gate = new object();
        internal WriteableBitmap Bitmap;
        /// Name of the screen that is up, and the last picture: for rehearsals.
        internal volatile string Label = "";
        internal byte[] Last = Array.Empty<byte>();
        internal (int w, int h) LastSize;

        [ImportingConstructor]
        public Panel(ICameraMediator camera, IImagingMediator imaging, IFocuserMediator focuser, IFilterWheelMediator wheel, IRotatorMediator rotator, ITelescopeMediator mount, IProfileService profiles, IApplicationMediator app) {
            this.profiles = profiles;
            gear = new Equipment(camera, imaging, focuser, wheel, rotator, mount);
            HideCommand = new Cmd(() => Hide(null));
            ImageGeometry = new GeometryGroup();
            ImageGeometry.Children.Add(Geometry.Parse("M10,0 A10,10 0 1 0 10,20 A10,10 0 1 0 10,0 M10,6 A4,4 0 1 0 10,14 A4,4 0 1 0 10,6"));
            ImageGeometry.Freeze();
            ui.ShutdownStarted += (_, _) => End();
            Rehearsal.Start(this, app, profiles, camera, focuser, wheel, rotator, mount);
        }

        // -- as NINA wants it -------------------------------------------------
        private bool visible = true;
        public string ContentId => typeof(Panel).FullName;
        public string Title { get; set; } = "BrightCAL";
        public bool CanClose { get; set; } = true;
        public bool IsClosed { get; set; }
        public bool HasSettings { get; set; }
        public bool IsTool => false;
        public bool IsVisible { get => visible; set { visible = value; RaisePropertyChanged(); } }
        public GeometryGroup ImageGeometry { get; set; }
        public ICommand HideCommand { get; }
        public void Hide(object o) { IsVisible = !IsVisible; }

        // -- the screen thread's side -------------------------------------------
        internal void Attach(Surface s) {
            surface = s;
            Resize(s);
        }
        internal void Detach(Surface s) {
            if (surface == s) { surface = null; seen = false; }
        }
        internal void Resize(Surface s) {
            if (s != surface) return;
            var k = s.Dpi;
            lock (gate) size = ((int)(s.ActualWidth * k), (int)(s.ActualHeight * k), k);
            Wake();
        }
        internal void Wake() {
            seen = surface?.IsVisible == true;
            // nothing runs until the panel is looked at for the first time
            if (seen && worker == null && !quit) {
                worker = new Thread(Work) { IsBackground = true, Name = "BrightCAL screen" };
                worker.Start();
            }
            wake.Set();
        }
        internal void Send(Input i) { inputs.Enqueue(i); wake.Set(); }

        private void Show(byte[] px, int w, int h, int pointer) {
            var s = surface;
            if (s == null) return;
            var k = s.Dpi;
            if (Bitmap == null || Bitmap.PixelWidth != w || Bitmap.PixelHeight != h) {
                Bitmap = new WriteableBitmap(w, h, 96 * k, 96 * k, PixelFormats.Bgr32, null);
                s.InvalidateVisual();
            }
            Bitmap.WritePixels(new Int32Rect(0, 0, w, h), px, w * 4, 0);
            s.Cursor = pointer switch { 1 => Cursors.Hand, 2 => Cursors.IBeam, 3 => Cursors.SizeWE, _ => Cursors.Arrow };
        }

        /// For rehearsals: a click on the panel. A negative x counts from the right.
        internal void ClickForTest(double x, double y) {
            surface.TestPoint = new Point(x < 0 ? surface.ActualWidth + x : x, y);
            surface.RaiseEvent(new MouseEventArgs(Mouse.PrimaryDevice, Environment.TickCount) { RoutedEvent = Mouse.MouseMoveEvent });
            foreach (var e in new[] { Mouse.MouseDownEvent, Mouse.MouseUpEvent }) surface.RaiseEvent(new MouseButtonEventArgs(Mouse.PrimaryDevice, Environment.TickCount, MouseButton.Left) { RoutedEvent = e });
            surface.TestPoint = null;
        }

        private void End() {
            quit = true;
            wake.Set();
            // lets a running move or exposure be stopped before NINA goes
            worker?.Join(4000);
        }

        private uint[] colours;
        /// The colours of the theme that is active in NINA.
        private uint[] Colours() {
            var t = profiles.ActiveProfile?.ColorSchemaSettings?.ColorSchema;
            if (t == null) return null;
            var g = t.BackgroundColor;
            // a see-through colour, as it looks on the background
            uint C(Color x) {
                uint M(byte a, byte b) => (uint)((a * x.A + b * (255 - x.A)) / 255);
                return M(x.R, g.R) << 16 | M(x.G, g.G) << 8 | M(x.B, g.B);
            }
            return new[] { C(g), C(t.PrimaryColor), C(t.ButtonBackgroundColor), C(t.ButtonForegroundColor), C(t.ButtonBackgroundSelectedColor), C(t.BorderColor) };
        }

        // -- BrightCAL's side: one thread of its own --------------------------
        private unsafe void Work() {
            var s = IntPtr.Zero;
            try {
                s = Core.Open(gear.Table(), profiles.ActiveProfile.TelescopeSettings.FocalLength);
                var wait = 0;
                while (!quit) {
                    if (wait > 0) wake.WaitOne(wait);
                    if (quit) break;
                    while (inputs.TryDequeue(out var i)) Core.Event(s, i);
                    var c = Colours();
                    if (c != null && !c.AsSpan().SequenceEqual(colours)) Core.Theme(s, colours = c);
                    (int w, int h, double dpi) z;
                    lock (gate) z = size;
                    if (z.w < 100 || z.h < 100) { wait = 200; continue; }
                    if (!Core.Draw(s, z.w, z.h, z.dpi, out var f)) throw new Exception("BrightCAL's screen failed. BrightCAL-NINA.log in %APPDATA%\\BrightCAL says why.");
                    gear.Block(f.Busy != 0);
                    Label = Core.Text(s, 1);
                    var px = new ReadOnlySpan<byte>(f.Px, z.w * z.h * 4);
                    if (seen && !px.SequenceEqual(Last)) {
                        var copy = px.ToArray();
                        (Last, LastSize) = (copy, (z.w, z.h));
                        try {
                            ui.Invoke(() => Show(copy, z.w, z.h, f.Pointer), System.Windows.Threading.DispatcherPriority.Render, CancellationToken.None, TimeSpan.FromSeconds(1));
                        } catch (TimeoutException) {
                            // NINA is busy, or nobody is connected to this PC's screen
                            Last = Array.Empty<byte>();
                        }
                    } else if (!seen) {
                        Last = Array.Empty<byte>();
                    }
                    if (Core.Text(s, 0) is { Length: > 0 } t) ui.BeginInvoke(() => { try { Clipboard.SetText(t); } catch (ExternalException) { } });
                    // out of sight a running test goes on, slowly
                    wait = seen ? (int)Math.Clamp(f.WaitMs, 30, 250) : f.Busy != 0 ? 250 : 1000;
                }
            } catch (Exception e) {
                Logger.Error(e);
                Label = "FAILED " + e.Message;
                if (!quit) ui.BeginInvoke(() => NINA.Core.Utility.Notification.Notification.ShowError("BrightCAL: " + e.Message));
            } finally {
                if (s != IntPtr.Zero) Core.Close(s);
                gear.Block(false);
            }
        }
    }
}
