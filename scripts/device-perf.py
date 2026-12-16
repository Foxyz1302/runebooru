#!/usr/bin/env python3
"""Automated on-device frame-time harness (Adreno 710, fixture mode).

Drives the app with adb input gestures grouped by surface (grid ->
detail -> sheet -> settings, one app launch per group), records a
Perfetto trace per scenario, and reports present-interval statistics:
QueuePresentKHR slices on the app's present thread (submit cadence)
cross-checked against SurfaceFlinger's `present` slices (display
cadence) — divergence between the two counts dropped/coalesced frames.

Every scenario records an idle lead-in (clocks settle to idle), then
gestures; analysis windows are derived from script-side marks (device
monotonic clock):
  ramp    first 300 ms after the gesture starts (idle -> active)
  steady  1 s after gesture start through gesture end (holds/flings span)
  settle  1.2 s after gesture end (spring/settle landing)

Usage:
  /tmp/opencode/perf-venv/bin/python scripts/device-perf.py [--only a,b]
      [--idle 3] [--json out.json] [--keep-traces DIR]

Requires: adb device with the app installed, perfetto trace_processor
python package (`pip install perfetto` in a venv). Fixture mode only.
Blind coordinates tuned for 1220x2712 (scaled by wm size); watch the
first run and correct constants if a tap lands wrong.
"""

import argparse
import json
import os
import statistics
import subprocess
import sys
import time

PKG = "dev.foxyz.leafbooru.rune"
ACT = f"{PKG}/.LeafbooruActivity"
MS = 1_000_000


def adb(serial, *args, timeout=120):
    cmd = ["adb"]
    if serial:
        cmd += ["-s", serial]
    cmd += list(args)
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    return r.stdout.strip(), r.stderr.strip(), r.returncode


def pick_serial(want):
    out, _, _ = adb(None, "devices")
    devs = []
    for line in out.splitlines()[1:]:
        parts = line.split()
        if len(parts) >= 2 and parts[1] == "device":
            devs.append(parts[0])
    if want:
        return want
    if not devs:
        raise SystemExit("no adb device found (wake the phone, check wireless debugging)")
    return devs[0]


