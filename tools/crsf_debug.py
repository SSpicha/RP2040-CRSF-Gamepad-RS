#!/usr/bin/env python3
"""CRSF-over-USB-UART debug harness for the RP2040-CRSF-Gamepad-RS fork.

The harness plays the role of a CRSF receiver/transmitter chain:
  * sends RcChannelsPacked frames (plus optional LinkStatistics 0x14 frames,
    or noise / bad CRC / silence) to the Pico over a 3.3V USB-UART adapter at
    420000 8N1 (adapter TX -> Pico GP1);
  * reads the real 16-byte HID input reports Windows receives from the Pico
    (via hid.dll, report ID 0 is stripped);
  * queries the Pico CLI over CDC-ACM (`app get status`, etc.) and asserts;
  * exercises `serialpassthrough` in both directions (needs adapter RX <- Pico GP0).

Usage:
  python crsf_debug.py --sim COMn           # auto-detects the Pico CDC port
  python crsf_debug.py --sim COMn --pico COMy
  python crsf_debug.py --selftest
"""
import argparse
import ctypes
import json
import struct
import sys
import time
import threading

# ---------------------------------------------------------------------------
# CRSF protocol encoding (matches crsf 2.0.1: CRC_8_DVB_S2 over type+payload)
# ---------------------------------------------------------------------------

CRSF_MIN, CRSF_MAX, CRSF_CENTER = 172, 1811, 992
DEADBAND = 4
BUTTON_TH = 1500
BUTTON_CH = [6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 6, 7, 8, 9, 10, 11]
ADDR_CONTROLLER = 0xC8
TYPE_RC_CHANNELS_PACKED = 0x16
TYPE_LINK_STATISTICS = 0x14


def crc8(data: bytes) -> int:
    crc = 0
    for b in data:
        crc ^= b
        for _ in range(8):
            crc = ((crc << 1) ^ 0xD5) & 0xFF if crc & 0x80 else (crc << 1) & 0xFF
    return crc


def pack_channels(chs) -> bytes:
    """16 x 11-bit little-endian bit stream -> 22 bytes (LSB-first, as crsf crate)."""
    out = bytearray(22)
    bit = 0
    for i in range(16):
        val = int(chs[i]) & 0x7FF
        for b in range(11):
            if val & (1 << b):
                pos = bit + b
                out[pos >> 3] |= 1 << (pos & 7)
        bit += 11
    return bytes(out)


def unpack_channels(payload: bytes):
    ch = []
    for i in range(16):
        v = 0
        for b in range(11):
            pos = 11 * i + b
            if payload[pos >> 3] & (1 << (pos & 7)):
                v |= 1 << b
        ch.append(v)
    return ch


def rc_frame(chs, addr=ADDR_CONTROLLER) -> bytes:
    body = bytes([TYPE_RC_CHANNELS_PACKED]) + pack_channels(chs)
    length = len(body) + 1  # type + payload + crc
    assert length == 24
    return bytes([addr, length]) + body + bytes([crc8(body)])


def link_stats_frame(rssi=72, lq=90, snr=-6, addr=ADDR_CONTROLLER) -> bytes:
    """CRSF LinkStatistics (0x14) frame, 10-byte payload like crsf 2.0.1."""
    payload = bytes([rssi & 0xFF, 0, lq & 0xFF, snr & 0xFF, 0, 0, 0, 0, 0, 0])
    body = bytes([TYPE_LINK_STATISTICS]) + payload
    length = len(body) + 1  # type + payload + crc = 12
    assert length == 12
    return bytes([addr, length]) + body + bytes([crc8(body)])


# Mirror of crsf-core::map_axis / build_report for expectations
def expected_axis(raw, mn=CRSF_MIN, mx=CRSF_MAX, invert=False):
    raw = max(mn, min(mx, raw))
    center = (mn + mx) // 2
    if abs(raw - center) < DEADBAND:
        v = 0
    elif raw >= center:
        v = (raw - center) * 32767 // (mx - center)
    else:
        v = -((center - raw) * 32767 // (center - mn))
    v = max(-32767, min(32767, v))
    return -v if invert else v


def expected_report(chs, active=True):
    if not active:
        return ([0, 0, -32767, 0, 0, 0], 0)
    axes = [expected_axis(chs[i]) for i in range(6)]
    btn = 0
    for i, c in enumerate(BUTTON_CH):
        if chs[c] > BUTTON_TH:
            btn |= 1 << i
    return (axes, btn)


def expected_expo(value, expo_pct):
    """Mirror of crsf-core::apply_expo (0% = identity, 100% = pure cubic)."""
    if expo_pct == 0:
        return value
    e = min(expo_pct, 100) / 100.0
    x = value / 32767.0
    y = (1.0 - e) * x + e * x * x * x
    scaled = y * 32767.0
    return int(scaled + 0.5) if scaled >= 0 else int(scaled - 0.5)


# ---------------------------------------------------------------------------
# Pico HID reader (Windows, hid.dll + kernel32)
# ---------------------------------------------------------------------------

GUID_HID_DEVICE = "{4d1e55b2-f16f-11cf-88cb-001111000030}"


def find_hid_path(vid=0x1209, pid=0x0001, mi=2):
    import winreg
    key_path = r"SYSTEM\CurrentControlSet\Control\DeviceClasses" + "\\" + GUID_HID_DEVICE
    needle = f"vid_{vid:04x}&pid_{pid:04x}&mi_{mi:02d}"
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, key_path) as k:
        for i in range(winreg.QueryInfoKey(k)[0]):
            name = winreg.EnumKey(k, i)
            if needle in name.lower():
                return "\\\\?\\" + name[4:].lower()
    return None


class HidReader:
    def __init__(self, vid=0x1209, pid=0x0001, mi=2):
        self.k32 = ctypes.WinDLL("kernel32", use_last_error=True)
        self.k32.CreateFileW.restype = ctypes.c_void_p
        self.k32.CreateFileW.argtypes = [ctypes.c_wchar_p, ctypes.c_uint32, ctypes.c_uint32,
                                         ctypes.c_void_p, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p]
        self.k32.ReadFile.restype = ctypes.c_int
        self.k32.ReadFile.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint32,
                                      ctypes.POINTER(ctypes.c_uint32), ctypes.c_void_p]
        self.k32.CloseHandle.argtypes = [ctypes.c_void_p]
        path = find_hid_path(vid, pid, mi)
        if not path:
            raise RuntimeError(f"HID device vid={vid:04x} pid={pid:04x} mi={mi} not found")
        self.path = path
        h = self.k32.CreateFileW(path, 0x80000000, 3, None, 3, 0, None)
        if h in (None, ctypes.c_void_p(-1).value, 0xFFFFFFFFFFFFFFFF):
            raise RuntimeError(f"CreateFile failed: {ctypes.get_last_error()} ({path})")
        self.h = h
        self.lock = threading.Lock()
        self.report = None
        self.report_time = 0.0
        self.count = 0
        self.times = []
        self.stop = False
        self.thread = threading.Thread(target=self._reader, daemon=True)
        self.thread.start()

    def _reader(self):
        buf = ctypes.create_string_buffer(64)
        read = ctypes.c_uint32()
        while not self.stop:
            ok = self.k32.ReadFile(self.h, buf, 17, ctypes.byref(read), None)
            if not ok:
                break
            now = time.monotonic()
            raw = buf.raw[:read.value]
            with self.lock:
                self.report = raw
                self.report_time = now
                self.count += 1
                self.times.append(now)
                if len(self.times) > 4000:
                    del self.times[:2000]

    def decode(self, raw=None):
        with self.lock:
            raw = self.report if raw is None else raw
        if raw is None or len(raw) < 17:
            raise RuntimeError(f"no/short HID report: {raw!r}")
        payload = raw[1:17]  # strip report ID 0
        axes = list(struct.unpack("<6h", payload[:12]))
        buttons = struct.unpack("<I", payload[12:16])[0]
        return axes, buttons

    def latest(self):
        with self.lock:
            return self.report, self.report_time

    def wait_newer(self, since, timeout=1.0):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            raw, t = self.latest()
            if t > since:
                return self.decode(raw), t
            time.sleep(0.002)
        raise TimeoutError("HID report did not update")

    def rate_hz(self, window=1.0):
        now = time.monotonic()
        with self.lock:
            ts = [t for t in self.times if now - t <= window]
        if len(ts) < 2:
            return 0.0
        return (len(ts) - 1) / (ts[-1] - ts[0])

    def close(self):
        self.stop = True
        try:
            self.k32.CloseHandle(self.h)
        except Exception:
            pass


# ---------------------------------------------------------------------------
# Pico CDC CLI
# ---------------------------------------------------------------------------

class PicoCli:
    def __init__(self, port=None):
        import serial
        from serial.tools import list_ports
        if port is None:
            for p in list_ports.comports():
                if p.vid == 0x1209 and p.pid == 0x0001:
                    port = p.device
                    break
        if port is None:
            raise RuntimeError("Pico CDC port (VID 1209:0001) not found")
        self.port = port
        self.ser = serial.Serial(port, 115200, timeout=0.05, write_timeout=1.0)
        # The CDC interface shares the USB device with HID; after a reset the
        # first write may be eaten, so retry one ping.
        for _ in range(3):
            try:
                if self.ping():
                    break
            except Exception:
                pass
            time.sleep(0.2)

    def _readline(self, timeout=1.0):
        deadline = time.monotonic() + timeout
        out = b""
        while time.monotonic() < deadline:
            line = self.ser.readline()
            if line:
                out += line
                if out.endswith(b"\n"):
                    break
        return out.decode("utf-8", "replace").strip()

    def cmd(self, text: str, timeout=1.0):
        self.ser.reset_input_buffer()
        self.ser.write((text + "\n").encode())
        return self._readline(timeout)

    def json(self, text: str, timeout=1.0):
        for _ in range(2):
            line = self.cmd(text, timeout)
            for candidate in [line] + line.splitlines():
                candidate = candidate.strip()
                if candidate.startswith("{"):
                    try:
                        return json.loads(candidate)
                    except json.JSONDecodeError:
                        pass
            time.sleep(0.05)
        raise RuntimeError(f"no JSON reply to {text!r}: {line!r}")

    def ping(self):
        return self.json("app ping", 1.0).get("type") == "pong"

    def close(self):
        try:
            self.ser.close()
        except Exception:
            pass


