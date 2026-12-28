// What BrightCAL may do with the equipment that is connected in NINA. It never
// connects or disconnects anything, and never touches the dome or the guider.
using NINA.Astrometry;
using NINA.Core.Enum;
using NINA.Core.Model;
using NINA.Core.Model.Equipment;
using NINA.Core.Utility;
using NINA.Equipment.Interfaces;
using NINA.Equipment.Interfaces.Mediator;
using NINA.Equipment.Model;
using System;
using System.Collections.Generic;
using System.Linq;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Threading.Tasks;

namespace BrightCal {

    internal sealed class Equipment {
        private readonly ICameraMediator camera;
        private readonly IImagingMediator imaging;
        private readonly IFocuserMediator focuser;
        private readonly IFilterWheelMediator wheel;
        private readonly IRotatorMediator rotator;
        private readonly ITelescopeMediator mount;
        private readonly Progress<ApplicationStatus> quiet = new Progress<ApplicationStatus>();
        private static Equipment me;

        public Equipment(ICameraMediator camera, IImagingMediator imaging, IFocuserMediator focuser, IFilterWheelMediator wheel, IRotatorMediator rotator, ITelescopeMediator mount) {
            (this.camera, this.imaging, this.focuser, this.wheel, this.rotator, this.mount) = (camera, imaging, focuser, wheel, rotator, mount);
            for (var i = 0; i < moves.Length; i++) moves[i] = new Move();
            me = this;
        }

        public unsafe Core.Table Table() => new Core.Table { State = &State, Run = &Run, Shoot = &Shoot };

        /// Keep NINA from using the camera while a star test runs.
        private bool blocked;
        public void Block(bool on) {
            if (on == blocked) return;
            try {
                if (on) camera.RegisterCaptureBlock(this); else camera.ReleaseCaptureBlock(this);
                blocked = on;
            } catch (Exception e) { Logger.Error(e); }
        }

        // -- moves, one at a time per device ---------------------------------
        private sealed class Move {
            public Task Task = Task.CompletedTask;
            public CancellationTokenSource Stop = new CancellationTokenSource();
            public string Error;
            public DateTime ErrorAt;
        }
        private readonly Move[] moves = new Move[5];
        private bool Moving(int kind) => !moves[kind].Task.IsCompleted;

        private void Start(int kind, Func<CancellationToken, Task> job) {
            var m = moves[kind];
            m.Stop.Cancel();
            try { m.Task.Wait(5000); } catch { }
            var stop = m.Stop = new CancellationTokenSource();
            m.Error = null;
            m.Task = Task.Run(async () => {
                try {
                    await job(stop.Token);
                } catch (OperationCanceledException) when (stop.IsCancellationRequested) {
                } catch (Exception e) {
                    Logger.Error(e);
                    (m.ErrorAt, m.Error) = (DateTime.UtcNow, e.Message);
                }
            });
        }