class Driver:
    def __init__(self, serial, idle_s):
        self.s = serial
        self.idle_s = idle_s
        out, _, _ = adb(serial, "shell", "wm", "size")
        self.w, self.h = 1220, 2712
        for tok in out.replace("Physical size:", "").split():
            if "x" in tok:
                try:
                    self.w, self.h = (int(v) for v in tok.split("x"))
                except ValueError:
                    pass
        self.marks = {}

    def x(self, frac):
        return int(self.w * frac)

    def y(self, frac):
        return int(self.h * frac)

    def uptime_ns(self):
        out, _, _ = adb(self.s, "shell", "cat", "/proc/uptime")
        return int(float(out.split()[0]) * 1e9)

    def mark(self, label):
        self.marks[label] = self.uptime_ns()

    def shell(self, *args):
        adb(self.s, "shell", *args)

    def swipe(self, x1, y1, x2, y2, ms):
        self.shell("input", "swipe", str(x1), str(y1), str(x2), str(y2), str(ms))

    def tap(self, x, y):
        self.shell("input", "tap", str(x), str(y))

    def key(self, code):
        self.shell("input", "keyevent", str(code))

    def launch(self, fixtures=None, open_index=None, sheet=False, settings=False, state_log=False, source=None, search=None, frost=None, background=None, dup_chips=None):
        if fixtures is None:
            fixtures = getattr(self, "fixtures", True)
        if frost is None:
            frost = getattr(self, "frost_override", None)
        if background is None:
            background = getattr(self, "background_override", None)
        if dup_chips is None:
            dup_chips = getattr(self, "dup_chips_enabled", False)
        # Real launches always carry a safe-rating search (content
        # safety for screenshots/traces): rating:s on Sankaku,
        # rating:g on Gelbooru.
        if not fixtures:
            if source is None:
                source = getattr(self, "source_default", None) or "gelbooru"
            if search is None:
                search = "rating:g" if source == "gelbooru" else "rating:s"
        self.shell("input", "keyevent", "224")  # WAKEUP
        self.shell("am", "force-stop", PKG)
        args = ["am", "start", "-n", ACT]
        if fixtures:
            args += ["--ez", "fixtures", "true"]
        if open_index is not None:
            args += ["--ei", "open", str(open_index)]
        if sheet:
            args += ["--ez", "sheet", "true"]
        if settings:
            args += ["--ez", "settings", "true"]
        if state_log:
            args += ["--ez", "state_log", "true"]
        if frost is not None:
            args += ["--ez", "frosted_glass", "true" if frost else "false"]
        if background is not None:
            args += ["--ez", "detail_background", "true" if background else "false"]
        if dup_chips:
            args += ["--ez", "dup_chips", "true"]
        if source:
            args += ["--es", "source", source]
        if search:
            args += ["--es", "search", search]
        self.shell(*args)
        time.sleep(4)

    def screencap(self):
        r = subprocess.run(
            ["adb", "-s", self.s, "exec-out", "screencap", "-p"],
            capture_output=True, timeout=60,
        )
        return r.stdout

    def screencap_hash(self):
        import hashlib

        return hashlib.md5(self.screencap()).hexdigest()

    def region_diff(self, a_png, b_png, box):
        try:
            from PIL import Image
            import io

            def crop(png):
                im = Image.open(io.BytesIO(png)).convert("RGB")
                w, h = im.size
                return im.crop((int(w * box[0]), int(h * box[1]), int(w * box[2]), int(h * box[3])))

            a, b = crop(a_png), crop(b_png)
            pa, pb = list(a.getdata()), list(b.getdata())
            diff = sum(1 for x, y in zip(pa, pb) if abs(x[0] - y[0]) + abs(x[1] - y[1]) + abs(x[2] - y[2]) > 24)
            return diff / max(1, len(pa))
        except Exception:
            return None

    def open_sheet(self):
        # Verified by panel-region diff (bottom 45%, above the chrome
        # bar): a chrome toggle alone leaves this crop unchanged, the
        # sheet panel covering it changes most of it.
        before = self.screencap()
        for fy in (0.978, 0.965, 0.99):
            self.tap(self.x(0.93), self.y(fy))
            time.sleep(1.2)
            ratio = self.region_diff(before, self.screencap(), (0.05, 0.55, 0.95, 0.90))
            if ratio is not None and ratio > 0.05:
                return True
        print("  WARNING: sheet open not verified after taps", flush=True)
        return False

    def sheet_is_scrollable(self):
        # Content scrolled iff the settled sheet-content crop after an
        # up-drag differs from the just-opened crop (a fit-content sheet
        # springs back to the identical frame).
        opened = self.screencap()
        self.swipe(self.x(0.5), self.y(0.78), self.x(0.5), self.y(0.45), 1600)
        time.sleep(1.2)
        ratio = self.region_diff(opened, self.screencap(), (0.06, 0.42, 0.94, 0.94))
        print(f"  scrollability diff={ratio}", flush=True)
        return ratio is not None and ratio > 0.02

    def center_diff_ratio(self, before_png, after_png):
        try:
            from PIL import Image
            import io

            def center(png):
                im = Image.open(io.BytesIO(png)).convert("RGB")
                w, h = im.size
                return im.crop((int(w * 0.3), int(h * 0.3), int(w * 0.7), int(h * 0.7)))

            a, b = center(before_png), center(after_png)
            pa, pb = list(a.getdata()), list(b.getdata())
            diff = sum(1 for x, y in zip(pa, pb) if abs(x[0] - y[0]) + abs(x[1] - y[1]) + abs(x[2] - y[2]) > 24)
            return diff / max(1, len(pa))  # noqa: B905
        except Exception:
            return None

    def idle(self, secs=None):
        time.sleep(self.idle_s if secs is None else secs)

    # -- shared gesture shapes --
    def grid_fling_up(self):
        self.swipe(self.x(0.5), self.y(0.70), self.x(0.5), self.y(0.30), 100)

    def grid_fling_down(self):
        self.swipe(self.x(0.5), self.y(0.30), self.x(0.5), self.y(0.70), 100)

    def detail_swipe_next(self):
        self.swipe(self.x(0.78), self.y(0.5), self.x(0.22), self.y(0.5), 110)

    def sheet_fling_up(self):
        self.swipe(self.x(0.5), self.y(0.78), self.x(0.5), self.y(0.42), 100)


