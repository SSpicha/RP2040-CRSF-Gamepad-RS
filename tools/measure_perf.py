#!/usr/bin/env python3
"""Measure fork firmware HID/processing metrics under several workloads.

Runs against a running fork (CDC port auto-detected by VID:PID 1209:0001) fed
by the CRSF simulator on a USB-UART adapter (--sim COMx, 420000 8N1, adapter
TX -> Pico GP1). Workloads: idle active link, telemetry push every 50 ms, a
synthetic `app get status` flood, PT1 smoothing @ 50 Hz, and expo 100% on all
six axes; the last two are also measured together with telemetry pushes.

Temporary RAM settings are restored with `app reset` at the end; `app save`
is never sent, so the saved flash configuration is left untouched.
"""
import argparse
import json
import statistics
import sys
import time

from crsf_debug import PicoCli, Sim


def summarize(name, samples, extra=""):
    if not samples:
        print(f"{name}: no samples")
        return

    def col(k):
        return [float(s.get(k, 0) or 0) for s in samples]

    avg = statistics.mean(col("process_avg_us"))
    print(f"{name}: n={len(samples)} hid_hz={min(col('hid_hz')):.0f}..{max(col('hid_hz')):.0f} "
          f"jitter_max={max(col('hid_jitter_max_us')):.0f}us missed_max={max(col('hid_missed_ticks')):.0f} "
          f"proc_avg_mean={avg:.1f} proc_avg_max={max(col('process_avg_us')):.0f} "
          f"proc_p95_max={max(col('process_p95_us')):.0f} proc_max={max(col('process_max_us')):.0f} "
          f"link={samples[-1].get('link_active')} rate={samples[-1].get('packet_rate_hz')} {extra}")


def read_statuses(p, n=3, gap=1.05):
    out = []
    for i in range(n):
        out.append(p.json("app get status"))
        if i + 1 < n:
            time.sleep(gap)
    return out


def telemetry_run(p, interval_ms=50, duration=4.0):
    ser = p.ser
    ser.reset_input_buffer()
    ser.write(f"app sub telemetry {interval_ms}\n".encode())
    samples = []
    deadline = time.perf_counter() + duration
    while time.perf_counter() < deadline:
        line = ser.readline()
        if not line:
            continue
        line = line.strip()
        if not line.startswith(b"{"):
            continue
        try:
            obj = json.loads(line)
        except Exception:
            continue
        if obj.get("type") == "status":
            samples.append(obj)
    ser.write(b"app unsub\n")
    off = False
    end = time.perf_counter() + 2.0
    while time.perf_counter() < end and not off:
        line = ser.readline()
        if not line:
            continue
        line = line.strip()
        if line.startswith(b"{"):
            try:
                obj = json.loads(line)
            except Exception:
                continue
            if obj.get("type") == "ack" and obj.get("stream") == "off":
                off = True
    ser.reset_input_buffer()
    return samples, off


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--sim", required=True, help="COM port of the USB-UART adapter (TX -> Pico GP1)")
    ap.add_argument("--pico", help="COM port of the Pico CDC (auto-detected if omitted)")
    args = ap.parse_args()

    p = PicoCli(args.pico)
    print("port:", p.port, "proto:", p.json("app get proto"))
    p.json("app reset")  # RAM factory defaults (no flash write)
    sim = Sim(args.sim)
    sim.set_mode("good")
    sim.set_rate(150)
    try:
        time.sleep(0.8)
        st = p.json("app get status")
        print("link:", {k: st.get(k) for k in ("link_active", "packet_rate_hz", "link_quality_pct")})
        cfg0 = p.json("app get config")
        print("start config:", {k: cfg0.get(k) for k in ("version", "seq", "smoothing", "cutoff_hz", "profile")})

        time.sleep(2.2)
        summarize("idle", read_statuses(p, n=3, gap=1.05))

        samples, off = telemetry_run(p, 50, 4.0)
        summarize("telemetry_50ms", samples[-30:], extra=f"pushes={len(samples)} off={off}")

        flood = []
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 3.0:
            flood.append(p.json("app get status"))
        flood_ms = (time.perf_counter() - t0) * 1000.0
        summarize("cli_flood", flood[-40:],
                  extra=f"queries={len(flood)} ({len(flood) * 1000.0 / flood_ms:.1f} q/s)")

        p.json("app set smoothing 1")
        p.json("app set cutoff 50")
        time.sleep(2.2)
        summarize("smoothing_50hz", read_statuses(p, n=3, gap=1.05))

        samples, off = telemetry_run(p, 50, 4.0)
        summarize("smoothing_50hz+telemetry_50ms", samples[-30:], extra=f"pushes={len(samples)} off={off}")

        p.json("app set smoothing 0")
        p.json("app set profile 1")
        for axis in range(6):
            p.json(f"app set expo 1 {axis} 100")
        time.sleep(2.2)
        summarize("expo_100", read_statuses(p, n=3, gap=1.05))

        samples, off = telemetry_run(p, 50, 4.0)
        summarize("expo_100+telemetry_50ms", samples[-30:], extra=f"pushes={len(samples)} off={off}")
    finally:
        rst = p.json("app reset")
        time.sleep(0.3)
        cfg = p.json("app get config")
        print("reset:", rst, "config after:", {k: cfg.get(k) for k in
              ("version", "seq", "smoothing", "cutoff_hz", "profile", "profile_ch")})
        sim.close()
        p.close()


if __name__ == "__main__":
    sys.exit(main())
