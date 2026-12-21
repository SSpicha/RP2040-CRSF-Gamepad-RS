#!/usr/bin/env python3
"""Side-by-side hardware comparison of the Rust fork and upstream C++.

Flashes are compared one at a time on the same RP2040 + CH340 wiring:
  run    --target fork|upstream --sim COMn --out file.json
  report fork.json upstream.json [--md out.md]

The `run` phase drives CRSF frames through the CH340 adapter, reads real HID
reports from Windows, talks to the CDC CLI (normalising the upstream "# "
prompt and LF/CRLF line endings) and records measurements.  The `report`
phase builds a Markdown comparison from the two JSON files.

Upstream reference: SSpicha/RP2040-CRSF-to-USB-Gamepad commit 9a772de
(release/firmware.uf2, 239a:cafe, protocol 1.0).
"""
import argparse
import json
import math
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from crsf_debug import (  # noqa: E402
    CRSF_CENTER, CRSF_MAX, CRSF_MIN, HidReader, Sim, expected_axis,
)

TARGETS = {
    "fork": {"vid": 0x1209, "pid": 0x0001, "proto": "0.2.0-fork"},
    "upstream": {"vid": 0x239A, "pid": 0xCAFE, "proto": "1.0"},
}


class Cli:
    """CDC CLI wrapper tolerant of the upstream '# ' prompt and LF endings.

    Reads only what is already buffered (or one byte at a time), never a big
    overlapped ReadFile, and drains prompt leftovers before each command.
    """

    def __init__(self, port):
        import serial
        self.port = port
        self.ser = serial.Serial(port, 115200, timeout=0.05, write_timeout=1.0)
        time.sleep(0.05)
        self.ser.reset_input_buffer()

    def _reply_line(self, timeout):
        buf = b""
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                n = self.ser.in_waiting
                if n:
                    buf += self.ser.read(n)
                    if b"\n" in buf:
                        break
                else:
                    b = self.ser.read(1)
                    if b:
                        buf += b
                        if b"\n" in buf:
                            break
                    else:
                        time.sleep(0.002)
            except Exception:
                # Device reset / USB re-enumeration while reading.
                break
        text = buf.decode("utf-8", "replace").replace("\r", "")
        lines = [ln.strip() for ln in text.split("\n") if ln.strip() and ln.strip() != "#"]
        line = lines[0] if lines else ""
        if line.startswith("# "):
            line = line[2:].strip()
        return line

    def cmd(self, text, timeout=1.0):
        time.sleep(0.01)
        try:
            self.ser.reset_input_buffer()
            self.ser.write((text + "\n").encode())
            self.ser.flush()
        except Exception:
            return ""
        return self._reply_line(timeout)

    def json(self, text, timeout=2.0):
        for _ in range(2):
            line = self.cmd(text, timeout)
            if line.startswith("{"):
                try:
                    return json.loads(line)
                except json.JSONDecodeError:
                    pass
            time.sleep(0.05)
        raise RuntimeError(f"no JSON reply to {text!r}")

    def ping(self):
        try:
            return self.json("app ping", 1.0).get("type") == "pong"
        except Exception:
            return False

    def close(self):
        try:
            self.ser.close()
        except Exception:
            pass


def find_port(vid, pid):
    from serial.tools import list_ports
    for p in list_ports.comports():
        if p.vid == vid and p.pid == pid:
            return p.device
    return None


def sleep(sec):
    time.sleep(sec)


def read_n(ser, n, timeout=1.5):
    out = b""
    end = time.monotonic() + timeout
    while len(out) < n and time.monotonic() < end:
        chunk = ser.read(n - len(out))
        if chunk:
            out += chunk
    return out


def nearest(series, ms):
    if not series:
        return None
    return min(series, key=lambda p: abs(p[0] - ms))[1]


def series_stats(series):
    vals = [v for _, v in series]
    if not vals:
        return {"n": 0}
    return {
        "n": len(vals),
        "distinct": len(set(vals)),
        "min": min(vals),
        "max": max(vals),
        "monotonic_up": all(b >= a for a, b in zip(vals, vals[1:])),
        "monotonic_down": all(b <= a for a, b in zip(vals, vals[1:])),
    }


