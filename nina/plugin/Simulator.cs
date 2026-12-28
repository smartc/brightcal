// For rehearsals only (see rehearse.ps1): BrightCAL's simulated telescope as
// NINA devices, so that a whole star test runs through NINA's own code. Not
// offered unless the environment variable BRIGHTCAL_STAR_REHEARSAL is set.
using NINA.Astrometry;
using NINA.Core.Enum;
using NINA.Core.Model.Equipment;
using NINA.Core.Utility;
using NINA.Equipment.Interfaces;
using NINA.Equipment.Interfaces.Mediator;
using NINA.Equipment.Interfaces.ViewModel;
using NINA.Equipment.Model;
using NINA.Image.ImageData;
using NINA.Image.Interfaces;
using NINA.Profile.Interfaces;
using NINA.WPF.Base.Interfaces.Mediator;
using System;
using System.Collections.Generic;
using System.ComponentModel.Composition;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace BrightCal {

    /// Any NINA device: answers what is known, remembers what is set.
    public class SimDevice : DispatchProxy {
        internal static IExposureDataFactory Factory;
        private string kind;
        private readonly Dictionary<string, object> values = new Dictionary<string, object>();
        private volatile bool moving;

        public static T Make<T>(string kind) where T : class {
            var d = Create<T, SimDevice>();
            var s = (SimDevice)(object)d;
            s.kind = kind;
            s.values["Connected"] = false;
            foreach (var n in new[] { "Name", "DisplayName", "Description" }) s.values[n] = "BrightCAL simulator";
            s.values["Id"] = "BrightCALsim_" + kind;
            s.values["Category"] = "BrightCAL";
            return d;
        }
        private object Known(string n) {
            switch (kind + "." + n) {
                case "Camera.CameraXSize": return (int)Core.SimGet(5);
                case "Camera.CameraYSize": return (int)Core.SimGet(6);
                case "Camera.PixelSizeX": case "Camera.PixelSizeY": return 7.52;
                case "Camera.ExposureMin": return 0.001;
                case "Camera.ExposureMax": return 60.0;
                case "Camera.BitDepth": return 16;
                case "Camera.MaxBinX": case "Camera.MaxBinY": case "Camera.BinX": case "Camera.BinY": return (short)1;
                case "Camera.CanSubSample": case "Camera.CanGetGain": case "Camera.CanSetGain": return true;
                case "Camera.GainMax": return 300;
                case "Camera.Gain": return (int)Core.SimGet(7);
                case "Camera.SensorName": return "simulated";
                case "Camera.ReadoutModes": return new List<string> { "Default" };
                case "Focuser.Position": return (int)Core.SimGet(0);
                case "Focuser.MaxStep": case "Focuser.MaxIncrement": return 60000;
                case "Focuser.StepSize": return 0.0;
                case "Focuser.IsMoving": return moving;
                case "FilterWheel.Position": return (short)(moving ? -1 : Core.SimGet(1));
                case "Rotator.Position": case "Rotator.MechanicalPosition": return (float)Core.SimGet(2);
                case "Rotator.Synced": return true;
                case "Mount.Coordinates": return new Coordinates(Angle.ByHours(Core.SimGet(3)), Angle.ByDegree(Core.SimGet(4)), Epoch.J2000);
                case "Mount.RightAscension": return Core.SimGet(3);
                case "Mount.Declination": return Core.SimGet(4);
                case "Mount.EquatorialSystem": return Epoch.J2000;
                case "Mount.SiderealTime": return 2.2;
                case "Mount.SiteLatitude": return 50.4;
                case "Mount.Slewing": return moving;
                case "Mount.TrackingEnabled": return Core.SimGet(8) != 0;
                case "Mount.CanSlew": case "Mount.CanSetTrackingEnabled": return true;
                case "Mount.SideOfPier": return PierSide.pierWest;
                case "Mount.TrackingModes": return new List<TrackingMode> { TrackingMode.Sidereal };
                default: return null;
            }
        }
        private async Task For(int ms, CancellationToken ct, Action then) {
            moving = true;
            try { await Task.Delay(ms, ct); then(); } finally { moving = false; }
        }
        private async Task<bool> Yes(Task t) { await t; return true; }

        protected override object Invoke(MethodInfo m, object[] a) {
            var n = m.Name;
            if (n.StartsWith("add_") || n.StartsWith("remove_")) return null;
            if (n.StartsWith("set_")) {
                n = n.Substring(4);
                if (kind == "Camera" && n == "Gain") Core.SimSet(7, (int)a[0]);
                else if (kind == "Mount" && n == "TrackingEnabled") Core.SimSet(8, (bool)a[0] ? 1 : 0);
                else if (kind == "FilterWheel" && n == "Position") {
                    var to = (short)a[0];
                    _ = For(300, CancellationToken.None, () => Core.SimSet(1, to));
                } else values[n] = a[0];
                return null;
            }
            if (n.StartsWith("get_")) {
                n = n.Substring(4);
                if (Known(n) is object v) return v;
                if (values.TryGetValue(n, out v)) return v;
                if (n == "BinningModes") return values[n] = new AsyncObservableCollection<BinningMode> { new BinningMode(1, 1) };
                if (n == "Filters") {
                    var f = new AsyncObservableCollection<FilterInfo>();
                    foreach (var (x, i) in new[] { "L", "R", "G", "B", "Ha" }.Select((x, i) => (x, i))) f.Add(new FilterInfo(x, 0, (short)i));
                    return values[n] = f;
                }
                return Empty(m.ReturnType);
            }
            switch (kind + "." + n) {
                case var c when c.EndsWith(".Connect"): values["Connected"] = true; return Task.FromResult(true);
                case var c when c.EndsWith(".Disconnect"): values["Connected"] = false; return null;
                case "Camera.StartExposure": values["exp"] = ((CaptureSequence)a[0]).ExposureTime; return null;
                case "Camera.WaitUntilExposureIsReady": return Task.Delay((int)((double)values["exp"] * 60), (CancellationToken)a[0]);
                case "Camera.DownloadExposure":
                    return Task.Run<IExposureData>(() => {
                        int V(string k) => values.TryGetValue(k, out var x) ? (int)x : 0;
                        var part = values.TryGetValue("EnableSubSample", out var on) && (bool)on;
                        var (d, w, h) = part ? Core.SimShoot(V("SubSampleX"), V("SubSampleY"), V("SubSampleWidth"), V("SubSampleHeight"), (double)values["exp"]) : Core.SimShoot(0, 0, 0, 0, (double)values["exp"]);
                        return Factory.CreateImageArrayExposureData(d, w, h, 16, false, new ImageMetaData());
                    });
                case "Focuser.Move": {
                    var to = (int)a[0];
                    return For(Math.Clamp(Math.Abs(to - (int)Core.SimGet(0)) / 10, 60, 1500), (CancellationToken)a[1], () => Core.SimSet(0, to));
                }
                case "Mount.SlewToCoordinates": {
                    var to = ((Coordinates)a[0]).Transform(Epoch.J2000);
                    return Yes(For(400, (CancellationToken)a[1], () => Core.SimSet(3, to.RA, to.Dec)));
                }
                case "Mount.DestinationSideOfPier": return PierSide.pierWest;
            }
            return Empty(m.ReturnType);
        }
        private static object Empty(Type t) {
            if (t == typeof(void)) return null;
            if (t == typeof(Task)) return Task.CompletedTask;
            if (t == typeof(string)) return "";
            if (t.IsValueType) return Activator.CreateInstance(t);
            if (t.IsGenericType && t.GetGenericTypeDefinition() == typeof(Task<>)) {
                var r = t.GetGenericArguments()[0];
                return typeof(Task).GetMethod("FromResult").MakeGenericMethod(r).Invoke(null, new[] { r == typeof(bool) ? true : r.IsValueType ? Activator.CreateInstance(r) : null });
            }
            if (t.IsGenericType && t.GetGenericTypeDefinition() == typeof(IList<>)) return Activator.CreateInstance(typeof(List<>).MakeGenericType(t.GetGenericArguments()));
            return null;
        }
    }

    public abstract class SimProvider<T> : IEquipmentProvider<T> where T : class, IDevice {
        private readonly string kind;
        private T one;
        protected SimProvider(string kind) { this.kind = kind; }
        public string Name => "BrightCAL";
        public IList<T> GetEquipment() => Rehearsal.Folder == null ? new List<T>() : new List<T> { (one ??= SimDevice.Make<T>(kind)) };
    }
    [Export(typeof(IEquipmentProvider))]
    public class SimCameras : SimProvider<ICamera> {
        [ImportingConstructor]
        public SimCameras(IExposureDataFactory f) : base("Camera") { SimDevice.Factory = f; }
    }
    [Export(typeof(IEquipmentProvider))]
    public class SimFocusers : SimProvider<IFocuser> { public SimFocusers() : base("Focuser") { } }
    [Export(typeof(IEquipmentProvider))]
    public class SimWheels : SimProvider<IFilterWheel> { public SimWheels() : base("FilterWheel") { } }
    [Export(typeof(IEquipmentProvider))]
    public class SimRotators : SimProvider<IRotator> { public SimRotators() : base("Rotator") { } }
    [Export(typeof(IEquipmentProvider))]
    public class SimMounts : SimProvider<ITelescope> { public SimMounts() : base("Mount") { } }

    /// A whole star test without a person, in a profile made for it.
    internal static class Rehearsal {
        internal static readonly string Folder = Environment.GetEnvironmentVariable("BRIGHTCAL_STAR_REHEARSAL") is { Length: > 0 } f ? f : null;

        internal static void Start(Panel p, IApplicationMediator app, IProfileService profiles, ICameraMediator camera, IFocuserMediator focuser, IFilterWheelMediator wheel, IRotatorMediator rotator, ITelescopeMediator mount) {
            if (Folder != null) _ = Run(p, app, profiles, camera, focuser, wheel, rotator, mount);
        }
        private static async Task Run(Panel p, IApplicationMediator app, IProfileService profiles, ICameraMediator camera, IFocuserMediator focuser, IFilterWheelMediator wheel, IRotatorMediator rotator, ITelescopeMediator mount) {
            var say = new StringBuilder();
            var t0 = DateTime.Now;
            void Note(string t) { say.AppendLine($"{(DateTime.Now - t0).TotalSeconds,6:0.0} {t}"); File.WriteAllText(Path.Combine(Folder, "rehearsal.txt"), say.ToString()); }
            try {
                Note("plugin loaded");
                var ui = Application.Current.Dispatcher;
                for (var i = 0; i < 60 && !await ui.InvokeAsync(() => Application.Current.MainWindow?.IsLoaded == true && Application.Current.MainWindow.ActualWidth > 600); i++) await Task.Delay(1000);
                await Task.Delay(3000);
                if (profiles.ActiveProfile.Name != "BrightCAL rehearsal") { Note("FAILED wrong profile, doing nothing: " + profiles.ActiveProfile.Name); return; }
                async Task<bool> Join(string what, Func<Task<IList<string>>> scan, Func<Task<bool>> connect, Func<IDevice> dev) {
                    if (Environment.GetEnvironmentVariable("BRIGHTCAL_REHEARSAL_WITHOUT") == what) { Note(what + ": left out"); return true; }
                    await scan();
                    var ok = await connect();
                    var id = dev()?.Id;
                    Note($"{what}: connected {ok}, {id}");
                    return ok && id != null && id.StartsWith("BrightCALsim_");
                }
                if (!await Join("camera", camera.Rescan, camera.Connect, camera.GetDevice) || !await Join("focuser", focuser.Rescan, focuser.Connect, focuser.GetDevice) || !await Join("wheel", wheel.Rescan, wheel.Connect, wheel.GetDevice)
                    || !await Join("rotator", rotator.Rescan, rotator.Connect, rotator.GetDevice) || !await Join("mount", mount.Rescan, mount.Connect, mount.GetDevice)) { Note("FAILED not all simulated devices are there"); return; }
                await ui.InvokeAsync(() => app.ChangeTab(ApplicationTab.IMAGING));
                if (Environment.GetEnvironmentVariable("BRIGHTCAL_STAR_AUTO") != "1") {
                    // clicks with the mouse: to Advanced and back, then on to the second step
                    for (var i = 0; i < 60 && p.Label != "StarEquipment"; i++) await Task.Delay(500);
                    await Task.Delay(1500);
                    async Task Click(double x, double y, string what) {
                        await ui.InvokeAsync(() => p.ClickForTest(x, y));
                        await Task.Delay(1500);
                        Note($"clicked {what}: now {p.Label}");
                        await ui.InvokeAsync(() => Window("click-" + what));
                    }
                    await Click(-60, 25, "Advanced");
                    await Click(-60, 25, "Guided");
                    await Click(-220, 517, "Use this equipment");
                    // NINA's two themes, switched as its eye button does
                    var look = profiles.ActiveProfile.ColorSchemaSettings;
                    for (var i = 0; i < 2; i++) {
                        await ui.InvokeAsync(() => (look.ColorSchema, look.AltColorSchema) = (look.AltColorSchema, look.ColorSchema));
                        await Task.Delay(1500);
                        await ui.InvokeAsync(() => Window("theme " + look.ColorSchema.Name));
                    }
                    await Click(-220, 517, "Next");
                    if (p.Label != "StarFind") { Note("FAILED the clicks did nothing"); return; }
                    await Click(-220, 426, "Go to the star");
                    var began = p.Label == "StarFindBusy";
                    await Click(-220, 300, "Stop");
                    var after = Core.SimGet(0);
                    await Task.Delay(3000);
                    Note(began && p.Label == "StarFind" && Core.SimGet(0) == after ? "PASS" : "FAILED to start or stop: " + began + " " + p.Label);
                    return;
                }
                var (last, since, shot) = ("", DateTime.Now, false);
                var report = Environment.GetEnvironmentVariable("BRIGHTCAL_REPORT_OUT");
                while (!File.Exists(report)) {
                    var l = p.Label;
                    if (l != last) { Note(l); (last, since, shot) = (l, DateTime.Now, false); }
                    if (l.StartsWith("FAILED")) return;
                    if (!shot && (DateTime.Now - since).TotalMilliseconds > 700 && p.Last.Length > 0) {
                        shot = true;
                        Save(BitmapSource.Create(p.LastSize.w, p.LastSize.h, 96, 96, PixelFormats.Bgr32, null, p.Last, p.LastSize.w * 4), l);
                        if (l == "StarCentreTurn" || l == "StarEquipment") await ui.InvokeAsync(() => Window("nina-" + l));
                        if (l == "StarLearnTurn") Note("camera kept for BrightCAL: " + !camera.IsFreeToCapture(new object()));
                    }
                    if ((DateTime.Now - since).TotalSeconds > 90) { Note("FAILED stuck at " + l); await ui.InvokeAsync(() => Window("stuck")); return; }
                    await Task.Delay(100);
                }
                Note($"left over: primary {Core.SimGet(9):0.00}, secondary {Core.SimGet(10):0.00}, coma {Core.SimGet(11):0.0} %");
                Note(Core.SimGet(11) < 5 ? "PASS" : "FAILED not collimated");
            } catch (Exception e) { Note("FAILED " + e); }
        }
        private static void Window(string name) {
            var w = Application.Current.MainWindow;
            var b = new RenderTargetBitmap((int)w.ActualWidth, (int)w.ActualHeight, 96, 96, PixelFormats.Pbgra32);
            b.Render(w);
            Save(b, name);
        }
        private static void Save(BitmapSource b, string name) {
            var e = new PngBitmapEncoder();
            e.Frames.Add(BitmapFrame.Create(b));
            using var s = File.Create(Path.Combine(Folder, name + ".png"));
            e.Save(s);
        }
    }
}