def record(serial, duration_s, name):
    path = f"/data/misc/perfetto-traces/dp-{name}.pftrace"
    adb(serial, "shell", "rm", "-f", path)
    adb(
        serial,
        "shell",
        f"nohup perfetto -t {duration_s}s -o {path} gfx view surfaceflinger input >/dev/null 2>&1 &",
    )
    return path


def wait_trace_stable(serial, device_path, max_extra=30):
    # Perfetto finalizes (flushes + indexes) after its duration ends;
    # pulling mid-finalize yields a truncated trace with no slices.
    # Wait until the device file size stops changing.
    last = None
    for _ in range(max_extra // 2):
        out, _, _ = adb(serial, "shell", "stat", "-c%s", device_path)
        try:
            size = int(out.split()[0])
        except Exception:
            size = None
        if size is not None and size == last and size > 0:
            return
        last = size
        time.sleep(2)


def pull(serial, device_path, keep_dir, name):
    local = (
        os.path.join(keep_dir, f"{name}.pftrace")
        if keep_dir
        else f"/tmp/opencode/dp-{name}.pftrace"
    )
    os.makedirs(os.path.dirname(local), exist_ok=True)
    adb(serial, "pull", device_path, local)
    adb(serial, "shell", "rm", "-f", device_path)
    return local


def analyze(trace_path, windows, pid=None):
    from perfetto.trace_processor import TraceProcessor

    tp = TraceProcessor(trace=trace_path)

    def slices_ts(query):
        return [row.ts for row in tp.query(query)]

    # Process names are intermittently absent without the sched ftrace
    # category (name=None rows), so match the pid captured at record
    # start as well as the name.
    pid_clause = f" OR pr.pid={pid}" if pid else ""
    submits = slices_ts(
        "SELECT s.ts AS ts FROM slice s JOIN thread_track tt ON s.track_id=tt.id "
        "JOIN thread th ON tt.utid=th.utid JOIN process pr ON th.upid=pr.upid "
        f"WHERE s.name='QueuePresentKHR' AND (pr.name='dev.foxyz.leafbooru.rune'{pid_clause}) "
        "ORDER BY s.ts"
    )
    display = slices_ts(
        "SELECT s.ts AS ts FROM slice s WHERE s.name='present' ORDER BY s.ts"
    )

    def stats(ts_list, t0, t1):
        seg = [t for t in ts_list if t0 <= t <= t1]
        iv = [(b - a) / 1e6 for a, b in zip(seg, seg[1:])]
        iv = [x for x in iv if x < 1000]
        if len(iv) < 3:
            return {"frames": len(seg), "note": "too few frames"}
        srt = sorted(iv)

        def pct(p):
            return round(srt[min(len(srt) - 1, int(p * len(srt)))], 2)

        dur_s = (t1 - t0) / 1e9
        return {
            "frames": len(seg),
            "hz": round(len(seg) / dur_s, 1) if dur_s > 0 else None,
            "p50_ms": pct(0.5),
            "p95_ms": pct(0.95),
            "max_ms": round(srt[-1], 2),
            "over_12ms_pct": round(100 * sum(1 for x in iv if x > 12) / len(iv), 1),
        }

    out = {}
    for label, t0, t1 in windows:
        out[label] = {
            "submit": stats(submits, t0, t1),
            "display": stats(display, t0, t1),
        }
    try:
        tp.close()
    except Exception:
        pass
    return out


def windows_for(marks):
    t0 = marks["gesture_start"]
    t1 = marks["gesture_end"]
    return [
        ("ramp_0_300ms", t0, t0 + 300 * MS),
        ("steady", t0 + 1000 * MS, t1),
        ("settle_after_release", t1, t1 + 1200 * MS),
    ]


def gesture_windows(d, prefix):
    t0 = d.marks[f"{prefix}_start"]
    t1 = d.marks[f"{prefix}_end"]
    return [
        (f"{prefix}_ramp", t0, t0 + 300 * MS),
        (f"{prefix}_active", t0, t1),
        (f"{prefix}_settle", t1, t1 + 800 * MS),
    ]


# --- scenario steps -------------------------------------------------------
# Each step: (name, record_duration_s, setup_or_None, run_fn).
# setup runs BEFORE recording (navigation between groups); run_fn does
# idle + gestures + marks. Steps run in list order in one app session
# per group (launch only in the first setup of each group).

def step_grid_slow_drag(d):
    d.idle()
    d.mark("gesture_start")
    d.swipe(d.x(0.5), d.y(0.70), d.x(0.5), d.y(0.32), 2600)
    d.swipe(d.x(0.5), d.y(0.32), d.x(0.5), d.y(0.70), 2600)
    d.mark("gesture_end")


def step_grid_fling_up(d):
    d.idle()
    wins = []
    for i in range(3):
        d.mark(f"g{i}_start")
        d.grid_fling_up()
        d.mark(f"g{i}_end")
        wins += gesture_windows(d, f"g{i}")
        if i < 2:
            time.sleep(0.7)
    return wins


def step_grid_fling_down(d):
    d.idle()
    wins = []
    for i in range(3):
        d.mark(f"g{i}_start")
        d.grid_fling_down()
        d.mark(f"g{i}_end")
        wins += gesture_windows(d, f"g{i}")
        if i < 2:
            time.sleep(0.7)
    return wins


def step_detail_open(d):
    d.idle()
    d.mark("gesture_start")
    d.tap(d.x(0.25), d.y(0.24))
    time.sleep(2.0)
    d.mark("gesture_end")


def step_detail_idle_swipe(d):
    d.idle(6)
    d.mark("gesture_start")
    d.detail_swipe_next()
    d.mark("gesture_end")
    time.sleep(1.2)


def step_detail_swipe_fast(d):
    d.idle()
    wins = []
    for i in range(2):
        d.mark(f"g{i}_start")
        d.detail_swipe_next()
        d.mark(f"g{i}_end")
        wins += gesture_windows(d, f"g{i}")
        if i == 0:
            time.sleep(0.8)
    return wins


def step_detail_swipe_slow(d):
    d.idle()
    d.mark("gesture_start")
    d.swipe(d.x(0.72), d.y(0.5), d.x(0.30), d.y(0.5), 2000)
    time.sleep(0.4)
    d.swipe(d.x(0.30), d.y(0.5), d.x(0.72), d.y(0.5), 2000)
    d.mark("gesture_end")


def step_detail_dismiss_partial(d):
    d.idle()
    d.mark("gesture_start")
    d.swipe(d.x(0.5), d.y(0.62), d.x(0.5), d.y(0.40), 1400)
    time.sleep(1.0)
    d.mark("gesture_end")


def step_detail_double_tap_zoom(d):
    d.idle()
    d.mark("gesture_start")
    before = d.screencap()
    d.tap(d.x(0.5), d.y(0.5))
    time.sleep(0.25)
    d.tap(d.x(0.5), d.y(0.5))
    time.sleep(1.2)
    ratio = d.center_diff_ratio(before, d.screencap())
    print(f"  double-tap center diff ratio={ratio}", flush=True)
    if ratio is not None and ratio < 0.02:
        print("  WARNING: double-tap may not have zoomed (retrying pair)", flush=True)
        d.tap(d.x(0.5), d.y(0.5))
        time.sleep(0.35)
        d.tap(d.x(0.5), d.y(0.5))
        time.sleep(1.2)
    d.tap(d.x(0.5), d.y(0.5))
    time.sleep(0.25)
    d.tap(d.x(0.5), d.y(0.5))
    time.sleep(0.8)
    d.mark("gesture_end")


def step_detail_drag_leftright_hold(d):
    d.idle()
    d.mark("gesture_start")
    d.swipe(d.x(0.72), d.y(0.5), d.x(0.30), d.y(0.5), 2400)
    time.sleep(0.8)
    d.swipe(d.x(0.30), d.y(0.5), d.x(0.72), d.y(0.5), 2400)
    d.mark("gesture_end")


def step_detail_drag_updown_slow(d):
    d.idle()
    d.mark("gesture_start")
    d.swipe(d.x(0.5), d.y(0.55), d.x(0.5), d.y(0.45), 1600)
    time.sleep(0.6)
    d.mark("gesture_end")


def step_detail_drag_updown_fast(d):
    d.idle()
    d.mark("gesture_start")
    d.swipe(d.x(0.5), d.y(0.55), d.x(0.5), d.y(0.45), 300)
    time.sleep(0.6)
    d.mark("gesture_end")


def step_sheet_open(d):
    # Cold hook launch as the recorded transition (blind pill taps kept
    # missing depending on chrome visibility state).
    d.idle()
    d.mark("gesture_start")
    d.launch(open_index=0, sheet=True)
    d.mark("gesture_end")


def step_sheet_scroll_slow(d):
    d.idle()
    d.mark("gesture_start")
    d.swipe(d.x(0.5), d.y(0.78), d.x(0.5), d.y(0.45), 2400)
    d.swipe(d.x(0.5), d.y(0.45), d.x(0.5), d.y(0.78), 2400)
    d.mark("gesture_end")


def step_sheet_scroll_fling(d):
    d.idle()
    d.mark("gesture_start")
    for _ in range(2):
        d.sheet_fling_up()
        time.sleep(0.7)
    d.mark("gesture_end")


def step_sheet_overscroll(d):
    d.idle()
    d.mark("gesture_start")
    d.swipe(d.x(0.5), d.y(0.42), d.x(0.5), d.y(0.85), 2000)
    time.sleep(0.8)
    d.mark("gesture_end")


def step_sheet_close(d):
    d.idle()
    d.mark("gesture_start")
    d.tap(d.x(0.5), d.y(0.15))  # scrim above the sheet
    time.sleep(1.5)
    d.mark("gesture_end")


def step_detail_dismiss_complete(d):
    d.idle()
    d.mark("gesture_start")
    d.swipe(d.x(0.5), d.y(0.68), d.x(0.5), d.y(0.22), 160)
    time.sleep(1.5)
    d.mark("gesture_end")


def step_settings_open(d):
    # Cold hook launch as the recorded transition (see sheet_open).
    d.idle()
    d.mark("gesture_start")
    d.launch(settings=True)
    d.mark("gesture_end")


def step_settings_scroll(d):
    d.idle()
    d.mark("gesture_start")
    d.swipe(d.x(0.5), d.y(0.78), d.x(0.5), d.y(0.45), 2400)
    d.swipe(d.x(0.5), d.y(0.45), d.x(0.5), d.y(0.78), 2400)
    d.mark("gesture_end")


def setup_launch(d):
    d.launch()


def setup_detail_open_context(d):
    # From grid: scroll back to top (unrecorded); detail_open step taps.
    for _ in range(3):
        d.grid_fling_down()
        time.sleep(0.7)


def launch_open0(d):
    d.launch(open_index=0)


def launch_open0_sheet(d):
    if getattr(d, "fixtures", True):
        d.launch(open_index=0, sheet=True)
        return
    # Real profile: hunt for a scrollable (tag-rich) post via hook
    # launches, verified by settled-frame region diff.
    for idx in range(4):
        d.launch(open_index=idx, sheet=True)
        if d.sheet_is_scrollable():
            print(f"  sheet post index={idx} scrollable", flush=True)
            return
        print(f"  sheet post index={idx} not scrollable, next", flush=True)


def launch_open0_sheet_scrolled(d):
    launch_open0_sheet(d)
    d.sheet_fling_up()
    time.sleep(1.2)


def launch_settings(d):
    d.launch(settings=True)


# (name, record_seconds, setup_or_None, run_fn)
STEPS = [
    ("grid_slow_drag", 11, setup_launch, step_grid_slow_drag),
    ("grid_fling_up", 9, None, step_grid_fling_up),
    ("grid_fling_down", 9, None, step_grid_fling_down),
    ("detail_open", 9, setup_detail_open_context, step_detail_open),
    ("detail_idle_swipe", 12, None, step_detail_idle_swipe),
    ("detail_swipe_fast", 10, None, step_detail_swipe_fast),
    ("detail_swipe_slow", 11, None, step_detail_swipe_slow),
    ("detail_dismiss_partial", 10, None, step_detail_dismiss_partial),
    ("detail_double_tap_zoom", 11, None, step_detail_double_tap_zoom),
    ("detail_drag_leftright_hold", 12, None, step_detail_drag_leftright_hold),
    ("detail_drag_updown_slow", 9, None, step_detail_drag_updown_slow),
    ("detail_drag_updown_fast", 9, None, step_detail_drag_updown_fast),
    ("sheet_open", 9, None, step_sheet_open),
    ("sheet_scroll_slow", 11, launch_open0_sheet, step_sheet_scroll_slow),
    ("sheet_scroll_fling", 9, launch_open0_sheet, step_sheet_scroll_fling),
    ("sheet_overscroll", 11, launch_open0_sheet_scrolled, step_sheet_overscroll),
    ("sheet_close", 9, launch_open0_sheet, step_sheet_close),
    ("detail_dismiss_complete", 9, launch_open0, step_detail_dismiss_complete),
    ("settings_open", 9, None, step_settings_open),
    ("settings_scroll", 11, launch_settings, step_settings_scroll),
]


def freeform(serial, args):
    import bisect
    import re
    from datetime import datetime, timedelta, timezone

    d = Driver(serial, args.idle)
    d.source_default = args.source
    d.frost_override = (args.frost == "on") if args.frost else None
    d.background_override = (args.background == "on") if args.background else None
    d.dup_chips_enabled = args.dup_chips
    d.launch(fixtures=args.fixtures, state_log=True)
    pid_out, _, _ = adb(serial, "shell", "pidof", PKG)
    pid = int(pid_out.split()[0]) if pid_out.split() else None

    def clock_pair():
        out, _, _ = adb(serial, "shell", "cat /proc/uptime; date +%s%3N; date +%z")
        lines = out.splitlines()
        mono_ms = int(float(lines[0].split()[0]) * 1000)
        wall_ms = int(lines[1].split()[0])
        tz = lines[2].split()[0]
        sign = 1 if tz[0] == "+" else -1
        offset = timedelta(hours=int(tz[1:3]), minutes=int(tz[3:5])) * sign
        return mono_ms, wall_ms, offset

    mono0, wall0, tzoff = clock_pair()
    adb(serial, "logcat", "-c")
    log_path = "/tmp/opencode/dp-freeform.log"
    log_f = open(log_path, "w")
    logcat = subprocess.Popen(
        ["adb", "-s", serial, "logcat", "-v", "time", "Rune:I", "*:S"],
        stdout=log_f, stderr=subprocess.DEVNULL,
    )
    # Segmented recording: Perfetto's ring buffer caps ~32 MiB, so a
    # single long recording overwrites its own start (45s+ at these
    # categories). Record in <=30s chunks and merge submits after.
    traces = []
    remaining = args.seconds
    idx = 0
    while remaining > 0:
        dur = min(30, remaining)
        device_path = record(serial, dur, f"freeform{idx}")
        if idx == 0:
            year = int(adb(serial, "shell", "date +%Y")[0].strip())
            print(f"GO: freeform recording for {args.seconds}s — act freely now.", flush=True)
        time.sleep(dur + 0.5)
        # Pull BEFORE launching the next chunk: starting a new perfetto
        # session while the previous one is still finalizing aborts its
        # file write (zero-submit traces, observed 2026-12-13).
        wait_trace_stable(serial, device_path)
        traces.append(pull(serial, device_path, args.keep_traces, f"freeform{idx}"))
        remaining -= dur
        idx += 1
    mono1, wall1, _ = clock_pair()
    logcat.terminate()
    try:
        logcat.wait(timeout=10)
    except Exception:
        logcat.kill()
    log_f.close()

    # wall->monotonic offset, interpolated between the bracketing pairs.
    def wall_to_mono(wall_ms):
        span_wall = max(1, wall1 - wall0)
        frac = min(1.0, max(0.0, (wall_ms - wall0) / span_wall))
        off0 = wall0 - mono0
        off1 = wall1 - mono1
        return wall_ms - (off0 + (off1 - off0) * frac)

    from perfetto.trace_processor import TraceProcessor

    submits = []
    pid_clause = f" OR pr.pid={pid}" if pid else ""
    for trace in traces:
        tp = TraceProcessor(trace=trace)
        submits += [row.ts for row in tp.query(
            "SELECT s.ts AS ts FROM slice s JOIN thread_track tt ON s.track_id=tt.id "
            "JOIN thread th ON tt.utid=th.utid JOIN process pr ON th.upid=pr.upid "
            f"WHERE s.name='QueuePresentKHR' AND (pr.name='dev.foxyz.leafbooru.rune'{pid_clause}) ORDER BY s.ts")]
        try:
            tp.close()
        except Exception:
            pass
        if not args.keep_traces:
            try:
                os.remove(trace)
            except OSError:
                pass
    submits.sort()

    pat = re.compile(
        r"STATE t=(\d+) page=([\d.\-]+) phase=(\w+) zoom=([\d.]+) "
        r"dismiss=(\w+)/([\d.\-]+) sheet=(\d) sheet_off=([\d.\-]+) settings=(\d)"
    )
    lpat = re.compile(r"^(\d\d)-(\d\d) (\d\d):(\d\d):(\d\d)\.(\d+)")
    states = []
    with open(log_path, errors="replace") as f:
        for line in f:
            m = pat.search(line)
            if not m:
                continue
            lm = lpat.search(line)
            if not lm:
                continue
            mo, dy, hh, mm, ss, ms = (int(x) for x in lm.groups())
            dt = datetime(year, mo, dy, hh, mm, ss, ms * 1000, tzinfo=timezone(tzoff))
            mono_ms = wall_to_mono(int(dt.timestamp() * 1000))
            states.append({
                "t_ms": mono_ms, "page": float(m.group(2)),
                "phase": m.group(3), "zoom": float(m.group(4)),
                "dismiss": m.group(5), "sheet": m.group(7) == "1",
                "sheet_off": float(m.group(8)), "settings": m.group(9) == "1",
            })
    states.sort(key=lambda s: s["t_ms"])
    print(f"state samples: {len(states)}  submits: {len(submits)}", flush=True)
    ts_list = [s["t_ms"] for s in states]

    def group_of(t_ms):
        i = bisect.bisect_right(ts_list, t_ms) - 1
        if i < 0:
            return ("pre-state",)
        s = states[i]
        return (s["phase"], "sheet" if s["sheet"] else "nosheet",
                "zoomed" if s["zoom"] > 1.01 else "unzoomed",
                "dismiss" if s["dismiss"] != "Idle" else "nodismiss",
                "settings" if s["settings"] else "nosettings")

    groups = {}
    for a, b in zip(submits, submits[1:]):
        iv = (b - a) / 1e6
        if iv >= 1000:
            continue
        groups.setdefault(group_of(a / 1e6), []).append(iv)
    results = {"freeform_groups": {}, "segments": states}
    for key in sorted(groups, key=lambda k: -len(groups[k])):
        iv = groups[key]
        if len(iv) < 10:
            continue
        srt = sorted(iv)
        label = "/".join(key)
        results["freeform_groups"][label] = {
            "n": len(iv),
            "p50_ms": round(srt[len(srt) // 2], 2),
            "p95_ms": round(srt[min(len(srt) - 1, int(0.95 * len(srt)))], 2),
            "max_ms": round(srt[-1], 2),
        }
        g = results["freeform_groups"][label]
        print(f"  {label:55s} n={g['n']:5d} p50={g['p50_ms']} p95={g['p95_ms']} max={g['max_ms']}", flush=True)
    if args.json:
        with open(args.json, "w") as f:
            json.dump(results, f, indent=1)
        print(f"wrote {args.json}", flush=True)
    return 0

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", default="", help="comma-separated step names (default: all, in order)")
    ap.add_argument("--idle", type=float, default=2.0, help="idle lead-in seconds before each gesture")
    ap.add_argument("--serial", default="")
    ap.add_argument("--json", default="", help="write results JSON to this path (incremental)")
    ap.add_argument("--keep-traces", default="", help="directory to keep .pftrace files in")
    ap.add_argument("--freeform", action="store_true", help="record trace+state log while the user acts freely")
    ap.add_argument("--seconds", type=int, default=60, help="freeform recording window seconds")
    ap.add_argument("--fixtures", action="store_true", help="freeform in fixture mode (default: real profile)")
    ap.add_argument("--real", action="store_true", help="scripted suite on the real profile instead of fixtures")
    ap.add_argument("--source", default="gelbooru", choices=["gelbooru", "sankaku"], help="real profile source for --real/--freeform (safe-rating search follows)")
    ap.add_argument("--frost", choices=["on", "off"], default="", help="session frosted-glass override for launches")
    ap.add_argument("--background", choices=["on", "off"], default="", help="session detail-background override for launches")
    ap.add_argument("--dup-chips", action="store_true", help="diagnostic: mount tag chips twice (instance-count probe)")
    args = ap.parse_args()

    serial = pick_serial(args.serial)
    if args.freeform:
        return freeform(serial, args)
    wanted = [s for s in args.only.split(",") if s]
    steps = [st for st in STEPS if not wanted or st[0] in wanted]
    if wanted:
        # --only runs start from a fresh launch so navigation state is sane.
        steps = [(n, dur, setup_launch if i == 0 else setup, run) for i, (n, dur, setup, run) in enumerate(steps)]
        if steps:
            first = steps[0][0]
            prelude = None
            if first.startswith("sheet_"):
                if first == "sheet_open":
                    prelude = launch_open0
                elif first == "sheet_overscroll":
                    prelude = launch_open0_sheet_scrolled
                else:
                    prelude = launch_open0_sheet
            elif first.startswith("detail_") and first != "detail_open":
                prelude = launch_open0
            elif first == "settings_scroll":
                prelude = launch_settings
            if prelude is not None:
                steps[0] = (steps[0][0], steps[0][1], prelude, steps[0][3])

    results = {}
    for name, dur_s, setup, run_fn in steps:
        print(f"=== {name} ===", flush=True)
        d = Driver(serial, args.idle)
        d.fixtures = not args.real
        d.source_default = args.source
        d.frost_override = (args.frost == "on") if args.frost else None
        d.background_override = (args.background == "on") if args.background else None
        d.dup_chips_enabled = args.dup_chips
        if setup:
            setup(d)
        d.marks = {}
        pid_out, _, _ = adb(serial, "shell", "pidof", PKG)
        pid = int(pid_out.split()[0]) if pid_out.split() else None
        device_path = record(serial, dur_s, name)
        t_record_start = time.time()
        custom_wins = None
        try:
            custom_wins = run_fn(d)
        except Exception as e:
            print(f"  gesture error: {e}", flush=True)
        elapsed = time.time() - t_record_start
        if elapsed < dur_s:
            time.sleep(dur_s - elapsed + 0.5)
        trace = pull(serial, device_path, args.keep_traces, name)
        try:
            res = analyze(trace, custom_wins or windows_for(d.marks), pid=pid)
        except Exception as e:
            res = {"error": str(e)[:300]}
        results[name] = res
        for label, w in res.items():
            if "error" in w:
                print(f"  {label}: ERROR {w['error']}", flush=True)
                continue
            s = w.get("submit", {})
            disp = w.get("display", {})
            print(
                f"  {label:22s} submit p50={s.get('p50_ms')} p95={s.get('p95_ms')} max={s.get('max_ms')} "
                f"hz={s.get('hz')} | display p50={disp.get('p50_ms')} hz={disp.get('hz')} frames={disp.get('frames')}",
                flush=True,
            )
        if args.json:
            with open(args.json, "w") as f:
                json.dump(results, f, indent=1)
        if not args.keep_traces:
            try:
                os.remove(trace)
            except OSError:
                pass

    if args.json:
        print(f"wrote {args.json}")


if __name__ == "__main__":
    main()