# ---------------------------------------------------------------------------
# CRSF simulator thread
# ---------------------------------------------------------------------------

class Sim:
    def __init__(self, port, rate_hz=150.0):
        import serial
        self.ser = serial.Serial(port, 420000, bytesize=8, parity="N", stopbits=1, timeout=0, write_timeout=0.5)
        self.lock = threading.Lock()
        self.ch = [CRSF_CENTER] * 16
        self.mode = "good"   # good | badcrc | silent | noisy_good
        self.rate_hz = rate_hz
        self.rf = None       # None or (rssi, lq, snr) for LinkStatistics frames
        self.frames = 0
        self.stop = False
        self.thread = threading.Thread(target=self._run, daemon=True)
        self.thread.start()

    def set_channels(self, ch):
        with self.lock:
            self.ch = list(ch)

    def set_channel(self, idx, val):
        with self.lock:
            self.ch[idx] = val

    def set_mode(self, mode):
        with self.lock:
            self.mode = mode

    def set_rate(self, hz):
        with self.lock:
            self.rate_hz = hz

    def set_rf(self, rssi=None, lq=0, snr=0):
        with self.lock:
            self.rf = None if rssi is None else (rssi, lq, snr)

    def _run(self):
        # perf_counter, not monotonic: time.monotonic() on Windows is
        # GetTickCount64 (15.6 ms resolution) and would cap the stream at ~64 Hz.
        nxt = time.perf_counter()
        while not self.stop:
            with self.lock:
                rate = self.rate_hz
                mode = self.mode
                ch = list(self.ch)
                rf = self.rf
            period = 1.0 / rate
            now = time.perf_counter()
            if now < nxt:
                time.sleep(min(nxt - now, 0.002))
                continue
            nxt += period
            if nxt < now:
                nxt = now + period
            if mode == "silent":
                continue
            frame = rc_frame(ch)
            if mode == "badcrc":
                frame = frame[:-1] + bytes([frame[-1] ^ 0x5A])
            elif mode == "noisy_good":
                frame = bytes([0x00, 0xFF, 0xC8, 0xFF, 0x12]) + frame
            try:
                self.ser.write(frame)
                if rf is not None:
                    self.ser.write(link_stats_frame(*rf))
            except Exception:
                pass
            self.frames += 1

    def close(self):
        self.stop = True
        time.sleep(0.05)
        try:
            self.ser.close()
        except Exception:
            pass


# ---------------------------------------------------------------------------
# Assertions
# ---------------------------------------------------------------------------

class Results:
    def __init__(self):
        self.rows = []

    def check(self, name, ok, detail=""):
        self.rows.append((name, bool(ok), detail))
        print(f"[{'PASS' if ok else 'FAIL'}] {name}" + (f"  -- {detail}" if detail else ""))
        return ok

    def summary(self):
        passed = sum(1 for _, ok, _ in self.rows if ok)
        print(f"\n{passed}/{len(self.rows)} checks passed")
        return passed == len(self.rows)


def wait_pico_ready(timeout=20.0):
    """Wait for the CDC port to disappear/reappear after a reboot and answer."""
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        try:
            p = PicoCli(None)
            if p.ping():
                return p
            p.close()
        except Exception as e:  # port not there yet / reset in progress
            last = e
        time.sleep(0.3)
    raise RuntimeError(f"Pico CDC did not come back: {last}")


def wait_hid(timeout=20.0):
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        try:
            h = HidReader()
            t0 = time.monotonic()
            while time.monotonic() - t0 < 2.0:
                raw, _ = h.latest()
                if raw:
                    return h
                time.sleep(0.05)
            h.close()
        except Exception as e:
            last = e
        time.sleep(0.2)
    raise RuntimeError(f"HID device did not come back: {last}")