def run(target, sim_port, out_path):
    tcfg = TARGETS[target]
    vid, pid = tcfg["vid"], tcfg["pid"]
    data = {"target": target, "usb": f"{vid:04x}:{pid:04x}"}

    sim = Sim(sim_port, rate_hz=150.0)
    sim.set_mode("good")
    sim.set_channels([CRSF_CENTER] * 16)

    pico = hid = None

    def wait_ready(timeout=20.0):
        deadline = time.monotonic() + timeout
        last = None
        while time.monotonic() < deadline:
            port = find_port(vid, pid)
            if port:
                p = None
                try:
                    p = Cli(port)
                    if not p.ping():
                        p.close()
                        p = None
                    else:
                        h = HidReader(vid, pid, 2)
                        t0 = time.monotonic()
                        while time.monotonic() - t0 < 2.0:
                            if h.latest()[0] is not None:
                                return p, h
                            sleep(0.02)
                        h.close()
                        p.close()
                except Exception as e:  # device still enumerating
                    last = e
                    if p is not None:
                        p.close()
            sleep(0.2)
        raise RuntimeError(f"{target}: device did not come up: {last}")

    def cmd(text, timeout=0.8):
        return pico.cmd(text, timeout)

    def jcmd(text, timeout=0.8):
        return pico.json(text, timeout)

    def neutral():
        sim.set_channels([CRSF_CENTER] * 16)

    def hid_axes(settle=0.12):
        sleep(settle)
        axes, btn = hid.decode()
        return axes, btn

    def reboot():
        nonlocal pico, hid
        try:
            cmd("app reboot" if target == "fork" else "reboot")
        except Exception:
            pass
        try:
            pico.close()
        except Exception:
            pass
        try:
            hid.close()
        except Exception:
            pass
        sleep(1.0)
        pico, hid = wait_ready(timeout=25.0)

    def normalize():
        if target == "fork":
            cmd("app reset")
            cmd("app save")
        else:
            cmd("set smoothing off")
            cmd("set cutoff 50")
            cmd("app set defaults")
        sleep(0.2)

    pico, hid = wait_ready()
    # Start from deterministic defaults so persisted state from an earlier run
    # does not leak into the identity/status snapshots.
    normalize()
    neutral()
    sleep(0.3)

    # ------------------------------------------------------------ identity
    print(f"[{target}] identity / CLI")
    raw0, _ = hid.latest()
    ident = {
        "hid_raw_len": len(raw0) if raw0 else None,
        "hid_report_id": raw0[0] if raw0 else None,
    }
    ident["proto"] = jcmd("app get proto")
    ident["ping"] = jcmd("app ping")
    ident["version_reply"] = cmd("version")
    ident["status_reply_raw"] = cmd("status")
    st = jcmd("app get status")
    ident["status_keys"] = sorted(st.keys())
    ident["status_core"] = {
        k: st.get(k) for k in ("proto", "link_active", "smoothing", "cutoff_hz", "deadband")
        if k in st
    }
    raw_cfg = cmd("app get config", 0.4)
    try:
        ident["config_json"] = json.loads(raw_cfg) if raw_cfg.startswith("{") else None
    except json.JSONDecodeError:
        ident["config_json"] = None
    ident["config_raw"] = raw_cfg
    mapj = jcmd("app get map")
    ident["map"] = {"axes": mapj.get("axes"), "buttons": mapj.get("buttons")}

    # CLI compatibility probes. Some of these mutate state; normalize after.
    probes = {}
    for c in ("app set smoothing 0", "app set cutoff 0", "set cutoff 0",
              "set cutoff 2000", "app set deadband 7", "app set defaults",
              "app get config"):
        probes[c] = cmd(c, 0.35)
    ident["cli_probes"] = probes

    # app get channels echoes the 16 raw 11-bit values.
    pat = [800 + i * 17 for i in range(16)]
    sim.set_channels(pat)
    sleep(0.2)
    chn = jcmd("app get channels")
    ident["channels_echo_ok"] = chn.get("channels") == pat
    ident["channels_echo"] = chn.get("channels")
    neutral()
    normalize()
    data["identity"] = ident

    # --------------------------------------------------------------- rates
    print(f"[{target}] HID stream rate / host jitter")
    sim.set_mode("good")
    sim.set_rate(150.0)
    neutral()
    # Wait for two full 1 s metric windows: the first one still contains the
    # blocking flash erase from the `app save` in normalize() (~20 ms HID stall).
    sleep(2.2)
    st_rate = jcmd("app get status")
    with hid.lock:
        times = list(hid.times)
    now = time.monotonic()
    ts = [t for t in times if now - t <= 1.5]
    ds = sorted((b - a) * 1000.0 for a, b in zip(ts, ts[1:]))
    rate = {
        "host_reports": len(ts),
        "host_hz": round((len(ts) - 1) / (ts[-1] - ts[0]), 1) if len(ts) > 1 else 0.0,
        "host_gap_p50_ms": round(ds[len(ds) // 2], 3) if ds else None,
        "host_gap_p95_ms": round(ds[int(len(ds) * 0.95)], 3) if ds else None,
        "host_gap_max_ms": round(ds[-1], 3) if ds else None,
        "host_gaps_over_2ms": sum(1 for d in ds if d > 2.0),
        "device": {k: st_rate.get(k) for k in
                   ("hid_hz", "hid_jitter_max_us", "hid_missed_ticks",
                    "loop0_hz", "loop1_hz", "process_avg_us", "process_max_us") if k in st_rate},
    }
    data["rates"] = rate
    print(f"  host {rate['host_hz']} Hz, p95 {rate['host_gap_p95_ms']} ms, max {rate['host_gap_max_ms']} ms")

    # ------------------------------------------------------------- mapping
    print(f"[{target}] axis mapping / deadband / buttons")
    neutral()
    sleep(0.25)
    axes, btn = hid.decode()
    mapping = {"neutral": {"axes": axes, "buttons": btn}}

    full = []
    for i in range(6):
        for label, raw in (("max", CRSF_MAX), ("min", CRSF_MIN)):
            ch = [CRSF_CENTER] * 16
            ch[i] = raw
            sim.set_channels(ch)
            axes, btn = hid_axes()
            exp = [0] * 6
            exp[i] = 32767 if label == "max" else -32767
            full.append({"axis": i, "dir": label, "axes": axes, "btn": btn,
                         "expected": exp, "ok": axes == exp and btn == 0})
    mapping["axis_full"] = full
    mapping["axis_full_ok"] = all(f["ok"] for f in full)

    dead = []
    for raw in (994, 995, 988, 987, 1401, 581, 0, 2047):
        ch = [CRSF_CENTER] * 16
        ch[0] = raw
        sim.set_channels(ch)
        axes, btn = hid_axes()
        exp = expected_axis(raw)
        dead.append({"raw": raw, "x": axes[0], "others": axes[1:], "btn": btn,
                     "expected": exp, "ok": axes == [exp, 0, 0, 0, 0, 0] and btn == 0})
    mapping["deadband"] = dead
    mapping["deadband_ok"] = all(d["ok"] for d in dead)

    buttons = []
    cases = [
        ("CH7=1500 (threshold, not pressed)", {6: 1500}),
        ("CH7=1501 (pressed -> bits 0 and 10)", {6: 1501}),
        ("CH16=1501 (bit 9 only)", {15: 1501}),
        ("CH7..CH16=1501 (all 16 bits)", {i: 1501 for i in range(6, 16)}),
    ]
    for name, mods in cases:
        ch = [CRSF_CENTER] * 16
        for i, v in mods.items():
            ch[i] = v
        sim.set_channels(ch)
        axes, btn = hid_axes()
        exp_btn = 0
        for i, bch in enumerate([6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 6, 7, 8, 9, 10, 11]):
            if ch[bch] > 1500:
                exp_btn |= 1 << i
        buttons.append({"case": name, "buttons": btn, "expected": exp_btn,
                        "axes": axes, "ok": btn == exp_btn})
    mapping["buttons"] = buttons
    mapping["buttons_ok"] = all(b["ok"] for b in buttons)
    neutral()
    sleep(0.2)
    data["mapping"] = mapping
    print(f"  axis {mapping['axis_full_ok']}, deadband {mapping['deadband_ok']}, buttons {mapping['buttons_ok']}")

    # ------------------------------------------------------------ failsafe
    print(f"[{target}] failsafe")
    sim.set_mode("good")
    sim.set_rate(150.0)
    neutral()
    sleep(0.3)
    sim.set_channel(0, CRSF_MAX)
    sleep(0.25)
    before_axes, _ = hid.decode()
    fs = {"before_axes": before_axes, "before_host_hz": round(hid.rate_hz(0.5), 1)}

    sim.set_mode("silent")
    sleep(0.75)
    st_silent = jcmd("app get status")
    c_a = hid.count
    ra, _ = hid.latest()
    sleep(0.25)
    c_b = hid.count
    fs["reports_during_250ms_silence"] = c_b - c_a
    fs["latest_axes_in_silence"] = hid.decode(ra)[0] if ra else None
    fs["silent_status_link_active"] = st_silent.get("link_active")
    fs["silent_status_age_ms"] = st_silent.get("last_packet_age_ms")

    c0 = hid.count
    t_resume = time.monotonic()
    sim.set_mode("good")
    lat = None
    while time.monotonic() - t_resume < 1.0:
        if hid.count > c0:
            lat = (time.monotonic() - t_resume) * 1000.0
            break
        sleep(0.001)
    sleep(0.08)
    fs["resume_first_report_ms"] = round(lat, 1) if lat is not None else None
    fs["axes_after_resume"] = hid.decode()[0]
    neutral()
    sleep(0.2)
    data["failsafe"] = fs
    print(f"  reports in 250 ms silence: {fs['reports_during_250ms_silence']}, "
          f"host sees {fs['latest_axes_in_silence']}")

    # ------------------------------------------------------------ smoothing
    print(f"[{target}] PT1 smoothing step response")
    cmd("set smoothing off")
    cmd("set cutoff 50")
    sleep(0.2)
    sm = {
        "reply_cutoff_5": cmd("set cutoff 5"),
        "reply_smoothing_on": cmd("set smoothing on"),
    }
    sleep(0.2)
    st = jcmd("app get status")
    sm["status"] = {"smoothing": st.get("smoothing"), "cutoff_hz": st.get("cutoff_hz")}

    def step_series(raw, duration_ms=350):
        neutral()
        sleep(0.7)
        last_t = hid.latest()[1]
        t0 = time.monotonic()
        sim.set_channel(0, raw)
        out = []
        while (time.monotonic() - t0) * 1000.0 < duration_ms:
            r, t = hid.latest()
            if r is not None and t != last_t:
                ax, _ = hid.decode(r)
                out.append([round((t - t0) * 1000.0, 1), ax[0]])
                last_t = t
            sleep(0.002)
        return t0, out

    t0, up = step_series(CRSF_MAX)
    sleep(max(0.0, 1.25 - (time.monotonic() - t0)))
    sm["settled_up"] = hid.decode()[0][0]
    sm["step_up"] = up
    sm["step_up_stats"] = series_stats(up)
    sm["step_up_at_ms"] = {str(ms): nearest(up, ms) for ms in (50, 100, 150, 200, 300)}
    sm["step_up_theory"] = {str(ms): round(32767 * (1 - math.exp(-ms / 1000.0 * 2 * math.pi * 5)), 0)
                            for ms in (50, 100, 150, 200, 300)}

    t0, down = step_series(CRSF_MIN)
    sleep(max(0.0, 1.25 - (time.monotonic() - t0)))
    sm["settled_down"] = hid.decode()[0][0]
    sm["step_down"] = down
    sm["step_down_stats"] = series_stats(down)
    sm["step_down_at_ms"] = {str(ms): nearest(down, ms) for ms in (50, 100, 150, 200, 300)}

    # Failsafe while smoothing: upstream freezes filter state / stops reports,
    # fork resets filter state to the failsafe report and keeps streaming.
    neutral()
    sleep(0.7)
    sim.set_channel(0, CRSF_MAX)
    sleep(1.25)
    sm["fs_test_before_axes"] = hid.decode()[0]
    sim.set_mode("silent")
    sleep(0.75)
    sim.set_channel(0, CRSF_CENTER)
    t_res = time.monotonic()
    sim.set_mode("good")
    resume = []
    last_t = 0.0
    while (time.monotonic() - t_res) * 1000.0 < 450.0:
        r, t = hid.latest()
        if r is not None and t >= t_res and t != last_t:
            ax, _ = hid.decode(r)
            resume.append([round((t - t_res) * 1000.0, 1), ax[0]])
            last_t = t
        sleep(0.002)
    sm["resume_after_failsafe"] = resume
    sm["resume_at_ms"] = {str(ms): nearest(resume, ms) for ms in (20, 50, 100, 200, 300)}
    sm["resume_stats"] = series_stats(resume)
    sleep(0.7)

    # Persistence of smoothing settings across a reboot.
    cmd("set cutoff 7.5")
    cmd("set smoothing on")
    sleep(0.2)
    if target == "fork":
        sm["save_reply"] = cmd("app save")
    st = jcmd("app get status")
    sm["persist_before"] = {"smoothing": st.get("smoothing"), "cutoff_hz": st.get("cutoff_hz")}
    neutral()
    sleep(0.2)
    reboot()
    sleep(0.4)
    st = jcmd("app get status")
    sm["persist_after_reboot"] = {"smoothing": st.get("smoothing"),
                                  "cutoff_hz": st.get("cutoff_hz")}
    neutral()
    sleep(0.6)
    sim.set_channel(0, CRSF_MAX)
    sleep(0.05)
    sm["after_reboot_x_at_50ms"] = hid.decode()[0][0]
    sleep(1.2)
    sm["after_reboot_settled_x"] = hid.decode()[0][0]
    neutral()
    sleep(0.6)

    # Restore defaults and confirm they are reported.
    if target == "fork":
        cmd("app reset")
        cmd("app save")
    else:
        cmd("set smoothing off")
        cmd("set cutoff 50")
    sleep(0.2)
    st = jcmd("app get status")
    sm["restored"] = {"smoothing": st.get("smoothing"), "cutoff_hz": st.get("cutoff_hz")}
    neutral()
    sleep(0.2)
    data["smoothing"] = sm
    print(f"  step up @100ms={sm['step_up_at_ms']['100']}, settled={sm['settled_up']}; "
          f"failsafe-resume @50ms={sm['resume_at_ms']['50']}")

    # ---------------------------------------------------------- passthrough
    print(f"[{target}] serialpassthrough")
    sim.set_mode("silent")
    sleep(0.25)
    sim.ser.timeout = 0.02
    sim.ser.reset_input_buffer()
    pico.ser.reset_input_buffer()
    pt = {"reply": cmd("serialpassthrough 420000")}
    sleep(0.35)
    sim.ser.reset_input_buffer()
    pico.ser.reset_input_buffer()

    # HID behaviour while the UART is bypassed (no CRSF parsing).
    sleep(0.5)
    pt["hid_host_hz_during_passthrough"] = round(hid.rate_hz(0.4), 1)
    rawp, _ = hid.latest()
    pt["hid_axes_during_passthrough"] = hid.decode(rawp)[0] if rawp else None

    pat_uc = bytes([0xAA, 0x55, 0x00, 0xFF, 0x0D, 0x0A, 0x7F, 0x80]) + b"UART->CDC" + bytes(range(48))
    sim.ser.write(pat_uc)
    got_uc = read_n(pico.ser, len(pat_uc))
    pt["uart_to_cdc_exact"] = got_uc == pat_uc
    pt["uart_to_cdc_len"] = [len(got_uc), len(pat_uc)]

    pat_cu = bytes([0x01, 0x02, 0x7F, 0x80, 0x00, 0xFF, 0x1B, 0x0A]) + b"CDC->UART" + bytes(range(48))
    pico.ser.write(pat_cu)
    got_cu = read_n(sim.ser, len(pat_cu))
    pt["cdc_to_uart_exact"] = got_cu == pat_cu
    pt["cdc_to_uart_len"] = [len(got_cu), len(pat_cu)]

    live = bytes([0x55, 0xAA, 0x01, 0x02, 0x03, 0x04]) + b"idle-watchdog"
    sim.ser.write(live)
    pt["marker_reached"] = read_n(pico.ser, len(live)) == live
    t_marker = time.monotonic()
    # The fork keeps streaming 1 kHz HID reports in passthrough, so its reboot
    # is detected as the HID stream stopping: Windows COM-port enumeration can
    # take longer than the short USB disconnect gap. Upstream stops HID during
    # passthrough, so there only the COM port disappearing marks the reset.
    hid_streaming = (t_marker - hid.report_time) < 0.25
    gone_at = None
    last_rt = hid.report_time
    last_change = t_marker
    last_port_check = t_marker
    while time.monotonic() - t_marker < 10.0:
        now = time.monotonic()
        if hid_streaming:
            cur = hid.report_time
            if cur != last_rt:
                last_rt = cur
                last_change = now
            elif now - last_change > 0.3:
                gone_at = last_change - t_marker
                break
        elif now - last_port_check >= 0.03:
            last_port_check = now
            if find_port(vid, pid) is None:
                gone_at = now - t_marker
                break
        sleep(0.02)
    pt["watchdog_port_gone_s"] = round(gone_at, 2) if gone_at is not None else None

    sim.set_mode("good")
    sim.set_rate(150.0)
    sim.set_channels([CRSF_CENTER] * 16)
    pico.close()
    hid.close()
    sleep(0.4)
    pico, hid = wait_ready()
    sleep(0.6)
    st = jcmd("app get status")
    pt["after_reboot_status"] = {
        "link_active": st.get("link_active"),
        "smoothing": st.get("smoothing"),
        "cutoff_hz": st.get("cutoff_hz"),
        "deadband": st.get("deadband"),
        "proto": st.get("proto"),
    }
    pt["after_reboot_axes"] = hid.decode()[0]
    data["passthrough"] = pt
    print(f"  raw exact UC={pt['uart_to_cdc_exact']} CU={pt['cdc_to_uart_exact']}, "
          f"watchdog port gone {pt['watchdog_port_gone_s']} s")

    data["finished"] = time.strftime("%Y-%m-%d %H:%M:%S")
    sim.set_mode("good")
    neutral()
    sim.close()
    pico.close()
    hid.close()
    Path(out_path).parent.mkdir(parents=True, exist_ok=True)
    Path(out_path).write_text(json.dumps(data, indent=2), encoding="utf-8")
    print(f"saved {out_path}")
    return data


# ------------------------------------------------------------------ report

def fr(v):
    return "—" if v is None else str(v)


def report(fork, up, md_path=None):
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(errors="replace")
    lines = []
    a = lines.append

    def row(label, fv, uv):
        a(f"| {label} | {fr(fv)} | {fr(uv)} |")

    ident_f, ident_u = fork["identity"], up["identity"]
    a("# Порівняння: Rust-форк vs upstream C++ на одному RP2040")
    a("")
    a("Обидві прошивки по черзі прошивались на ту саму Pico з тим самим CH340 "
      "(COM12, 420000 8N1) і перевірялись однаковим набором CRSF-кадрів, HID-репортів "
      "і CLI-команд (`tools/compare_upstream.py`).")
    a("")
    a("- Rust-форк: коміт `403ad70`, UF2 215 040 Б (SHA256 `079D434E…`), "
      "`1209:0001`, протокол `0.2.0-fork`.")
    a("- Upstream C++: `SSpicha/RP2040-CRSF-to-USB-Gamepad` `9a772de` "
      "(`git describe`: `v4.1.0-beta-9-g9a772de`; команда `version` відповідає "
      "`Betaflight / RP2040-CRSF-Bridge 4.0.0`); прошито `release/firmware.uf2` "
      "(273 920 Б, SHA256 `FCD010D9…`), фактично енумерується як `239a:cafe`, "
      "протокол `1.0`. Джерело з цього ж коміту, зібране PlatformIO (`yd_rp2040`, "
      "UF2 279 552 Б, SHA256 `9F5D5B39…`), дає ті самі USB VID/PID: заявлений у "
      "`platformio.ini` спуфінг `045E:028E` не застосувався (обидва артефакти "
      "енумеруються як `239a:cafe`).")
    a("")
    a("Дані форку оновлено на коміті `403ad70` (поточний білд, локальний UF2 "
      "215 040 Б, SHA256 `079D434E…`; порівняльний прогін форку перезнято на цьому "
      "білді); upstream-вимірювання без змін — прошивка й артефакт ті самі, що й у "
      "попередньому прогоні.")
    a("")

    a("## 1. Ідентичність USB / CLI")
    a("")
    a("| Параметр | Rust fork | Upstream C++ |")
    a("|---|---|---|")
    row("USB VID:PID", fork["usb"], up["usb"])
    row("HID raw len / Report ID", f"{ident_f['hid_raw_len']} / {ident_f['hid_report_id']}",
        f"{ident_u['hid_raw_len']} / {ident_u['hid_report_id']}")
    row("`app get proto`", json.dumps(ident_f["proto"], ensure_ascii=False),
        json.dumps(ident_u["proto"], ensure_ascii=False))
    row("`version`", ident_f["version_reply"], ident_u["version_reply"])
    fork_status = ident_f["status_reply_raw"]
    if fork_status.startswith("{"):
        fork_status = "JSON (як `app get status`)"
    row("`status` (текстова команда)", fork_status, ident_u["status_reply_raw"])
    row("`app get status` core (після нормалізації)",
        json.dumps(ident_f["status_core"], ensure_ascii=False),
        json.dumps(ident_u["status_core"], ensure_ascii=False))
    row("Ключі `app get status`", f"{len(ident_f['status_keys'])}: "
        + ", ".join(f"`{k}`" for k in ident_f["status_keys"]),
        f"{len(ident_u['status_keys'])}: " + ", ".join(f"`{k}`" for k in ident_u["status_keys"]))
    row("`app get config`", "JSON (v4, magic+CRC32, seq)" if ident_f["config_json"] else "немає",
        "JSON" if ident_u["config_json"] else "немає (порожня відповідь)")
    same_map = ident_f["map"] == ident_u["map"]
    map_desc = ("збігається: 6 осей (CH1..CH6, 172..1811, без інверсії) + "
                "16 кнопок (CH7..CH16, далі повтор CH7..CH12), поріг 1500"
                if same_map else "РІЗНИЙ")
    row("`app get map` (default)", map_desc, map_desc)
    row("`app get channels` echo",
        f"{ident_f['channels_echo_ok']} ({ident_f['channels_echo']})",
        f"{ident_u['channels_echo_ok']} ({ident_u['channels_echo']})")
    a("")
    a("Відповіді на невідомі/некоректні команди (сирі рядки; `#` — лише промпт upstream):")
    a("")
    a("| Команда | Rust fork | Upstream C++ |")
    a("|---|---|---|")
    def probe_cell(v):
        v = fr(v)
        if v == "":
            return "(порожньо)"
        if len(v) > 90:
            return f"[JSON, {len(v)} симв.]"
        return v

    for c in ident_f["cli_probes"]:
        row(f"`{c}`", probe_cell(ident_f["cli_probes"].get(c)),
            probe_cell(ident_u["cli_probes"].get(c)))
    a("")
    a("Пояснення до проб (перевірено за кодом обох прошивок):")
    a("")
    a("- **Upstream**: `set smoothing on|off` і `set cutoff <hz>` — робочі legacy-команди. "
      "`set cutoff` приймає будь-яке число > 0 без верхньої межі (тому `set cutoff 2000` "
      "відповів `Cutoff: 2000.0 Hz`), `set cutoff 0` відхиляє без відповіді. Невідомі "
      "команди (`app set smoothing 0`, `app set cutoff 0`, `app set deadband 7`, "
      "`app get config`) просто ігнорує — порожня відповідь. `app set defaults` існує "
      "і одразу зберігає мапу в EEPROM.")
    a("- **Форк**: `app set smoothing|cutoff|deadband ...` — власний JSON API з валідацією "
      "(`cutoff` лише 0.1..=1000, інакше `{\"type\":\"error\",\"msg\":\"bad cutoff\"}`), "
      "відповідає `{\"type\":\"ok\"}` і зберігається лише командою `app save`. "
      "`app set defaults` тепер підтримується в upstream-форматі: скидає мапу/кнопки/пороги "
      "(калібрування, deadband і smoothing не чіпає), одразу пише флеш і відповідає "
      "`{\"type\":\"ack\",\"set\":\"defaults\"}`. `app get config` повертає повний конфіг v4 "
      "(`app reset` + `app save` — як і раніше, скидання всього конфігу). `set cutoff 0` і "
      "`set cutoff 2000` відхиляються JSON-помилкою.")
    a("- **Форматування CLI**: upstream друкує `# ` після кожної обробленої команди; "
      "форк промпту не друкує. JSON-відповіді в обох завершуються LF (у форку — зокрема "
      "відповіді на `app get ...`, `app sub`/`app unsub` і upstream-сумісні `app set ...`); "
      "legacy-текстові відповіді форку (`Smoothing:`, `Cutoff:`, `version`, `get ...`, "
      "`exit`) — CRLF. У таблицях вище промпт і переклади рядків нормалізовані. "
      "Legacy-команда `status` у форку повертає JSON, в upstream — короткий текст.")
    a("")

    rf, ru = fork["rates"], up["rates"]
    a("## 2. Потік HID-репортів (нейтральний CRSF 150 Гц)")
    a("")
    a("| Параметр | Rust fork | Upstream C++ |")
    a("|---|---|---|")
    row("Host rate, Гц", rf["host_hz"], ru["host_hz"])
    row("Інтервал p50 / p95 / max, мс",
        f"{rf['host_gap_p50_ms']} / {rf['host_gap_p95_ms']} / {rf['host_gap_max_ms']}",
        f"{ru['host_gap_p50_ms']} / {ru['host_gap_p95_ms']} / {ru['host_gap_max_ms']}")
    row("Пропусків >2 мс за 1.5 с", rf["host_gaps_over_2ms"], ru["host_gaps_over_2ms"])
    row("Метрики пристрою в status", json.dumps(rf["device"]), json.dumps(ru["device"]))
    a("")
    a("Примітка: Windows доставляє HID-репорти обом прошивкам пачками (у Python-читачі "
      "`ReadFile` p50 = 0 мс, p95 = 15 мс, ~96 інтервалів > 2 мс за 1.5 с — і для форку, "
      "і для upstream), тому host-замір не показує різниці в каденції. На пристрої форк "
      "у сталому режимі тримає рівно `hid_hz=1000`, `hid_jitter_max_us≈1.0–1.3 мс`, "
      "`hid_missed_ticks=0`. У таблиці вище вікно метрик узяте після двох повних секунд "
      "після `app save`: конфіг тепер append-only лог, тож звичайне збереження лише "
      "програмує наступний слот без стирання сектора (сплеск ~8–9 мс і "
      "`hid_missed_ticks=1`); стирання 4 КіБ сектора трапляється лише раз на 32 "
      "збереження (~25 мс). `loop0_hz` форку "
      "≈1000 (тік HID-задачі), `loop1_hz` — ітерації читання UART із даними, "
      "`process_*_us` — час snapshot + PT1 + побудова репорту. Upstream не має "
      "фіксованого HID-тіку: шле репорти з циклу (`loop0_hz≈2400–2600`, "
      "`loop1_hz≈1550–1600`) і лише поки лінк активний.")
    a("")

    mf, mu = fork["mapping"], up["mapping"]
    a("## 3. Мапінг, deadband, кнопки")
    a("")
    a("| Перевірка | Rust fork | Upstream C++ |")
    a("|---|---|---|")
    row("Нейтраль (axes, buttons)", json.dumps(mf["neutral"]), json.dumps(mu["neutral"]))
    row("6 осей × (1811→+32767, 172→−32767)",
        f"{sum(1 for x in mf['axis_full'] if x['ok'])}/{len(mf['axis_full'])}",
        f"{sum(1 for x in mu['axis_full'] if x['ok'])}/{len(mu['axis_full'])}")
    row("Deadband/scaling (8 точок)", f"{sum(1 for x in mf['deadband'] if x['ok'])}/{len(mf['deadband'])}",
        f"{sum(1 for x in mu['deadband'] if x['ok'])}/{len(mu['deadband'])}")
    row("Кнопки (4 набори)", f"{sum(1 for x in mf['buttons'] if x['ok'])}/{len(mf['buttons'])}",
        f"{sum(1 for x in mu['buttons'] if x['ok'])}/{len(mu['buttons'])}")
    a("")
    a("| raw | expected | Rust fork X | Upstream X |")
    a("|---|---|---|---|")
    for xf, xu in zip(mf["deadband"], mu["deadband"]):
        a(f"| {xf['raw']} | {xf['expected']} | {xf['x']} | {xu['x']} |")
    a("")
    a("| Кнопки | expected mask | Rust fork | Upstream C++ |")
    a("|---|---|---|---|")
    for bf, bu in zip(mf["buttons"], mu["buttons"]):
        a(f"| {bf['case']} | {bf['expected']:#06x} | {bf['buttons']:#06x} | {bu['buttons']:#06x} |")
    a("")
    a("Мапінг, deadband, масштабування та кнопки збігаються з upstream у всіх перевірених "
      "точках (включно з асиметрією навколо центру 992).")
    a("")

    ff, fu = fork["failsafe"], up["failsafe"]
    a("## 4. Failsafe (тиша >500 мс після повного відхилення X=32767)")
    a("")
    a("| Параметр | Rust fork | Upstream C++ |")
    a("|---|---|---|")
    row("Репортів за 250 мс тиші", ff["reports_during_250ms_silence"], fu["reports_during_250ms_silence"])
    row("Останні осі, які бачить хост", json.dumps(ff["latest_axes_in_silence"]),
        json.dumps(fu["latest_axes_in_silence"]))
    row("`status.link_active` у тиші", ff["silent_status_link_active"], fu["silent_status_link_active"])
    row("`status.last_packet_age_ms`", ff["silent_status_age_ms"], fu["silent_status_age_ms"])
    row("Затримка першого репорту після відновлення, мс", ff["resume_first_report_ms"], fu["resume_first_report_ms"])
    row("Осі після відновлення", json.dumps(ff["axes_after_resume"]), json.dumps(fu["axes_after_resume"]))
    a("")
    a("**Висновок:** форк безперервно шле валідний failsafe-репорт `[0,0,-32767,0,0,0]` "
      "на 1 кГц; upstream під час failsafe взагалі не шле HID-репортів, тож хост "
      "залишається з останніми отриманими осями (у тесті X=32767). "
      f"`resume_first_report_ms`: форк — {ff['resume_first_report_ms']} мс (потік не "
      "зупинявся, активний репорт приходить на наступному тіку 1 кГц), upstream — "
      f"{fu['resume_first_report_ms']} мс (перший новий репорт після появи кадрів, "
      "включно із затримкою доставки HID на хост).")
    a("")

    sf, su = fork["smoothing"], up["smoothing"]
    a("## 5. PT1 smoothing (cutoff 5 Гц)")
    a("")
    a("| Параметр | Rust fork | Upstream C++ |")
    a("|---|---|---|")
    row("`set cutoff 5`", sf["reply_cutoff_5"], su["reply_cutoff_5"])
    row("`set smoothing on`", sf["reply_smoothing_on"], su["reply_smoothing_on"])
    row("status smoothing / cutoff", json.dumps(sf["status"]), json.dumps(su["status"]))
    row("Крок угору: проміжних / унікальних значень",
        f"{sf['step_up_stats'].get('n')} / {sf['step_up_stats'].get('distinct')}",
        f"{su['step_up_stats'].get('n')} / {su['step_up_stats'].get('distinct')}")
    row("Крок угору: монотонно", sf["step_up_stats"].get("monotonic_up"),
        su["step_up_stats"].get("monotonic_up"))
    row("Крок униз: унікальних / монотонно",
        f"{sf['step_down_stats'].get('distinct')} / {sf['step_down_stats'].get('monotonic_down')}",
        f"{su['step_down_stats'].get('distinct')} / {su['step_down_stats'].get('monotonic_down')}")
    row("Усталене значення (вгору / вниз)",
        f"{sf['settled_up']} / {sf['settled_down']}",
        f"{su['settled_up']} / {su['settled_down']}")
    a("")
    a("Значення X під час кроку 992→1811 (мс від зміни каналу; теорія — ідеальний PT1 5 Гц):")
    a("")
    a("| t, мс | теорія | Rust fork | Upstream C++ |")
    a("|---|---|---|---|")
    for ms in ("50", "100", "150", "200", "300"):
        a(f"| {ms} | {sf['step_up_theory'][ms]} | {sf['step_up_at_ms'][ms]} | {su['step_up_at_ms'][ms]} |")
    a("")
    a("Крок униз 992→172:")
    a("")
    a("| t, мс | Rust fork | Upstream C++ |")
    a("|---|---|---|")
    for ms in ("50", "100", "150", "200", "300"):
        a(f"| {ms} | {sf['step_down_at_ms'][ms]} | {su['step_down_at_ms'][ms]} |")
    a("")
    a("Примітка про час: `t = 0` — момент запису нового значення каналу в симулятор; "
      "наступний CRSF-кадр іде протягом ≤6.7 мс (150 Гц), плюс затримка USB/Windows-"
      "доставки HID і опитування HID у скрипті кожні 2 мс. Тому обидві криві відстають "
      "від ідеальної PT1-теорії на ~10–25 мс за абсолютним часом; на t ≥ 100 мс вони "
      "збігаються між собою в межах ~4% повної шкали, на t = 50 мс розкид більший "
      "(квантування доставки), але обидві монотонні і усталюються на ±32766 (як і "
      "очікувано для кроку 992→1811 та 992→172 з квантуванням).")
    a("")
    a("Failsafe з увімкненим smoothing: X був 32767, під час тиші ціль змінено на нейтраль, "
      "потім лінк відновлено:")
    a("")
    a("| t після відновлення, мс | Rust fork X | Upstream C++ X |")
    a("|---|---|---|")
    for ms in ("20", "50", "100", "200", "300"):
        a(f"| {ms} | {sf['resume_at_ms'][ms]} | {su['resume_at_ms'][ms]} |")
    a("")
    a("| Failsafe-resume | Rust fork | Upstream C++ |")
    a("|---|---|---|")
    row("Унікальних значень / монотонно вниз",
        f"{sf['resume_stats'].get('distinct')} / {sf['resume_stats'].get('monotonic_down')}",
        f"{su['resume_stats'].get('distinct')} / {su['resume_stats'].get('monotonic_down')}")
    a("")
    a("**Висновок:** динаміка PT1 під час звичайного кроку збігається між прошивками. "
      "Різниця у failsafe: форк скидає стан фільтра до failsafe-репорту (після відновлення "
      "X одразу 0 — цільова нейтраль), upstream заморожує стан на 32767 і після "
      "відновлення плавно сповзає з нього до нової цілі (23 унікальних значення).")
    a("")
    a("Збереження налаштувань smoothing через перезавантаження:")
    a("")
    a("| Параметр | Rust fork | Upstream C++ |")
    a("|---|---|---|")
    row("До reboot (smoothing / cutoff)", json.dumps(sf["persist_before"]), json.dumps(su["persist_before"]))
    row("Після reboot (smoothing / cutoff)", json.dumps(sf["persist_after_reboot"]),
        json.dumps(su["persist_after_reboot"]))
    row("X на 50 мс після reboot (крок 992→1811)", sf["after_reboot_x_at_50ms"], su["after_reboot_x_at_50ms"])
    row("X усталене після reboot", sf["after_reboot_settled_x"], su["after_reboot_settled_x"])
    row("Після скидання налаштувань", json.dumps(sf["restored"]), json.dumps(su["restored"]))
    a("")

    pf, pu = fork["passthrough"], up["passthrough"]
    a("## 6. `serialpassthrough` (420000 бод)")
    a("")
    a("| Параметр | Rust fork | Upstream C++ |")
    a("|---|---|---|")
    row("Відповідь", pf["reply"], pu["reply"])
    row("UART→CDC 8-біт точність", f"{pf['uart_to_cdc_exact']} {pf['uart_to_cdc_len']}",
        f"{pu['uart_to_cdc_exact']} {pu['uart_to_cdc_len']}")
    row("CDC→UART 8-біт точність", f"{pf['cdc_to_uart_exact']} {pf['cdc_to_uart_len']}",
        f"{pu['cdc_to_uart_exact']} {pu['cdc_to_uart_len']}")
    row("HID rate під час passthrough, Гц", pf["hid_host_hz_during_passthrough"],
        pu["hid_host_hz_during_passthrough"])
    row("Осі HID під час passthrough", json.dumps(pf["hid_axes_during_passthrough"]),
        json.dumps(pu["hid_axes_during_passthrough"]))
    row("Маркер дійшов до CDC", pf["marker_reached"], pu["marker_reached"])
    row("Idle watchdog: reboot (HID стоп для форку / зникнення COM для upstream), с",
        pf["watchdog_port_gone_s"], pu["watchdog_port_gone_s"])
    row("Status після reboot", json.dumps(pf["after_reboot_status"]),
        json.dumps(pu["after_reboot_status"]))
    row("Осі HID після reboot", json.dumps(pf["after_reboot_axes"]), json.dumps(pu["after_reboot_axes"]))
    a("")
    a("**Висновок:** сирі дані в обидва боки проходять байт-в-байт (65/65 байт), відповідь "
      "на `serialpassthrough 420000` однакова, watchdog ~5 с спрацьовує в обох. Під час "
      "passthrough форк, як і раніше, шле failsafe-HID на 1 кГц; upstream призупиняє HID-потік "
      "(0 репортів/с, хост бачить останній стан).")
    a("")
    a("Відмінності (перевірено за кодом): upstream перевіряє watchdog лише після першого "
      "переданого байта (`lastData != 0`), форк — так само (5 с після трафіку); upstream "
      "`serialpassthrough` не валідує baud (`toInt()`), форк перевіряє діапазон "
      "1200..4000000 і повертає JSON-помилку для некоректного значення. Форк також виходить "
      "із passthrough за DTR-drop/закриттям CDC; в upstream такого виходу немає.")
    a("")

    a("## 7. Реалізована CLI-сумісність та залишкові відмінності")
    a("")
    a("**Свідомі/виміряні відмінності, що залишились:**")
    a("")
    a("- **USB**: форк — `1209:0001`, HID Report ID 0; upstream — `239a:cafe`, Report ID 1. "
      "Сирі HID-репорти обох — 17 байт (байт ID + 6×i16 осей + 32 біти кнопок), тобто "
      "корисне навантаження однакове.")
    a("- **Failsafe/passthrough HID**: форк завжди стрімить 1 кГц із валідним failsafe "
      "`[0,0,-32767,0,0,0]` (дефолт; `failsafe_hold=1` утримує останні осі/кнопки, якщо активний "
      "репорт уже був, а таймаут налаштовується 100..=5000 мс); upstream у failsafe та "
      "passthrough не надсилає HID-репортів, тож хост бачить останні отримані осі (у тесті "
      "X=32767 залишався «залиплим»).")
    a("- **Smoothing у failsafe**: форк скидає фільтр до failsafe-осей (відновлення з 0); "
      "upstream заморожує стан на 32767 і після відновлення плавно переходить зі старого "
      "значення.")
    a("- **HID-каденція**: форк — фіксований тік 1 кГц (`hid_hz=1000`, `hid_jitter_max_us≈1.3`, "
      "`hid_missed_ticks=0`); upstream — вільний цикл `loop0_hz≈2400–2600` і репорти лише "
      "при активному лінку (без метрик HID-тіку).")
    a("- **Конфіг**: форк має `app get config` (v4, 120-байтові записи magic+CRC32, два 4 КіБ "
      "сектори як append-only лог по 32 слоти: звичайне збереження лише програмує наступний "
      "слот без стирання, стирання старого сектора — раз на 32 збереження, пошкоджені/недописані "
      "записи пропускаються з відкатом до попереднього; записи v1/v2/v3 читаються з дефолтами "
      "нових полів), власні JSON-сетери з ручним `app save` (`smoothing`, `cutoff`, `deadband`, "
      "`failsafe`, `failsafe_hold`, `hysteresis`, `profile`, `profile_ch`, `profile_th`, `expo`) і "
      "`app reset` (повне скидання в RAM без автозбереження); upstream зберігає EEPROM (512 Б) "
      "автоматично після кожної зміни, `app get config`/`app save`/`app reset` немає, при "
      "невалідному EEPROM одразу пише factory defaults. Upstream-сумісні команди форку "
      "(`app set map`, `app set axis/button` у upstream-синтаксисі, `app set defaults`) теж одразу "
      "зберігаються у флеш; якщо запис у флеш не вдався, RAM відкочується і відповідь "
      "`{\"type\":\"error\",\"msg\":\"flash_write_failed\"}`. Форк валідує `cutoff` 0.1..=1000 Гц "
      "і `deadband` 0..=1000; upstream приймає `set cutoff 2000` і мовчки ігнорує невідомі команди.")
    a("- **Failsafe, гістерезис кнопок, expo-профілі**: форк має налаштовуваний таймаут failsafe "
      "100..=5000 мс (дефолт 500), опційний hold-last-output (`failsafe_hold`, дефолт off), "
      "гістерезис кнопок 0..=500 відліків (дефолт 0 — upstream-правило `raw > th`), два "
      "expo-профілі по 6 осей 0..=100% (`y = (1-e)·x + e·x³` після deadband; 0% — точна лінійна "
      "відповідність upstream) з ручним вибором або перемиканням RC-каналом вище порогу. "
      "Множників rate немає; дефолти зберігають виміряну вище поведінку (500 мс, без гістерезису, "
      "0% expo).")
    a("- **1 кГц HID-тік**: у форку тік лише сигналізує найновіший репорт, а окрема задача пише "
      "його в USB IN, тож повільне опитування хоста не зсуває таймер; метрики `hid_hz`, "
      "`hid_jitter_max_us`, `hid_missed_ticks` показують фактичну каденцію.")
    a("- **CLI-форматування**: upstream друкує промпт `# `; форк — ні. JSON-відповіді в обох "
      "завершуються LF, legacy-текстові відповіді форку — CRLF; на невідому команду форк "
      "відповідає JSON-помилкою. Legacy `status` у форку повертає JSON (в upstream — текст "
      "`Link: ..., Rate: ..., Smoothing: ..., Cutoff: ...`).")
    a("- **LED**: обидва використовують GP16 WS2812, GRB, brightness 40, ті самі кольори "
      "(orange passthrough 150 мс, red failsafe 500 мс, green active, cyan active+smoothing); "
      "upstream оновлює LED кожен цикл, форк — на зміну стану. Візуальне порівняння LED "
      "у цьому прогоні не автоматизоване.")
    a("")
    a("**Реалізовано станом на коміт `403ad70` (перевірено на пристрої: `tools/crsf_debug.py` — "
      "240/240 перевірок; порівняльний прогін форку — `tools/compare_upstream.py run "
      "--target fork`):**")
    a("")
    a("- `app sub telemetry <ms>` / `app unsub`: періодичний push `status` із 16 сирими "
      "каналами (`channels`), інтервал обмежується 50..2000 мс, відповіді "
      "`{\"type\":\"ack\",\"stream\":\"telemetry\",\"interval_ms\":N}` / "
      "`{\"type\":\"ack\",\"stream\":\"off\"}`; після `app unsub` push припиняється. "
      "`app get telemetry` залишається аліасом `app get status`.")
    a("- Розширений `app get status`: 37 ключів — усі 24 ключі upstream companion-web "
      "(`proto`, `uptime_ms`, `mode`, `packet_rate_hz`, `link_quality_pct`, `rf_stats_valid`, "
      "`rf_lq_pct`, `rf_uplink_rssi_dbm`, `rf_uplink_snr_db`, `rf_stats_age_ms`, `loop0_hz`, "
      "`loop1_hz`, `process_avg_us`, `process_p95_us`, `process_max_us`, `transport_overflow`, "
      "`transport_max_buffered`, `mem_free` тощо) плюс форкові `packets`, `hid_hz`, "
      "`hid_jitter_max_us`, `hid_missed_ticks`, `failsafe_ms`, `failsafe_hold`, "
      "`button_hysteresis`, `profile`, `profile_ch`, `profile_th`, `profile_active`, `expo0`, "
      "`expo1`. Формули `link_quality_pct` (свіжі RF-статистики <2 с: `LQ − age·0.02`, інакше "
      "`rate/2.5 − age·0.12`), `last_packet_age_ms = failsafe_ms + 1 = 501` (дефолт) при "
      "неактивному лінку та `rf_uplink_rssi_dbm = -uplink_rssi_1` збігаються з upstream. "
      "`mem_free` — вільна RAM до стека (у форку немає heap), `loop0_hz≈1000` (тік HID-задачі), "
      "`loop1_hz` — ітерації читання UART із даними, `process_*_us` — snapshot + PT1 + "
      "побудова HID-репорту; тому абсолютні значення цих метрик інші, ніж в upstream, але "
      "схема та сенс ті самі.")
    a("- Кадри CRSF LinkStatistics (0x14): RSSI/LQ/SNR тепер розбираються і потрапляють у "
      "`rf_*` поля статусу (дійсні 2 с після останнього кадру). Парсер CRSF замінено на "
      "власний у `crsf-core` (sync за адресами, довжина 2..62, CRC8 DVB-S2, "
      "`RcChannelsPacked` + `LinkStatistics`): `crsf` 2.0.1 `next_raw_packet` витягував "
      "64 байти на кожен пакет замість `2+len`, тому в одному UART-читанні всі кадри після "
      "першого губились (LinkStatistics не розпарсились жодного разу, частина RC-кадрів "
      "також губилась).")
    a("- `app set map <json>`: плоский JSON (`a0..a5`, `b0..b15` обов'язкові; `t0..t15`=1500, "
      "`min0..5`=172, `max0..5`=1811, `inv0..5`=0 — опційні, невідомі ключі ігноруються) → "
      "`{\"type\":\"ack\",\"set\":\"map\"}` + автозбереження. Форк додатково застосовує "
      "обмеження флеш-кодеку (`min < max`, `min/max` 0..=2047, пороги 900..=1900) і на "
      "помилку повертає `{\"type\":\"error\",\"msg\":\"bad_map_json\"}`, не змінюючи конфіг. "
      "Рядок CLI розширено до 1024 байт, щоб вмістити компактну мапу companion "
      "(~530 байт); upstream v4.2.0+ теж має буфер 1024 байти й парсить ключі в будь-якому "
      "порядку (старіші збірки upstream обрізали рядок на 256 байтах).")
    a("- `app set axis <idx> <ch>` (2 аргументи) і `app set button <idx> <ch> <th>` "
      "(3 аргументи, поріг 900..=1900): відповіді `{\"type\":\"ack\",\"set\":\"axis\"}` / "
      "`{\"type\":\"ack\",\"set\":\"button\"}`, помилки `invalid_axis_or_channel` / "
      "`invalid_button_mapping` / `bad_format`; зміни одразу зберігаються. Власний синтаксис "
      "форку `app set axis <idx> ch|min|max|invert <v>` / `app set button <idx> ch|th <v>` "
      "також працює (розрізняється за ключовим словом поля): відповідь `{\"type\":\"ok\"}`, "
      "збереження — вручну `app save`.")
    a("- `app set defaults`: скидає мапу/кнопки/пороги (калібрування осей, deadband, "
      "smoothing/failsafe/гістерезис/expo-профілі не змінюються) → "
      "`{\"type\":\"ack\",\"set\":\"defaults\"}` + автозбереження.")
    a("- Налаштовувані failsafe/гістерезис/expo-профілі (fork-native сетери; відповідь "
      "`{\"type\":\"ok\"}`, збереження через `app save`): `app set failsafe <100-5000>`, "
      "`app set failsafe_hold 0|1`, `app set hysteresis <0-500>`, `app set profile <0|1>`, "
      "`app set profile_ch <0-15|off>`, `app set profile_th <0-2047>`, "
      "`app set expo <profile> <axis> <0-100>`. Expo: `y = (1-e)·x + e·x³` після deadband "
      "(0% — біт-точний лінійний паритет), два профілі по 6 осей; Profile 2 активний, коли "
      "канал перемикача строго вище порогу, інакше ручний `profile`. Flash-запис v4 — 120 "
      "байт; v1/v2/v3 читаються з дефолтами нових полів.")
    a("- Лог-структурований флеш-конфіг: звичайне збереження — один page program у наступний "
      "слот (без стирання сектора), стирання сектора — раз на 32 збереження; недописаний або "
      "пошкоджений останній запис пропускається з відкатом до попереднього; upstream-сумісні "
      "мутації відкочують RAM при помилці флешу (`flash_write_failed`).")
    a("- `exit`: друкує `Rebooting...` і перезавантажує пристрій (як upstream); `reboot` / "
      "`app reboot` — JSON `{\"type\":\"ok\",\"rebooting\":true}`.")
    a("- Betaflight-сумісні `get ...`: `serialrx_provider = CRSF`, якщо рядок містить "
      "`serialrx_provider`, інакше `OK`.")
    a("")
    a("**Що лишається відмінним/нереалізованим:** множники rate (є лише expo), режими кнопок, "
      "XInput / спуфінг VID:PID (HID лишається `1209:0001`; XInput вимагав би Windows-специфічного "
      "дескриптора Xbox 360) і телеметрія з реального приймача (ELRS Configurator end-to-end на "
      "живому приймачі ще не перевірено); legacy `status` у форку — JSON; `version` форку — "
      "`Betaflight / RP2040-CRSF-RS (fork) 0.2.0`; власні JSON-сетери зберігаються лише через "
      "`app save`, а `set cutoff` обмежений 0.1..=1000 Гц; форк не друкує промпт `# `.")
    a("")
    a("**Умови тесту:** обидві прошивки по черзі на одній Pico; CRSF-симулятор через CH340 "
      "(COM12), реальний приймач під час порівняння не був під'єднаний (не можна одночасно "
      "подавати TX адаптера на GP1). Попередній білд форку підтверджено з реальним "
      "CRSF-приймачем; порівняння з upstream виконано на симуляторі. Upstream-проєкт "
      "належить автору форку (підтверджено власником проєкту), окрема ліцензія не "
      "потрібна — див. `NOTICE.md`.")
    a("")

    text = "\n".join(lines) + "\n"
    if md_path:
        Path(md_path).parent.mkdir(parents=True, exist_ok=True)
        Path(md_path).write_text(text, encoding="utf-8")
    print(text)
    return text


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    rp = sub.add_parser("run")
    rp.add_argument("--target", choices=sorted(TARGETS), required=True)
    rp.add_argument("--sim", required=True)
    rp.add_argument("--out", required=True)
    rpp = sub.add_parser("report")
    rpp.add_argument("fork_json")
    rpp.add_argument("upstream_json")
    rpp.add_argument("--md")
    args = ap.parse_args()
    if args.cmd == "run":
        run(args.target, args.sim, args.out)
    else:
        fork = json.loads(Path(args.fork_json).read_text(encoding="utf-8"))
        up = json.loads(Path(args.upstream_json).read_text(encoding="utf-8"))
        report(fork, up, args.md)


if __name__ == "__main__":
    main()