        // -- state -----------------------------------------------------------
        private string Read(int kind, Span<double> n) {
            static double B(bool b) => b ? 1 : 0;
            var m = moves[kind];
            // a failed move is reported for a while, then the device counts again
            if (m.Error is string err && (DateTime.UtcNow - m.ErrorAt).TotalSeconds < 4) throw new Exception(err);
            switch (kind) {
                case 0: {
                    var c = camera.GetInfo();
                    if (!c.Connected) break;
                    if (!blocked && !camera.IsFreeToCapture(this)) throw new Exception("NINA is using the camera. Stop the loop or sequence first.");
                    (n[0], n[1], n[2], n[3], n[4]) = (c.XSize, c.YSize, c.PixelSize, c.ExposureMin, c.ExposureMax);
                    // a camera with a fixed list of gains has no range to choose from
                    var range = c.CanSetGain && c.GainMax > c.GainMin && (c.Gains == null || c.Gains.Count == 0);
                    (n[5], n[6], n[7]) = range ? (c.GainMin, c.GainMax, c.Gain) : (0, 0, 0);
                    n[8] = B(c.SensorType != SensorType.Monochrome);
                    n[9] = c.BitDepth > 0 ? c.BitDepth : 16;
                    n[10] = B(c.CanSubSample);
                    return c.Name;
                }
                case 1: {
                    var i = focuser.GetInfo();
                    if (!i.Connected) break;
                    // the driver itself: NINA's own copy can be a few seconds old
                    var d = focuser.GetDevice() as IFocuser ?? throw new Exception("NINA does not give access to the focuser.");
                    (n[0], n[1], n[2], n[3]) = (d.Position, d.MaxStep, B(Moving(1) || d.IsMoving), d.StepSize);
                    return i.Name;
                }
                case 2: {
                    var i = wheel.GetInfo();
                    if (!i.Connected) break;
                    var d = wheel.GetDevice() as IFilterWheel ?? throw new Exception("NINA does not give access to the filter wheel.");
                    var f = d.Filters.ToList();
                    var p = d.Position;
                    n[0] = Moving(2) || p < 0 ? -1 : f.FindIndex(x => x.Position == p);
                    return i.Name + "\n" + string.Join("\n", f.Select(x => string.IsNullOrWhiteSpace(x.Name) ? "Filter " + (x.Position + 1) : x.Name.ReplaceLineEndings(" ")));
                }
                case 3: {
                    var i = rotator.GetInfo();
                    if (!i.Connected) break;
                    var d = rotator.GetDevice() as IRotator ?? throw new Exception("NINA does not give access to the rotator.");
                    // the mechanical angle: the other one changes when NINA syncs
                    (n[0], n[1]) = (d.MechanicalPosition, B(d.IsMoving));
                    return i.Name;
                }
                case 4: {
                    var i = mount.GetInfo();
                    if (!i.Connected) break;
                    var d = Mount();
                    var c = d.Coordinates ?? throw new Exception("The mount does not say where it points.");
                    (n[0], n[1], n[2], n[3], n[4], n[5]) = (c.RA, c.Dec, B(Moving(4) || d.Slewing), B(d.TrackingEnabled), B(d.AtPark), B(d.CanSlew));
                    (n[6], n[7], n[8]) = (d.SiderealTime, d.SiteLatitude, B(c.Epoch != Epoch.J2000));
                    return i.Name;
                }
            }
            throw new Exception("not connected in NINA");
        }
        private ITelescope Mount() => mount.GetDevice() as ITelescope ?? throw new Exception("NINA does not give access to the mount.");

        // -- commands --------------------------------------------------------
        private void Command(int kind, int cmd, double a, double b) {
            switch (cmd) {
                case 0:
                    moves[kind].Stop.Cancel();
                    if (kind == 1 && focuser.GetDevice() is IFocuser f && f.IsMoving) f.Halt();
                    if (kind == 4 && Mount().Slewing) mount.StopSlew();
                    break;
                case 1:
                    Start(1, ct => focuser.MoveFocuser((int)a, ct));
                    break;
                case 2: {
                    var w = wheel.GetDevice() as IFilterWheel ?? throw new Exception("not connected in NINA");
                    var to = w.Filters.ElementAt((int)a);
                    Start(2, ct => wheel.ChangeFilter(to, ct, quiet));
                    break;
                }
                case 3:
                case 4: {
                    var d = Mount();
                    if (d.AtPark) throw new Exception("The mount is parked. Unpark it in NINA first.");
                    if (!d.CanSlew) throw new Exception("This mount can't be pointed by software.");
                    var to = new Coordinates(Angle.ByHours(a), Angle.ByDegree(b), d.Coordinates.Epoch);
                    if (cmd == 4) {
                        // a small correction must never turn into a meridian flip
                        var (now, then) = (d.SideOfPier, PierSide.pierUnknown);
                        try { then = d.DestinationSideOfPier(to); } catch (Exception e) { Logger.Debug("BrightCAL: side of pier unknown: " + e.Message); }
                        if (now != PierSide.pierUnknown && then != PierSide.pierUnknown && now != then) throw new Exception("The star is at the meridian, and this move would flip the mount. Pick a star further east or west.");
                    }
                    Start(4, async ct => {
                        if (!d.TrackingEnabled) mount.SetTrackingEnabled(true);
                        if (!await mount.SlewToCoordinatesAsync(to, ct) && !ct.IsCancellationRequested) throw new Exception("NINA could not finish moving the mount. Its log says why.");
                    });
                    break;
                }
                case 5:
                    mount.SetTrackingEnabled(true);
                    break;
                default:
                    throw new Exception("not something this device can do");
            }
        }