def run_tests(sim_port, pico_port, selftest_only=False):
    r = Results()

    # --- pure encoder self-tests ---
    if selftest_only:
        r.check("crc8 zero-payload vector == 239", crc8(bytes([0x16]) + bytes(22)) == 239)
        chs = [0, 172, 992, 1811, 2047, 1234] + [i * 37 & 0x7FF for i in range(10)]
        r.check("pack/unpack roundtrip", unpack_channels(pack_channels(chs)) == chs)
        r.check("packed payload is 22 bytes", len(pack_channels(chs)) == 22)
        f = rc_frame(chs)
        r.check("frame is 26 bytes, addr C8, len 24, type 16",
                len(f) == 26 and f[0] == 0xC8 and f[1] == 24 and f[2] == 0x16)
        r.check("frame crc valid", crc8(f[2:25]) == f[25])
        ls = link_stats_frame(72, 90, -6)
        r.check("link stats frame: 14 bytes, addr C8, len 12, type 14, rssi/lq/snr, crc",
                len(ls) == 14 and ls[0] == 0xC8 and ls[1] == 12 and ls[2] == 0x14
                and ls[3] == 72 and ls[5] == 90 and ls[6] == 0xFA
                and crc8(ls[2:13]) == ls[13])
        r.check("expected_axis matches C++ semantics",
                expected_axis(994) == 0 and expected_axis(995) == 159
                and expected_axis(1811) == 32767 and expected_axis(172) == -32767
                and expected_axis(1401) == 16383 and expected_axis(581) == -16403)
        return r.summary()

    pico = PicoCli(pico_port)
    hid = HidReader()
    sim = Sim(sim_port)
    print(f"pico CDC: {pico.port}, hid: {hid.path.split('#')[1]}, sim: {sim_port} @ 420000")

    def neutral():
        sim.set_channels([CRSF_CENTER] * 16)

    def settle(ms=180):
        time.sleep(ms / 1000.0)

    # Start from saved factory defaults: a config left by the user (or by an
    # interrupted earlier run) must not leak into the checks below.
    pico.json("app reset")
    pico.json("app save")

    # ---------------------------------------------------------------- 1
    print("\n== 1. neutral stream: link up, 1 kHz HID ==")
    neutral(); sim.set_rate(150); sim.set_mode("good")
    settle(500)
    st = pico.json("app get status")
    m = pico.json("app get map")  # keep CLI busy during a stream as well
    r.check("status link_active", st.get("link_active") is True, str(st))
    r.check("last_packet_age_ms small", 0 <= st.get("last_packet_age_ms", 9999) <= 50,
            f"{st.get('last_packet_age_ms')} ms")
    p1 = st.get("packets", 0)
    r.check("packets counted", p1 > 20, f"packets={p1}")
    r.check("map JSON valid", m.get("type") == "map" and len(m.get("axes", [])) == 6
            and len(m.get("buttons", [])) == 16)
    settle(400)
    # Device HID metrics describe the last completed 1 s window. Right after a
    # boot/reset or a host-side HID poll hiccup (Windows delivering reports in
    # 15.6 ms batches, a stall while the host opens the device) that window can
    # contain one ~20 ms stall; wait for a clean steady-state window instead of
    # judging the first one.
    t_clean = time.monotonic()
    st2 = pico.json("app get status")
    while (time.monotonic() - t_clean < 5.0
           and (st2.get("hid_missed_ticks", 99) != 0 or st2.get("hid_jitter_max_us", 99999) >= 1500)):
        time.sleep(0.15)
        st2 = pico.json("app get status")
    clean_in_ms = (time.monotonic() - t_clean) * 1000.0
    r.check("packets keep increasing", st2.get("packets", 0) > p1, f"{p1} -> {st2.get('packets')}")
    axes, buttons = hid.decode()
    r.check("HID neutral axes all 0", axes == [0] * 6, str(axes))
    r.check("HID neutral buttons 0", buttons == 0, hex(buttons))
    rate = hid.rate_hz(1.0)
    r.check("HID host rate ~1000 Hz", 930 <= rate <= 1070, f"{rate:.1f} Hz")
    r.check("device hid_hz = 1000", 950 <= st2.get("hid_hz", 0) <= 1050, str(st2.get("hid_hz")))
    r.check("device missed ticks 0 (steady-state window)",
            st2.get("hid_missed_ticks", 99) == 0,
            f"{st2.get('hid_missed_ticks')} (clean window after {clean_in_ms:.0f} ms)")
    r.check("device jitter_max < 1500 us (steady-state window)",
            st2.get("hid_jitter_max_us", 99999) < 1500, f"{st2.get('hid_jitter_max_us')} us")

    # ---------------------------------------------------------------- 2
    print("\n== 2. axis mapping: full sweep on every axis ==")
    for axis in range(6):
        for raw, sign in ((1811, 1), (172, -1)):
            since = time.monotonic()
            neutral(); sim.set_channel(axis, raw)
            settle(120)
            axes, buttons = hid.decode()
            exp = [0] * 6
            exp[axis] = sign * 32767
            r.check(f"ch{axis} raw={raw} -> axis{axis}={sign*32767}", axes == exp and buttons == 0,
                    f"got {axes}")
    neutral(); settle(150)

    # ---------------------------------------------------------------- 3
    print("\n== 3. deadband / scaling parity ==")
    for raw, exp in ((991, 0), (992, 0), (988, 0), (994, 0), (995, 159), (1401, 16383),
                     (987, -160), (581, -16403), (0, -32767), (2047, 32767)):
        neutral(); sim.set_channel(0, raw)
        settle(120)
        axes, _ = hid.decode()
        r.check(f"raw={raw} -> X={exp}", axes[0] == exp, f"got {axes[0]}")

    # ---------------------------------------------------------------- 4
    print("\n== 4. buttons: threshold and duplicated CH7..CH12 ==")
    cases = [
        ("none at threshold 1500", {6: 1500}, 0),
        ("CH7=1501 -> bits 0,10", {6: 1501}, (1 << 0) | (1 << 10)),
        ("CH8=1800 -> bits 1,11", {7: 1800}, (1 << 1) | (1 << 11)),
        ("CH9=1800 -> bits 2,12", {8: 1800}, (1 << 2) | (1 << 12)),
        ("CH10=1800 -> bits 3,13", {9: 1800}, (1 << 3) | (1 << 13)),
        ("CH11=1800 -> bits 4,14", {10: 1800}, (1 << 4) | (1 << 14)),
        ("CH12=1800 -> bits 5,15", {11: 1800}, (1 << 5) | (1 << 15)),
        ("CH13=1800 -> bit 6 only", {12: 1800}, 1 << 6),
        ("CH14=1800 -> bit 7 only", {13: 1800}, 1 << 7),
        ("CH15=1800 -> bit 8 only", {14: 1800}, 1 << 8),
        ("CH16=1800 -> bit 9 only", {15: 1800}, 1 << 9),
        ("all sticks high; gas low is not a button", None, 0),
    ]
    for name, chs, exp_btn in cases:
        neutral(); settle(100)
        if chs is None:
            ch = [CRSF_CENTER] * 16; ch[2] = 172
            for i in range(6, 16):
                ch[i] = CRSF_CENTER
            ch[2] = 172
            sim.set_channels(ch)
        else:
            for k, v in chs.items():
                sim.set_channel(k, v)
        settle(130)
        axes, btn = hid.decode()
        r.check(name, btn == exp_btn, f"got {btn:#06x}, axes={axes}")

    # ---------------------------------------------------------------- 5
    print("\n== 5. raw channels telemetry (app get channels) ==")
    pat = [300 + i * 100 for i in range(16)]
    sim.set_channels(pat); settle(200)
    try:
        chn = pico.json("app get channels")
        r.check("app get channels echoes 16 raw values", chn.get("channels") == pat,
                f"got {chn.get('channels')}")
        r.check("channels reply has no missing tail", str(chn).rstrip().endswith("}"))
    except Exception as e:
        r.check("app get channels echoes 16 raw values", False, str(e))
    neutral(); settle(150)

    # ---------------------------------------------------------------- 6
    print("\n== 6. bad CRC frames are rejected ==")
    sim.set_mode("badcrc"); settle(120)
    b0 = pico.json("app get status").get("packets", 0)
    settle(320)
    st = pico.json("app get status")
    r.check("packets do not grow on bad CRC", st.get("packets", 0) == b0,
            f"{b0} -> {st.get('packets')}")
    settle(400)  # total > 500 ms since last good frame
    st = pico.json("app get status")
    r.check("link_active false after >500 ms bad CRC", st.get("link_active") is False, str(st))
    r.check("last_packet_age_ms >= 500", st.get("last_packet_age_ms", 0) >= 500,
            f"{st.get('last_packet_age_ms')} ms")
    axes, btn = hid.decode()
    r.check("HID failsafe while bad CRC", axes == [0, 0, -32767, 0, 0, 0] and btn == 0, str(axes))
    since = time.monotonic()
    sim.set_mode("good"); settle(180)
    st = pico.json("app get status")
    r.check("recovery: link_active true again", st.get("link_active") is True, str(st))
    r.check("recovery: packets grow", st.get("packets", 0) > b0, f"{st.get('packets')}")
    axes, btn = hid.decode()
    r.check("recovery: HID neutral", axes == [0] * 6 and btn == 0, str(axes))

    # ---------------------------------------------------------------- 7
    print("\n== 7. failsafe after silence, recovery on resume ==")
    sim.set_channel(0, 1811); sim.set_channel(2, 1811); settle(150)
    axes, _ = hid.decode()
    r.check("before silence X=32767, Z=32767", axes[0] == 32767 and axes[2] == 32767, str(axes))
    sim.set_mode("silent")
    settle(250)
    axes, _ = hid.decode()
    r.check("at ~250 ms silence link still active", axes[0] == 32767 and axes[2] == 32767, str(axes))
    settle(400)  # total > 500 ms
    st = pico.json("app get status")
    r.check("status link_active false in failsafe", st.get("link_active") is False,
            f"packets={st.get('packets')} age={st.get('last_packet_age_ms')}ms")
    axes, btn = hid.decode()
    r.check("HID failsafe [0,0,-32767,0,0,0], buttons 0",
            axes == [0, 0, -32767, 0, 0, 0] and btn == 0, f"got {axes}, btn={btn}")
    since = time.monotonic()
    sim.set_mode("good"); settle(200)
    st = pico.json("app get status")
    axes, _ = hid.decode()
    r.check("resume: link_active true", st.get("link_active") is True, "")
    r.check("resume: X=32767, Z=32767 back", axes[0] == 32767 and axes[2] == 32767, str(axes))
    neutral(); settle(150)

    # ---------------------------------------------------------------- 8
    print("\n== 8. garbage/noise before frames: resync ==")
    sim.set_mode("noisy_good"); settle(400)
    st = pico.json("app get status")
    axes, btn = hid.decode()
    r.check("noisy stream: link_active true", st.get("link_active") is True, str(st))
    r.check("noisy stream: HID neutral", axes == [0] * 6 and btn == 0, str(axes))
    r.check("noisy stream: packets counted", st.get("packets", 0) > 10, str(st.get("packets")))
    sim.set_mode("good")

    # ---------------------------------------------------------------- 9
    print("\n== 9. stream rate independence (50 Hz and 250 Hz) ==")
    for hz in (50, 250):
        neutral(); sim.set_rate(hz); settle(700)
        st = pico.json("app get status")
        r.check(f"{hz} Hz stream keeps link active", st.get("link_active") is True, str(st))
    sim.set_rate(150); settle(150)

    # ---------------------------------------------------------------- 10
    print("\n== 10. final CLI sanity + HID rate ==")
    r.check("app ping still works", pico.ping())
    proto = pico.json("app get proto")
    r.check("proto version is fork 0.2.0-fork", proto.get("version") == "0.2.0-fork", str(proto))
    st = pico.json("app get status")
    rate = hid.rate_hz(1.0)
    r.check("HID rate still ~1000 Hz after all tests", 930 <= rate <= 1070, f"{rate:.1f} Hz")
    r.check("device missed ticks 0 at end", st.get("hid_missed_ticks", 99) == 0,
            str(st.get("hid_missed_ticks")))
    r.check("device hid_hz at end", 950 <= st.get("hid_hz", 0) <= 1050, str(st.get("hid_hz")))

    # ---------------------------------------------------------------- 11
    print("\n== 11. config: set / live mapping / save / reboot persistence / reset ==")
    neutral(); sim.set_mode("good"); settle(150)
    cfg0 = pico.json("app get config")
    r.check("default config shape",
            cfg0.get("type") == "config" and len(cfg0.get("axes", [])) == 6
            and len(cfg0.get("buttons", [])) == 16 and cfg0["axes"][0]["max"] == 1811
            and cfg0.get("deadband") == 4 and cfg0["buttons"][0]["ch"] == 6,
            f"seq={cfg0.get('seq')} axis0={cfg0.get('axes', [{}])[0]} db={cfg0.get('deadband')}")
    seq0 = cfg0.get("seq", 0)

    for c in ("app set axis 0 max 1500", "app set axis 0 invert 1", "app set deadband 10",
              "app set button 0 ch 9", "app set button 0 th 1600",
              "app set failsafe 750", "app set failsafe_hold 1", "app set hysteresis 25",
              "app set profile 1", "app set profile_ch 7", "app set profile_th 1650",
              "app set expo 0 2 30", "app set expo 1 5 100"):
        rep = pico.json(c)
        r.check(f"setter accepted: {c}", rep.get("type") == "ok", str(rep))
    cfg1 = pico.json("app get config")
    a0 = cfg1.get("axes", [{}])[0]
    b0 = cfg1.get("buttons", [{}])[0]
    r.check("config reflects setters",
            a0.get("max") == 1500 and a0.get("invert") is True and cfg1.get("deadband") == 10
            and b0.get("ch") == 9 and b0.get("th") == 1600
            and cfg1.get("failsafe_ms") == 750 and cfg1.get("failsafe_hold") is True
            and cfg1.get("button_hysteresis") == 25
            and cfg1.get("profile") == 1 and cfg1.get("profile_ch") == 7
            and cfg1.get("profile_th") == 1650
            and cfg1.get("expo0") == [0, 0, 30, 0, 0, 0]
            and cfg1.get("expo1") == [0, 0, 0, 0, 0, 100], str(cfg1))
    r.check("map json reflects setters", pico.json("app get map").get("axes", [{}])[0].get("max") == 1500)

    bad = pico.json("app set axis 0 min 1600")  # min >= max 1500
    r.check("invalid min>=max rejected", bad.get("type") == "error", str(bad))
    bad = pico.json("app set axis 9 max 1000")
    r.check("invalid axis index rejected", bad.get("type") == "error", str(bad))
    bad = pico.json("app set button 99 ch 3")
    r.check("invalid button index rejected", bad.get("type") == "error", str(bad))

    # live HID mapping: ch0=1811 clamps to 1500 -> +32767 -> inverted -> -32767; CH10 (idx 9) -> button 0
    neutral(); sim.set_channel(0, 1811); sim.set_channel(9, 1700); settle(180)
    axes, btn = hid.decode()
    r.check("live config: ch0 1811 -> X=-32767 (clamp+invert)", axes[0] == -32767, str(axes))
    r.check("live config: button0 moved to CH10 (idx 9)", btn == 0x2009, f"{btn:#06x}")
    neutral(); settle(150)

    saved = pico.json("app save")
    r.check("app save ok, seq increments by 1",
            saved.get("saved") is True and saved.get("seq") == seq0 + 1, str(saved))

    print("-- rebooting Pico (app reboot) --")
    pico.cmd("app reboot")
    pico.close(); hid.close()
    time.sleep(0.6)
    pico = wait_pico_ready()
    hid = wait_hid()
    sim.set_mode("good"); neutral(); settle(500)

    cfg2 = pico.json("app get config")
    a0 = cfg2.get("axes", [{}])[0]
    b0 = cfg2.get("buttons", [{}])[0]
    r.check("config persisted across reboot",
            a0.get("max") == 1500 and a0.get("invert") is True and cfg2.get("deadband") == 10
            and b0.get("ch") == 9 and b0.get("th") == 1600
            and cfg2.get("failsafe_ms") == 750 and cfg2.get("failsafe_hold") is True
            and cfg2.get("button_hysteresis") == 25 and cfg2.get("profile") == 1
            and cfg2.get("profile_ch") == 7 and cfg2.get("profile_th") == 1650
            and cfg2.get("expo0") == [0, 0, 30, 0, 0, 0]
            and cfg2.get("expo1") == [0, 0, 0, 0, 0, 100],
            f"{a0}, {b0}, db={cfg2.get('deadband')}")
    r.check("seq persisted across reboot", cfg2.get("seq") == saved.get("seq"),
            f"{cfg2.get('seq')} vs {saved.get('seq')}")

    sim.set_channel(0, 1811); sim.set_channel(9, 1700); settle(250)
    axes, btn = hid.decode()
    r.check("HID after reboot uses saved config",
            axes[0] == -32767 and btn == 0x2009, f"axes={axes}, btn={btn:#06x}")
    neutral(); settle(150)

    rst = pico.json("app reset")
    r.check("app reset ok", rst.get("type") == "ok", str(rst))
    saved2 = pico.json("app save")
    r.check("saving defaults after reset ok, seq increments",
            saved2.get("saved") is True and saved2.get("seq") == saved.get("seq") + 1, str(saved2))
    cfg3 = pico.json("app get config")
    a0 = cfg3.get("axes", [{}])[0]
    b0 = cfg3.get("buttons", [{}])[0]
    r.check("reset restores defaults in RAM",
            a0.get("max") == 1811 and a0.get("invert") is False and cfg3.get("deadband") == 4
            and b0.get("ch") == 6 and b0.get("th") == 1500
            and cfg3.get("version") == 4 and cfg3.get("failsafe_ms") == 500
            and cfg3.get("failsafe_hold") is False and cfg3.get("button_hysteresis") == 0
            and cfg3.get("profile") == 0 and cfg3.get("profile_ch") == 16
            and cfg3.get("profile_th") == 1500 and cfg3.get("expo0") == [0] * 6
            and cfg3.get("expo1") == [0] * 6, str(a0))

    sim.set_channel(0, 1811); settle(220)
    axes, btn = hid.decode()
    r.check("HID default mapping after reset (X=32767)", axes[0] == 32767 and btn == 0,
            f"axes={axes}, btn={btn:#06x}")
    neutral(); settle(150)

    # ---------------------------------------------------------------- 12
    print("\n== 12. serialpassthrough: raw CDC <-> UART, baud change, watchdog, exit ==")

    def read_n(ser, n, timeout=1.5):
        out = b""
        end = time.monotonic() + timeout
        while len(out) < n and time.monotonic() < end:
            chunk = ser.read(n - len(out))
            if chunk:
                out += chunk
        return out

    err = pico.json("serialpassthrough bogus")
    r.check("bad baud rejected, CLI still in gamepad mode", err.get("type") == "error", str(err))
    err = pico.json("serialpassthrough 50")
    r.check("out-of-range baud rejected", err.get("type") == "error", str(err))

    sim.set_mode("silent"); settle(200)
    sim.ser.timeout = 0.02
    sim.ser.reset_input_buffer(); pico.ser.reset_input_buffer()
    reply = pico.cmd("serialpassthrough 420000")
    r.check("serialpassthrough 420000 -> upstream text reply",
            reply == "Entering Passthrough mode...", repr(reply))
    settle(120)
    sim.ser.reset_input_buffer(); pico.ser.reset_input_buffer()

    pat_uc = bytes([0xAA, 0x55, 0x00, 0xFF, 0x0D, 0x0A, 0x7F, 0x80]) + b"UART->CDC" + bytes(range(48))
    sim.ser.write(pat_uc)
    got_uc = read_n(pico.ser, len(pat_uc))
    r.check("UART -> CDC raw, 8-bit transparent", got_uc == pat_uc,
            f"sent {len(pat_uc)}, got {len(got_uc)}: {got_uc[:24].hex()}")

    pat_cu = bytes([0x01, 0x02, 0x7F, 0x80, 0x00, 0xFF, 0x1B, 0x0A]) + b"CDC->UART" + bytes(range(48))
    pico.ser.write(pat_cu)
    got_cu = read_n(sim.ser, len(pat_cu))
    r.check("CDC -> UART raw, 8-bit transparent", got_cu == pat_cu,
            f"sent {len(pat_cu)}, got {len(got_cu)}: {got_cu[:24].hex()}")

    settle(700)  # CRSF parser is bypassed -> HID must fall back to failsafe
    axes, btn = hid.decode()
    rate = hid.rate_hz(0.5)
    r.check("during passthrough HID keeps streaming failsafe",
            axes == [0, 0, -32767, 0, 0, 0] and btn == 0, f"axes={axes}, btn={btn:#x}")
    r.check("HID stays ~1 kHz during passthrough", 900 <= rate <= 1100, f"{rate:.1f} Hz")

    # Upstream watchdog: after traffic has flowed, 5 s of silence reboots to gamepad.
    # Watch the HID report stream stop (MCU reset) without touching the CDC port.
    live = bytes([0x55, 0xAA, 0x01, 0x02, 0x03, 0x04]) + b"idle-watchdog"
    sim.ser.write(live)
    r.check("pre-watchdog marker reaches CDC", read_n(pico.ser, len(live)) == live)
    t_marker = time.monotonic()
    last_rt = hid.report_time
    last_change = t_marker
    stop_seen = False
    while time.monotonic() - t_marker < 9.0:
        time.sleep(0.05)
        cur = hid.report_time
        if cur != last_rt:
            last_rt = cur
            last_change = time.monotonic()
        elif time.monotonic() - last_change > 0.4:
            stop_seen = True
            break
    elapsed = last_change - t_marker
    r.check("idle watchdog reboots ~5 s after last byte",
            stop_seen and 4.3 <= elapsed <= 7.0, f"stop_seen={stop_seen}, {elapsed:.2f} s")

    pico.close(); hid.close()
    pico = wait_pico_ready()
    hid = wait_hid()
    sim.set_mode("good"); neutral(); settle(500)
    st = pico.json("app get status")
    axes, btn = hid.decode()
    r.check("after passthrough reboot: gamepad CLI + CRSF link restored",
            st.get("link_active") is True and st.get("proto") == "0.2.0-fork"
            and 0 <= st.get("last_packet_age_ms", 9999) <= 80, str(st))
    r.check("after passthrough reboot: HID live and neutral", axes == [0] * 6 and btn == 0,
            f"{axes}, {btn:#x}")

    # 12b: Betaflight-style two-arg form with a non-default baud rate.
    sim.set_mode("silent"); settle(200)
    sim.ser.reset_input_buffer(); pico.ser.reset_input_buffer()
    reply = pico.cmd("serialpassthrough 0 115200")
    r.check("serialpassthrough <port> <baud> accepted",
            reply == "Entering Passthrough mode...", repr(reply))
    sim.ser.baudrate = 115200
    settle(120)
    sim.ser.reset_input_buffer(); pico.ser.reset_input_buffer()

    pat_uc2 = bytes([0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77]) + b"at-115200-up" + bytes(range(40))
    sim.ser.write(pat_uc2)
    got_uc2 = read_n(pico.ser, len(pat_uc2))
    r.check("115200 UART -> CDC exact", got_uc2 == pat_uc2,
            f"got {len(got_uc2)}/{len(pat_uc2)}: {got_uc2[:24].hex()}")

    pat_cu2 = bytes([0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]) + b"at-115200-down" + bytes(range(40))
    pico.ser.write(pat_cu2)
    got_cu2 = read_n(sim.ser, len(pat_cu2))
    r.check("115200 CDC -> UART exact", got_cu2 == pat_cu2,
            f"got {len(got_cu2)}/{len(pat_cu2)}: {got_cu2[:24].hex()}")

    # Exit path: host closes CDC (DTR drop / read error) -> immediate reboot.
    t0 = time.monotonic()
    pico.close()
    pico = wait_pico_ready(timeout=10.0)
    exit_s = time.monotonic() - t0
    r.check("closing CDC exits passthrough back to gamepad (<3 s)", exit_s < 3.0, f"{exit_s:.2f} s")

    sim.ser.baudrate = 420000
    sim.ser.timeout = 0
    neutral(); settle(300)
    hid.close()
    hid = wait_hid()
    sim.set_mode("good"); settle(500)
    st = pico.json("app get status")
    axes, btn = hid.decode()
    r.check("after DTR exit: normal CRSF + HID restored",
            st.get("link_active") is True and 0 <= st.get("last_packet_age_ms", 9999) <= 80
            and axes == [0] * 6 and btn == 0,
            f"link={st.get('link_active')} age={st.get('last_packet_age_ms')} axes={axes} btn={btn:#x}")

    # ---------------------------------------------------------------- 13
    print("\n== 13. PT1 smoothing: CLI, step response, flash persistence, live toggle ==")

    st = pico.json("app get status")
    r.check("status reports defaults (smoothing off, 50 Hz, deadband 4, failsafe 500 ms)",
            st.get("smoothing") is False and st.get("cutoff_hz") == 50.0
            and st.get("deadband") == 4 and st.get("failsafe_ms") == 500
            and st.get("failsafe_hold") is False and st.get("button_hysteresis") == 0
            and st.get("profile") == 0 and st.get("profile_ch") == 16
            and st.get("profile_th") == 1500 and st.get("profile_active") == 0
            and st.get("expo0") == [0] * 6 and st.get("expo1") == [0] * 6, str(st))
    cfg = pico.json("app get config")
    r.check("config reports smoothing defaults (off, 50.0) and v4 fields",
            cfg.get("smoothing") is False and cfg.get("cutoff_hz") == 50.0
            and cfg.get("version") == 4 and cfg.get("failsafe_ms") == 500
            and cfg.get("failsafe_hold") is False and cfg.get("button_hysteresis") == 0
            and cfg.get("profile") == 0 and cfg.get("profile_ch") == 16
            and cfg.get("profile_th") == 1500 and cfg.get("expo0") == [0] * 6
            and cfg.get("expo1") == [0] * 6,
            f"v={cfg.get('version')} s={cfg.get('smoothing')} c={cfg.get('cutoff_hz')}")
    seq_before = cfg.get("seq", 0)

    bad = pico.json("app set cutoff 0")
    r.check("cutoff 0 rejected", bad.get("type") == "error", str(bad))
    bad = pico.json("app set cutoff 5000")
    r.check("cutoff 5000 rejected (range 0.1..1000)", bad.get("type") == "error", str(bad))
    bad = pico.json("app set smoothing maybe")
    r.check("bad smoothing value rejected", bad.get("type") == "error", str(bad))

    rep = pico.cmd("set cutoff 5")
    r.check("legacy 'set cutoff 5' text reply", rep == "Cutoff: 5.0 Hz", repr(rep))
    rep = pico.cmd("set smoothing on")
    r.check("legacy 'set smoothing on' text reply", rep == "Smoothing: ON", repr(rep))
    st = pico.json("app get status")
    r.check("status reflects smoothing on @ 5 Hz",
            st.get("smoothing") is True and abs(st.get("cutoff_hz", 0) - 5.0) < 0.01, str(st))
    cfg = pico.json("app get config")
    r.check("config reflects smoothing on @ 5 Hz",
            cfg.get("smoothing") is True and abs(cfg.get("cutoff_hz", 0) - 5.0) < 0.01,
            f"s={cfg.get('smoothing')} c={cfg.get('cutoff_hz')}")

    def sample_step(axis_idx, raw, duration_ms=200, step_ms=12):
        neutral(); settle(700)  # let a 5 Hz filter settle back to zero
        vals = []
        sim.set_channel(axis_idx, raw)
        t0 = time.monotonic()
        while (time.monotonic() - t0) * 1000.0 < duration_ms:
            ax, _ = hid.decode()
            vals.append(ax[axis_idx])
            time.sleep(step_ms / 1000.0)
        return vals

    pos = sample_step(0, 1811)
    pos_mid = [v for v in pos if 0 < v < 32767]
    r.check("PT1 step up: many intermediate HID values, not an instant jump",
            len(pos_mid) >= 5 and max(pos) < 32767 and pos[-1] > 20000,
            f"n={len(pos_mid)} first={pos[:4]} last={pos[-1]}")
    r.check("PT1 step up: output rises monotonically",
            all(b >= a for a, b in zip(pos, pos[1:])), str(pos[:12]))
    settle(900)
    axes, _ = hid.decode()
    r.check("PT1 step up: settles at full scale after ~1 s",
            axes[0] in (32766, 32767), f"X={axes[0]}")

    neg = sample_step(0, 172)
    neg_mid = [v for v in neg if -32767 < v < 0]
    r.check("PT1 step down: many intermediate values, monotonic, not instant",
            len(neg_mid) >= 5 and min(neg) > -32767 and neg[-1] < -20000
            and all(b <= a for a, b in zip(neg, neg[1:])),
            f"n={len(neg_mid)} first={neg[:4]} last={neg[-1]}")
    settle(900)
    axes, _ = hid.decode()
    r.check("PT1 step down: settles at full negative scale",
            axes[0] in (-32767, -32766), f"X={axes[0]}")

    neutral(); settle(100)
    saved = pico.json("app save")
    r.check("app save with smoothing on @ 5 Hz increments seq",
            saved.get("saved") is True and saved.get("seq") == seq_before + 1, str(saved))

    print("-- rebooting Pico to verify smoothing persistence (app reboot) --")
    pico.cmd("app reboot")
    pico.close(); hid.close()
    time.sleep(0.6)
    pico = wait_pico_ready()
    hid = wait_hid()
    sim.set_mode("good"); neutral(); settle(500)

    cfg2 = pico.json("app get config")
    r.check("smoothing on @ 5 Hz persisted across reboot",
            cfg2.get("smoothing") is True and abs(cfg2.get("cutoff_hz", 0) - 5.0) < 0.01
            and cfg2.get("seq") == saved.get("seq"),
            f"s={cfg2.get('smoothing')} c={cfg2.get('cutoff_hz')} seq={cfg2.get('seq')}")

    neutral(); settle(100)
    sim.set_channel(0, 1811); settle(30)
    axes, _ = hid.decode()
    r.check("after reboot: HID uses saved smoothing (intermediate at 30 ms)",
            0 < axes[0] < 28000, str(axes))
    settle(900)
    axes, _ = hid.decode()
    r.check("after reboot: smoothed step reaches full scale", axes[0] in (32766, 32767), f"X={axes[0]}")

    # Disable smoothing live: the next step must be immediate full scale.
    neutral(); settle(700)
    rep = pico.json("app set smoothing 0")
    r.check("app set smoothing 0 accepted", rep.get("type") == "ok", str(rep))
    st = pico.json("app get status")
    r.check("status smoothing false after live toggle",
            st.get("smoothing") is False and abs(st.get("cutoff_hz", 0) - 5.0) < 0.01, str(st))
    neutral(); settle(60)
    sim.set_channel(0, 1811); settle(80)
    axes, _ = hid.decode()
    r.check("smoothing off: step is instant full scale (32767/32766 parity)",
            axes[0] in (32767, 32766), str(axes))

    rep = pico.json("app set cutoff 50")
    r.check("app set cutoff 50 accepted", rep.get("type") == "ok", str(rep))
    st = pico.json("app get status")
    r.check("status cutoff 50.0 after app set", abs(st.get("cutoff_hz", 0) - 50.0) < 0.01, str(st))
    rst = pico.json("app reset")
    saved2 = pico.json("app save")
    cfg3 = pico.json("app get config")
    r.check("reset restores smoothing defaults (off, 50.0) and saves",
            rst.get("type") == "ok" and saved2.get("saved") is True
            and cfg3.get("smoothing") is False and cfg3.get("cutoff_hz") == 50.0,
            f"s={cfg3.get('smoothing')} c={cfg3.get('cutoff_hz')} saved={saved2}")
    neutral(); settle(150)

    # ---------------------------------------------------------------- 14
    print("\n== 14. upstream extended status, RF LinkStatistics, telemetry subscription ==")
    sim.set_mode("good"); sim.set_rate(150); neutral()
    pat2 = [300 + i * 100 for i in range(16)]
    sim.set_channels(pat2)
    sim.set_rf(72, 90, -6)
    settle(1300)
    st = pico.json("app get status")
    upstream_keys = (
        "type", "proto", "uptime_ms", "mode", "link_active", "packet_rate_hz",
        "last_packet_age_ms", "link_quality_pct", "rf_stats_valid", "rf_lq_pct",
        "rf_uplink_rssi_dbm", "rf_uplink_snr_db", "rf_stats_age_ms", "smoothing",
        "cutoff_hz", "deadband", "loop0_hz", "loop1_hz", "process_avg_us",
        "process_p95_us", "process_max_us", "transport_overflow",
        "transport_max_buffered", "mem_free",
    )
    missing = sorted(k for k in upstream_keys if k not in st)
    r.check("status includes all 24 upstream companion keys", not missing, f"missing={missing}")
    r.check("status keeps fork metrics (packets, hid_*)",
            all(k in st for k in ("packets", "hid_hz", "hid_jitter_max_us", "hid_missed_ticks")),
            str(sorted(st.keys())))
    r.check("status mode/uptime/runtime metrics populated",
            st.get("mode") == "gamepad" and st.get("uptime_ms", 0) > 0
            and 850 <= st.get("loop0_hz", 0) <= 1150 and st.get("loop1_hz", 0) > 50
            and 0 <= st.get("process_avg_us", -1) <= st.get("process_p95_us", -1) <= st.get("process_max_us", -1) <= 5000
            and st.get("mem_free", 0) > 10000,
            f"up={st.get('uptime_ms')} loop0={st.get('loop0_hz')} loop1={st.get('loop1_hz')} "
            f"proc={st.get('process_avg_us')}/{st.get('process_p95_us')}/{st.get('process_max_us')} "
            f"mem={st.get('mem_free')}")
    ov, mb = st.get("transport_overflow"), st.get("transport_max_buffered")
    # Cumulative: a blocking flash erase can cause a UART RX overrun error,
    # so overflow may be a small non-zero count.
    r.check("status transport counters numeric",
            isinstance(ov, int) and not isinstance(ov, bool) and 0 <= ov < 1000
            and isinstance(mb, int) and not isinstance(mb, bool) and 0 < mb <= 1024,
            f"overflow={ov} max_buf={mb}")
    r.check("status packet_rate_hz ~150 at 150 Hz stream",
            110 <= st.get("packet_rate_hz", 0) <= 190, str(st.get("packet_rate_hz")))
    r.check("RF LinkStatistics parsed into status",
            st.get("rf_stats_valid") is True and st.get("rf_lq_pct") == 90
            and st.get("rf_uplink_rssi_dbm") == -72 and st.get("rf_uplink_snr_db") == -6
            and 0 <= st.get("rf_stats_age_ms", 9999) < 500,
            f"valid={st.get('rf_stats_valid')} lq={st.get('rf_lq_pct')} rssi={st.get('rf_uplink_rssi_dbm')} "
            f"snr={st.get('rf_uplink_snr_db')} age={st.get('rf_stats_age_ms')}")
    r.check("link_quality_pct follows RF LQ formula (LQ - age*0.02)",
            84 <= st.get("link_quality_pct", -1) <= 90, str(st.get("link_quality_pct")))
    st_b = pico.json("app get status")
    r.check("uptime_ms grows between queries", st_b.get("uptime_ms", 0) > st.get("uptime_ms", 0),
            f"{st.get('uptime_ms')} -> {st_b.get('uptime_ms')}")
    sim.set_rf(60, 80, -12); settle(300)
    st2 = pico.json("app get status")
    r.check("RF stats update live",
            st2.get("rf_uplink_rssi_dbm") == -60 and st2.get("rf_lq_pct") == 80
            and st2.get("rf_uplink_snr_db") == -12 and st2.get("rf_stats_valid") is True,
            f"lq={st2.get('rf_lq_pct')} rssi={st2.get('rf_uplink_rssi_dbm')} snr={st2.get('rf_uplink_snr_db')}")
    sim.set_rf(None); settle(2300)
    st3 = pico.json("app get status")
    r.check("stale RF stats invalid after 2 s: age 0, last values kept, rate-based LQ fallback",
            st3.get("rf_stats_valid") is False and st3.get("rf_stats_age_ms") == 0
            and st3.get("rf_lq_pct") == 80 and 45 <= st3.get("link_quality_pct", -1) <= 60,
            f"valid={st3.get('rf_stats_valid')} age={st3.get('rf_stats_age_ms')} "
            f"lq={st3.get('link_quality_pct')} rf_lq={st3.get('rf_lq_pct')}")
    sim.set_rf(72, 90, -6); settle(300)

    # Raw streaming helpers (must not reset the input buffer while subscribed).
    def raw_send(cmd):
        pico.ser.write((cmd + "\n").encode())

    def read_raw_lines(max_lines, timeout=2.0, stop_pred=None):
        lines, times = [], []
        buf = b""
        end = time.monotonic() + timeout
        while len(lines) < max_lines and time.monotonic() < end:
            chunk = pico.ser.read(512)
            if not chunk:
                time.sleep(0.002)
                continue
            buf += chunk
            while b"\n" in buf and len(lines) < max_lines:
                raw, buf = buf.split(b"\n", 1)
                txt = raw.decode("utf-8", "replace").strip()
                if not txt:
                    continue
                try:
                    obj = json.loads(txt)
                except json.JSONDecodeError:
                    obj = {"_raw": txt}
                lines.append(obj)
                times.append(time.monotonic())
                if stop_pred is not None and stop_pred(obj):
                    return lines, times
        return lines, times

    pico.ser.reset_input_buffer()
    raw_send("app sub telemetry 100")
    lines, ts = read_raw_lines(6, timeout=2.0)
    ack = lines[0] if lines else {}
    statuses = [o for o in lines if o.get("type") == "status"]
    status_ts = [t for o, t in zip(lines, ts) if o.get("type") == "status"]
    r.check("app sub telemetry 100 -> ack telemetry interval 100",
            ack.get("type") == "ack" and ack.get("stream") == "telemetry"
            and ack.get("interval_ms") == 100, str(ack))
    r.check("telemetry pushes status JSON with 16 raw channels",
            len(statuses) >= 4 and all(o.get("channels") == pat2 for o in statuses[:4]),
            f"n={len(statuses)} channels0={statuses[0].get('channels') if statuses else None}")
    if len(status_ts) >= 3:
        avg_ms = (status_ts[-1] - status_ts[0]) * 1000.0 / (len(status_ts) - 1)
    else:
        avg_ms = -1.0
    r.check("telemetry cadence ~100 ms (first push immediate)",
            60.0 <= avg_ms <= 150.0, f"avg={avg_ms:.1f} ms over {len(status_ts)} pushes")
    raw_send("app unsub")
    lines2, _ = read_raw_lines(80, timeout=2.0,
                               stop_pred=lambda o: o.get("type") == "ack" and o.get("stream") == "off")
    off = lines2[-1] if lines2 else {}
    r.check("app unsub -> ack stream off (pending pushes drained first)",
            off.get("type") == "ack" and off.get("stream") == "off", str(off))
    pico.ser.reset_input_buffer()
    time.sleep(0.35)
    extra = pico.ser.read(4096)
    r.check("no telemetry pushes after app unsub", extra == b"", f"{len(extra)} bytes: {extra[:80]!r}")

    def sub_interval(cmd):
        raw_send(cmd)
        ls, _ = read_raw_lines(20, timeout=1.0, stop_pred=lambda o: o.get("type") == "ack")
        a = next((o for o in ls if o.get("type") == "ack"), {})
        raw_send("app unsub")
        read_raw_lines(80, timeout=2.0,
                       stop_pred=lambda o: o.get("type") == "ack" and o.get("stream") == "off")
        pico.ser.reset_input_buffer()
        time.sleep(0.1)
        return a

    a_low = sub_interval("app sub telemetry 10")
    r.check("app sub telemetry clamps low to 50 ms", a_low.get("interval_ms") == 50, str(a_low))
    a_high = sub_interval("app sub telemetry 5000")
    r.check("app sub telemetry clamps high to 2000 ms", a_high.get("interval_ms") == 2000, str(a_high))
    st = pico.json("app get status")
    r.check("CLI responds normally after unsub", st.get("type") == "status", str(st.get("type")))

    # ---------------------------------------------------------------- 15
    print("\n== 15. upstream CLI compat: get, axis/button syntax, bulk map, defaults, auto-save ==")
    neutral(); sim.set_mode("good"); settle(150)
    rep = pico.cmd("get serialrx_provider")
    r.check("get serialrx_provider -> CRSF", rep == "serialrx_provider = CRSF", repr(rep))
    rep = pico.cmd("get something_else")
    r.check("other get -> OK", rep == "OK", repr(rep))
    rep = pico.cmd("get serialrx_provider extra")
    r.check("get line containing serialrx_provider -> CRSF", rep == "serialrx_provider = CRSF", repr(rep))

    cfg0 = pico.json("app get config")
    seq0 = cfg0.get("seq")
    rep = pico.json("app set axis 0 3")
    r.check("upstream 'app set axis 0 3' -> ack axis", rep == {"type": "ack", "set": "axis"}, str(rep))
    m = pico.json("app get map")
    cfg = pico.json("app get config")
    r.check("upstream axis updates channel only, leaves calibration untouched",
            m["axes"][0] == {"ch": 3, "min": CRSF_MIN, "max": CRSF_MAX, "invert": False}, str(m["axes"][0]))
    r.check("upstream axis auto-saves (seq +1)", cfg.get("seq") == seq0 + 1, f"{seq0} -> {cfg.get('seq')}")
    seq1 = cfg.get("seq")

    rep = pico.json("app set axis 1 ch 2")
    r.check("fork-native 'app set axis 1 ch 2' still replies ok",
            rep == {"type": "ok"}, str(rep))
    m = pico.json("app get map")
    cfg = pico.json("app get config")
    r.check("native setter updates RAM but does not auto-save",
            m["axes"][1]["ch"] == 2 and cfg.get("seq") == seq1,
            f"ch={m['axes'][1]['ch']} seq={cfg.get('seq')} vs {seq1}")

    rep = pico.json("app set button 0 4 1600")
    r.check("upstream 'app set button 0 4 1600' -> ack button",
            rep == {"type": "ack", "set": "button"}, str(rep))
    m = pico.json("app get map")
    r.check("upstream button updates channel and threshold",
            m["buttons"][0]["ch"] == 4 and m["buttons"][0]["th"] == 1600, str(m["buttons"][0]))

    bad = pico.json("app set axis 6 0")
    r.check("upstream axis idx out of range -> invalid_axis_or_channel",
            bad.get("msg") == "invalid_axis_or_channel", str(bad))
    bad = pico.json("app set axis 0 16")
    r.check("upstream axis ch out of range -> invalid_axis_or_channel",
            bad.get("msg") == "invalid_axis_or_channel", str(bad))
    bad = pico.json("app set axis 0")
    r.check("upstream axis missing channel -> bad_format", bad.get("msg") == "bad_format", str(bad))
    bad = pico.json("app set button 0 16 1500")
    r.check("upstream button ch out of range -> invalid_button_mapping",
            bad.get("msg") == "invalid_button_mapping", str(bad))
    bad = pico.json("app set button 0 4 899")
    r.check("upstream button threshold 899 rejected", bad.get("msg") == "invalid_button_mapping", str(bad))
    bad = pico.json("app set button 0 4 1901")
    r.check("upstream button threshold 1901 rejected", bad.get("msg") == "invalid_button_mapping", str(bad))
    bad = pico.json("app set button 0 4")
    r.check("upstream button missing threshold -> bad_format", bad.get("msg") == "bad_format", str(bad))

    def map_cmd(axis_ch=None, btn_ch=None, th=None, mins=None, maxs=None, invs=None, extra=None):
        axis_ch = axis_ch if axis_ch is not None else list(range(6))
        btn_ch = btn_ch if btn_ch is not None else list(BUTTON_CH)
        th = th if th is not None else [BUTTON_TH] * 16
        mins = mins if mins is not None else [CRSF_MIN] * 6
        maxs = maxs if maxs is not None else [CRSF_MAX] * 6
        invs = invs if invs is not None else [0] * 6
        parts = []
        for i in range(6):
            parts.append(f'"a{i}":{axis_ch[i]}')
        for i in range(6):
            parts.append(f'"min{i}":{mins[i]}')
        for i in range(6):
            parts.append(f'"max{i}":{maxs[i]}')
        for i in range(6):
            parts.append(f'"inv{i}":{invs[i]}')
        for i in range(16):
            parts.append(f'"b{i}":{btn_ch[i]}')
        for i in range(16):
            parts.append(f'"t{i}":{th[i]}')
        if extra:
            parts.extend(extra)
        return "app set map {" + ",".join(parts) + "}"

    def map_matches(mapj, axis_ch, btn_ch, th, mins, maxs, invs):
        ax = mapj.get("axes", [])
        bt = mapj.get("buttons", [])
        return (len(ax) == 6 and len(bt) == 16
                and [a.get("ch") for a in ax] == list(axis_ch)
                and [a.get("min") for a in ax] == list(mins)
                and [a.get("max") for a in ax] == list(maxs)
                and [bool(a.get("invert")) for a in ax] == [bool(v) for v in invs]
                and [b.get("ch") for b in bt] == list(btn_ch)
                and [b.get("th") for b in bt] == list(th))

    custom_axes = [2, 3, 4, 5, 6, 7]
    custom_mins = [200, 210, 220, 230, 240, 250]
    custom_maxs = [1700, 1710, 1720, 1730, 1740, 1750]
    custom_invs = [1, 0, 1, 0, 1, 0]
    custom_btn = list(range(16))
    custom_th = [1000 + i * 10 for i in range(16)]
    seq_before_map = pico.json("app get config").get("seq")
    c14 = map_cmd(custom_axes, custom_btn, custom_th, custom_mins, custom_maxs, custom_invs,
                  extra=['"unknown":7'])
    rep = pico.json(c14)
    r.check("app set map compact companion payload (>256 chars) -> ack map",
            rep == {"type": "ack", "set": "map"} and len(c14) > 256, f"len={len(c14)} reply={rep}")
    m = pico.json("app get map")
    r.check("app set map applies axes calibration buttons thresholds",
            map_matches(m, custom_axes, custom_btn, custom_th, custom_mins, custom_maxs, custom_invs),
            str(m))
    cfg = pico.json("app get config")
    r.check("app set map auto-saves (seq +1), keeps deadband/smoothing",
            cfg.get("seq") == seq_before_map + 1 and cfg.get("deadband") == 4
            and cfg.get("smoothing") is False,
            f"seq {seq_before_map}->{cfg.get('seq')} db={cfg.get('deadband')} s={cfg.get('smoothing')}")
    seq_after_map = cfg.get("seq")

    neutral(); sim.set_channel(0, 1200); sim.set_channel(2, 1700)
    t_apply = time.monotonic()
    axes, btn = hid.decode()
    while time.monotonic() - t_apply < 1.5 and not (axes[0] == -32767 and btn == 0x5):
        time.sleep(0.005)
        axes, btn = hid.decode()
    apply_ms = (time.monotonic() - t_apply) * 1000.0
    live_detail = f"axes={axes} btn={btn:#x} applied_in={apply_ms:.1f} ms"
    if not (axes[0] == -32767 and btn == 0x5):
        # Diagnostics: did the Pico itself still see neutral raw channels, or
        # is only the host-side HID report stale?
        try:
            chn = pico.json("app get channels")
            age_ms = (time.monotonic() - hid.report_time) * 1000.0
            live_detail += (f" pico_channels={chn.get('channels')} hid_age_ms={age_ms:.1f}"
                            f" link={chn.get('link_active')} pkts={chn.get('packets')}")
        except Exception as e:  # pragma: no cover - diagnostics only
            live_detail += f" diag_error={e!r}"
    r.check("map applied live: axis0 inverted/calibrated, buttons 0 and 2",
            axes[0] == -32767 and btn == 0x5, live_detail)
    neutral(); settle(150)

    bad = pico.json(map_cmd(mins=[1811] + [CRSF_MIN] * 5))
    r.check("app set map rejects min >= max (fork constraint)",
            bad.get("msg") == "bad_map_json", str(bad))
    bad = pico.json(map_cmd(maxs=[2048] + [CRSF_MAX] * 5))
    r.check("app set map rejects calibration > 2047 (fork flash codec)",
            bad.get("msg") == "bad_map_json", str(bad))
    bad = pico.json(map_cmd(th=[800] + [1500] * 15))
    r.check("app set map rejects threshold outside 900..1900",
            bad.get("msg") == "bad_map_json", str(bad))
    bad = pico.json("app set map not-json")
    r.check("app set map malformed JSON -> bad_map_json", bad.get("msg") == "bad_map_json", str(bad))
    r.check("rejected maps leave saved config unchanged",
            pico.json("app get config").get("seq") == seq_after_map, "")

    seq_before_def = pico.json("app get config").get("seq")
    rep = pico.json("app set defaults")
    r.check("app set defaults -> ack defaults", rep == {"type": "ack", "set": "defaults"}, str(rep))
    m = pico.json("app get map")
    cfg = pico.json("app get config")
    r.check("defaults restore mapping/buttons/thresholds, keep calibration & settings",
            map_matches(m, [0, 1, 2, 3, 4, 5], BUTTON_CH, [BUTTON_TH] * 16,
                        custom_mins, custom_maxs, custom_invs)
            and cfg.get("deadband") == 4 and cfg.get("smoothing") is False
            and abs(cfg.get("cutoff_hz", 0) - 50.0) < 0.01, str(m))
    r.check("app set defaults auto-saves (seq +1)", cfg.get("seq") == seq_before_def + 1,
            f"{seq_before_def} -> {cfg.get('seq')}")

    # ---------------------------------------------------------------- 16
    print("\n== 16. exit -> upstream 'Rebooting...' + reboot; auto-saved state persists ==")
    neutral(); settle(150)
    reply = pico.cmd("exit", 1.0)
    r.check("exit prints upstream 'Rebooting...'", reply == "Rebooting...", repr(reply))
    pico.close(); hid.close()
    time.sleep(0.6)
    pico = wait_pico_ready()
    hid = wait_hid()
    sim.set_mode("good"); neutral(); settle(500)
    cfg = pico.json("app get config")
    m = pico.json("app get map")
    r.check("auto-saved mapping/calibration/defaults persisted across exit reboot",
            cfg.get("seq") == seq_before_def + 1
            and map_matches(m, [0, 1, 2, 3, 4, 5], BUTTON_CH, [BUTTON_TH] * 16,
                            custom_mins, custom_maxs, custom_invs),
            f"seq={cfg.get('seq')} axis0={m.get('axes', [{}])[0]}")
    st = pico.json("app get status")
    axes, btn = hid.decode()
    r.check("after exit reboot: CLI + CRSF link + HID restored with saved calibration",
            st.get("link_active") is True and st.get("mode") == "gamepad"
            and axes[0] == expected_axis(CRSF_CENTER, 200, 1700, True) and btn == 0,
            f"link={st.get('link_active')} axes0={axes[0]} btn={btn:#x}")

    # ---------------------------------------------------------------- 17
    print("\n== 17. configurable failsafe timeout/hold and button hysteresis ==")
    pico.json("app reset")  # RAM factory defaults: known calibration for this section
    sim.set_mode("good"); neutral(); settle(150)
    st = pico.json("app get status")
    r.check("status reports failsafe/hysteresis defaults",
            st.get("failsafe_ms") == 500 and st.get("failsafe_hold") is False
            and st.get("button_hysteresis") == 0,
            f"fs={st.get('failsafe_ms')} hold={st.get('failsafe_hold')} h={st.get('button_hysteresis')}")

    for cmd, label in (("app set failsafe 99", "failsafe 99"),
                       ("app set failsafe 5001", "failsafe 5001"),
                       ("app set failsafe abc", "failsafe abc"),
                       ("app set failsafe_hold maybe", "failsafe_hold maybe"),
                       ("app set hysteresis -1", "hysteresis -1"),
                       ("app set hysteresis 501", "hysteresis 501")):
        bad = pico.json(cmd)
        r.check(f"invalid {label} rejected", bad.get("type") == "error", str(bad))

    # --- configurable failsafe timeout: silent for <1500 ms stays active ---
    rep = pico.json("app set failsafe 1500")
    r.check("app set failsafe 1500 accepted (native ok)", rep == {"type": "ok"}, str(rep))
    st = pico.json("app get status")
    r.check("status reflects failsafe_ms 1500",
            st.get("failsafe_ms") == 1500 and st.get("failsafe_hold") is False, str(st.get("failsafe_ms")))
    sim.set_channel(0, 1811); sim.set_channel(2, 1811); settle(150)
    axes, _ = hid.decode()
    r.check("before silence X=32767, Z=32767 (timeout test)",
            axes[0] == 32767 and axes[2] == 32767, str(axes))
    sim.set_mode("silent"); settle(750)
    st = pico.json("app get status")
    axes, _ = hid.decode()
    r.check("custom 1500 ms timeout: link active and HID sticks held at ~750 ms silence",
            st.get("link_active") is True and axes[0] == 32767 and axes[2] == 32767,
            f"link={st.get('link_active')} age={st.get('last_packet_age_ms')} axes={axes}")
    settle(950)  # total ~1.7 s > configured 1500 ms
    st = pico.json("app get status")
    axes, btn = hid.decode()
    r.check("custom 1500 ms timeout: failsafe after >1500 ms silence",
            st.get("link_active") is False and st.get("last_packet_age_ms") == 1501
            and axes == [0, 0, -32767, 0, 0, 0] and btn == 0,
            f"link={st.get('link_active')} age={st.get('last_packet_age_ms')} axes={axes} btn={btn}")
    sim.set_mode("good"); settle(200)
    st = pico.json("app get status")
    r.check("recovery after custom-timeout failsafe", st.get("link_active") is True, str(st.get("link_active")))

    # --- failsafe hold: keeps the last output while silent ---
    rep = pico.json("app set failsafe 500")
    rep2 = pico.json("app set failsafe_hold 1")
    st = pico.json("app get status")
    r.check("failsafe 500 + hold on accepted and reported",
            rep == {"type": "ok"} and rep2 == {"type": "ok"}
            and st.get("failsafe_ms") == 500 and st.get("failsafe_hold") is True,
            f"ms={st.get('failsafe_ms')} hold={st.get('failsafe_hold')}")
    sim.set_channel(0, 1811); sim.set_channel(2, 172); sim.set_channel(6, 1800); settle(200)
    axes, btn = hid.decode()
    r.check("hold armed: active output X=32767, Z=-32767, buttons 0+10 pressed",
            axes[0] == 32767 and axes[2] == -32767 and (btn & 0x401) == 0x401,
            f"axes={axes} btn={btn:#x}")
    sim.set_mode("silent"); settle(750)
    st = pico.json("app get status")
    axes, btn = hid.decode()
    r.check("failsafe hold: silent >500 ms keeps last sticks/buttons (not safe axes)",
            st.get("link_active") is False and axes[0] == 32767 and axes[2] == -32767
            and (btn & 0x401) == 0x401,
            f"link={st.get('link_active')} axes={axes} btn={btn:#x}")
    sim.set_channel(0, 172); sim.set_channel(6, 992); settle(250)
    axes, btn = hid.decode()
    r.check("failsafe hold: stale input change does not leak through",
            axes[0] == 32767 and (btn & 0x401) == 0x401, f"axes={axes} btn={btn:#x}")
    rep = pico.json("app set failsafe_hold 0"); settle(80)
    axes, btn = hid.decode()
    r.check("failsafe hold off: safe failsafe resumes immediately",
            rep == {"type": "ok"} and axes == [0, 0, -32767, 0, 0, 0] and btn == 0,
            f"rep={rep} axes={axes} btn={btn:#x}")
    sim.set_mode("good"); neutral(); settle(200)

    # --- button hysteresis: chatter around the threshold is suppressed ---
    rep = pico.json("app set hysteresis 25")
    r.check("app set hysteresis 25 accepted (native ok)", rep == {"type": "ok"}, str(rep))
    sim.set_channel(6, 1505); settle(150)  # released state: 1505 <= 1500+25 -> released
    _, btn = hid.decode()
    r.check("hysteresis: 1505 from released state stays released", (btn & 0x401) == 0, f"{btn:#x}")
    sim.set_channel(6, 1526); settle(150)  # > 1525 -> presses buttons 0 and 10
    _, btn = hid.decode()
    r.check("hysteresis: 1526 presses buttons 0 and 10", (btn & 0x401) == 0x401, f"{btn:#x}")
    sim.set_channel(6, 1505); settle(150)  # inside the band while pressed -> stays pressed
    _, btn = hid.decode()
    r.check("hysteresis: 1505 while pressed stays pressed (no chatter)", (btn & 0x401) == 0x401, f"{btn:#x}")
    sim.set_channel(6, 1474); settle(150)  # <= 1500-25 -> releases
    _, btn = hid.decode()
    r.check("hysteresis: 1474 releases", (btn & 0x401) == 0, f"{btn:#x}")
    sim.set_channel(6, 1502); settle(150)  # inside the band from released -> stays released
    _, btn = hid.decode()
    r.check("hysteresis: 1502 from released state stays released", (btn & 0x401) == 0, f"{btn:#x}")
    pico.json("app set hysteresis 0")
    sim.set_channel(6, 1501); settle(150)
    _, btn = hid.decode()
    r.check("hysteresis 0: 1501 presses (upstream single threshold)", (btn & 0x401) == 0x401, f"{btn:#x}")
    neutral(); settle(150)

    # ---------------------------------------------------------------- 18
    print("\n== 18. expo profiles: defaults, expo curve, manual/channel selection, persistence ==")
    pico.json("app reset")  # RAM factory defaults for this section
    sim.set_mode("good"); neutral(); settle(150)
    cfg = pico.json("app get config")
    st = pico.json("app get status")
    r.check("default config v4 profile/expo fields",
            cfg.get("version") == 4 and cfg.get("profile") == 0 and cfg.get("profile_ch") == 16
            and cfg.get("profile_th") == 1500 and cfg.get("expo0") == [0] * 6
            and cfg.get("expo1") == [0] * 6,
            f"v={cfg.get('version')} profile={cfg.get('profile')} ch={cfg.get('profile_ch')} "
            f"th={cfg.get('profile_th')} expo0={cfg.get('expo0')} expo1={cfg.get('expo1')}")
    r.check("status reports profile defaults and active profile",
            st.get("profile") == 0 and st.get("profile_ch") == 16 and st.get("profile_th") == 1500
            and st.get("profile_active") == 0 and st.get("expo0") == [0] * 6
            and st.get("expo1") == [0] * 6,
            f"p={st.get('profile')} ch={st.get('profile_ch')} th={st.get('profile_th')} "
            f"act={st.get('profile_active')}")

    for cmd in ("app set profile 2", "app set profile_ch 17", "app set profile_ch maybe",
                "app set profile_th 2048", "app set profile_th -1",
                "app set expo 2 0 50", "app set expo 0 6 50", "app set expo 0 0 101",
                "app set expo 0 0 -5", "app set expo 0 0"):
        bad = pico.json(cmd)
        r.check(f"invalid '{cmd}' rejected", bad.get("type") == "error", str(bad))

    # Profile 1 (index 0) linear, Profile 2 (index 1) 100% cubic expo on X.
    rep1 = pico.json("app set expo 0 0 0")
    rep2 = pico.json("app set expo 1 0 100")
    cfg = pico.json("app get config")
    r.check("app set expo edits the addressed profile/axis",
            rep1 == {"type": "ok"} and rep2 == {"type": "ok"}
            and cfg.get("expo0") == [0] * 6 and cfg.get("expo1") == [100, 0, 0, 0, 0, 0],
            f"expo0={cfg.get('expo0')} expo1={cfg.get('expo1')}")

    cubic_exp = expected_expo(16383, 100)
    sim.set_channel(0, 1401)  # raw 1401 -> linear X = 16383 (~50%)
    settle(200)
    axes, _ = hid.decode()
    r.check("profile 1 (manual): 0% expo keeps exact linear parity (X=16383)",
            axes[0] == 16383, str(axes))
    rep = pico.json("app set profile 1"); settle(200)
    axes, _ = hid.decode()
    st = pico.json("app get status")
    r.check("manual profile 2 selected (profile_active=1)",
            rep == {"type": "ok"} and st.get("profile_active") == 1 and st.get("profile") == 1,
            f"rep={rep} active={st.get('profile_active')} profile={st.get('profile')}")
    r.check("profile 2 X expo 100%: cubic softens ~16383 toward ~4096",
            abs(axes[0] - cubic_exp) <= 2 and 0 < axes[0] < 16383,
            f"X={axes[0]} expected~{cubic_exp}")
    r.check("expo only affects the configured axis (other axes stay linear)",
            axes[2] == 0 and axes[1] == 0, str(axes))

    # Channel switch: CH7 (index 6) above threshold selects Profile 2.
    rep_a = pico.json("app set profile_ch 6")
    rep_b = pico.json("app set profile_th 1500")
    st = pico.json("app get status")
    r.check("profile switch configured on CH7 > 1500",
            rep_a == {"type": "ok"} and rep_b == {"type": "ok"}
            and st.get("profile_ch") == 6 and st.get("profile_th") == 1500,
            f"rep={rep_a}/{rep_b} ch={st.get('profile_ch')} th={st.get('profile_th')}")
    sim.set_channel(6, 1500); settle(200)
    st = pico.json("app get status")
    axes, _ = hid.decode()
    r.check("switch at threshold -> profile 1 linear (X=16383)",
            st.get("profile_active") == 0 and axes[0] == 16383,
            f"active={st.get('profile_active')} X={axes[0]}")
    sim.set_channel(6, 1501); settle(200)
    st = pico.json("app get status")
    axes, _ = hid.decode()
    r.check("switch above threshold -> profile 2 cubic (X~4096)",
            st.get("profile_active") == 1 and abs(axes[0] - cubic_exp) <= 2,
            f"active={st.get('profile_active')} X={axes[0]}")
    # Turning the switch channel off returns to the manual profile.
    sim.set_channel(6, 992); settle(150)
    rep = pico.json("app set profile_ch off"); settle(200)
    st = pico.json("app get status")
    axes, _ = hid.decode()
    r.check("profile_ch off -> manual profile (profile 2) active again",
            rep == {"type": "ok"} and st.get("profile_ch") == 16
            and st.get("profile_active") == 1 and abs(axes[0] - cubic_exp) <= 2,
            f"rep={rep} ch={st.get('profile_ch')} active={st.get('profile_active')} X={axes[0]}")

    # Persistence across reboot: manual profile 2, threshold 1600,
    # profile 1 Y=25, profile 2 Z=60.
    for c in ("app set profile 1", "app set profile_th 1600",
              "app set expo 0 1 25", "app set expo 1 2 60"):
        pico.json(c)
    saved = pico.json("app save")
    r.check("profile/expo settings saved", saved.get("saved") is True, str(saved))
    print("-- rebooting Pico to verify profile/expo persistence (app reboot) --")
    pico.cmd("app reboot")
    pico.close(); hid.close()
    time.sleep(0.6)
    pico = wait_pico_ready()
    hid = wait_hid()
    sim.set_mode("good"); neutral(); settle(500)
    cfg = pico.json("app get config")
    st = pico.json("app get status")
    r.check("profile/expo persisted across reboot",
            cfg.get("profile") == 1 and cfg.get("profile_ch") == 16
            and cfg.get("profile_th") == 1600
            and cfg.get("expo0") == [0, 25, 0, 0, 0, 0]
            and cfg.get("expo1") == [100, 0, 60, 0, 0, 0]
            and st.get("profile_active") == 1,
            f"profile={cfg.get('profile')} ch={cfg.get('profile_ch')} th={cfg.get('profile_th')} "
            f"expo0={cfg.get('expo0')} expo1={cfg.get('expo1')} active={st.get('profile_active')}")
    sim.set_channel(0, 1401); settle(200)
    axes, _ = hid.decode()
    r.check("after reboot: manual profile 2 cubic expo still applied (X~4096)",
            abs(axes[0] - cubic_exp) <= 2, str(axes))
    sim.set_channel(2, 1401); settle(200)
    axes, _ = hid.decode()
    exp_z = expected_expo(16383, 60)
    r.check("after reboot: profile 2 Z expo 60 softens throttle (0 < Z < 16383)",
            0 < axes[2] < 16383 and abs(axes[2] - exp_z) <= 2,
            f"Z={axes[2]} expected~{exp_z}")
    neutral(); settle(120)

    # Leave the device with saved factory defaults for the next run.
    rst = pico.json("app reset")
    saved = pico.json("app save")
    cfg = pico.json("app get config")
    m = pico.json("app get map")
    r.check("cleanup: app reset + app save restores saved factory defaults",
            rst.get("type") == "ok" and saved.get("type") == "ok"
            and saved.get("seq") == cfg.get("seq") and cfg.get("deadband") == 4
            and cfg.get("smoothing") is False and abs(cfg.get("cutoff_hz", 0) - 50.0) < 0.01
            and map_matches(m, [0, 1, 2, 3, 4, 5], BUTTON_CH, [BUTTON_TH] * 16,
                            [CRSF_MIN] * 6, [CRSF_MAX] * 6, [0] * 6),
            f"seq={cfg.get('seq')} db={cfg.get('deadband')} s={cfg.get('smoothing')} c={cfg.get('cutoff_hz')}")
    neutral(); settle(150)

    sim.set_rf(None); sim.set_mode("good"); neutral()
    sim.close(); hid.close(); pico.close()
    return r.summary()


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--sim", help="COM port of the USB-UART adapter (420000 8N1, TX->GP1)")
    ap.add_argument("--pico", help="COM port of the Pico CDC (auto-detected if omitted)")
    ap.add_argument("--selftest", action="store_true", help="only test encoder on host")
    args = ap.parse_args()
    if args.selftest:
        ok = run_tests(None, None, selftest_only=True)
    else:
        if not args.sim:
            ap.error("--sim COMx is required (or use --selftest)")
        ok = run_tests(args.sim, args.pico)
    sys.exit(0 if ok else 1)