        // -- pictures --------------------------------------------------------
        private async Task<(ushort[] data, int w, int h, int bits)> Picture(int x, int y, int w, int h, double exp, int gain, CancellationToken ct) {
            if (!camera.GetInfo().Connected) throw new Exception("The camera is not connected in NINA any more.");
            if (!blocked && !camera.IsFreeToCapture(this)) throw new Exception("NINA is using the camera. Stop the loop or sequence first.");
            var q = new CaptureSequence(exp, CaptureSequence.ImageTypes.SNAPSHOT, null, new BinningMode(1, 1), 1) { Gain = gain, Offset = -1 };
            if (w > 0) {
                q.EnableSubSample = true;
                q.SubSambleRectangle = new ObservableRectangle(x, y, w, h);
            }
            var d = await imaging.CaptureImage(q, ct, quiet, "");
            if (d == null) throw new Exception("NINA delivered no picture.");
            var i = await d.ToImageData(quiet, ct);
            return (i.Data.FlatArray, i.Properties.Width, i.Properties.Height, i.Properties.BitDepth);
        }

        // -- called by BrightCAL, on its own threads. No error may get out. ---
        private static unsafe void Say(delegate* unmanaged[Cdecl]<void*, byte*, nuint, void> say, void* c, string t) {
            var b = Encoding.UTF8.GetBytes(string.IsNullOrEmpty(t) ? "unknown" : t);
            fixed (byte* p = b) say(c, p, (nuint)b.Length);
        }
        private static string Why(Exception e) => (e is AggregateException a ? a.Flatten().InnerException : e).Message;

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        private static unsafe int State(int kind, double* n, delegate* unmanaged[Cdecl]<void*, byte*, nuint, void> say, void* c) {
            try {
                Say(say, c, me.Read(kind, new Span<double>(n, 16)));
                return 1;
            } catch (Exception e) { Say(say, c, Why(e)); return 0; }
        }
        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        private static unsafe int Run(int kind, int cmd, double a, double b, delegate* unmanaged[Cdecl]<void*, byte*, nuint, void> say, void* c) {
            try {
                me.Command(kind, cmd, a, b);
                return 1;
            } catch (Exception e) { Logger.Error(e); Say(say, c, Why(e)); return 0; }
        }
        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        private static unsafe int Shoot(int x, int y, int w, int h, double exp, int gain, byte* cancel, delegate* unmanaged[Cdecl]<void*, ushort*, uint, uint, uint, void> take, delegate* unmanaged[Cdecl]<void*, byte*, nuint, void> say, void* c) {
            using var stop = new CancellationTokenSource();
            try {
                var t = Task.Run(() => me.Picture(x, y, w, h, exp, gain, stop.Token));
                // `cancel` lives as long as this call
                while (!t.IsCompleted) {
                    if (*(bool*)cancel && !stop.IsCancellationRequested) stop.Cancel();
                    try { t.Wait(20); } catch (AggregateException) { }
                }
                var (data, iw, ih, bits) = t.GetAwaiter().GetResult();
                if (data.Length < iw * ih) throw new Exception("NINA delivered an incomplete picture.");
                fixed (ushort* p = data) take(c, p, (uint)iw, (uint)ih, (1u << Math.Clamp(bits, 8, 16)) - 1);
                return 1;
            } catch (OperationCanceledException) {
                Say(say, c, "NINA stopped the exposure.");
                return 0;
            } catch (Exception e) {
                // BrightCAL tries again: once in the log is enough
                if (Why(e) != lastWhy) Logger.Error(e);
                Say(say, c, lastWhy = Why(e));
                return 0;
            }
        }
        private static string lastWhy;
    }
}
