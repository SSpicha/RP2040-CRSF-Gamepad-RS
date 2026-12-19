# RP2040-CRSF-Gamepad-RS (independent Rust fork)

[![CI](https://github.com/SSpicha/RP2040-CRSF-Gamepad-RS/actions/workflows/ci.yml/badge.svg)](https://github.com/SSpicha/RP2040-CRSF-Gamepad-RS/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/SSpicha/RP2040-CRSF-Gamepad-RS?label=release)](https://github.com/SSpicha/RP2040-CRSF-Gamepad-RS/releases/latest)

Repository: <https://github.com/SSpicha/RP2040-CRSF-Gamepad-RS>

An **independent fork** of [SSpicha/RP2040-CRSF-to-USB-Gamepad](https://github.com/SSpicha/RP2040-CRSF-to-USB-Gamepad)
rewritten in Rust (embassy) for RP2040. It is not a new upstream version.
See [NOTICE.md](NOTICE.md) for attribution and ownership notes.

## Releases

Prebuilt artifacts are attached to [GitHub Releases](https://github.com/SSpicha/RP2040-CRSF-Gamepad-RS/releases):

- `firmware.uf2` — RP2040 firmware for the fork (USB `1209:0001`, protocol
  `0.2.0-fork`; 203,264 B, SHA256 `5F9BB953…`). Hold BOOTSEL while plugging
  the Pico in and copy it to the `RPI-RP2` drive, or use `tools/flash.py` once
  the fork is already running.
- `companion-app.html` — single-file web companion (same file as
  `companion-web/companion-app.html`), open in Chrome/Edge over HTTPS or
  localhost; append `?demo=1` to preview without hardware.

Detailed hardware comparison with upstream C++:
[docs/upstream-comparison.md](docs/upstream-comparison.md).

Goal: a cleaner, testable alternative implementation — composite USB
(CDC-ACM CLI + HID gamepad), in-fork CRSF framing in `crsf-core`, deterministic
1 kHz HID cadence, flash-persistent configuration, host unit tests on the same
code that runs on the MCU, and CLI compatibility with the upstream companion
app / Betaflight-style workflows.

## Status

| Feature | Status | Notes |
|---|---|---|
| Composite USB: CDC-ACM + HID gamepad (VID 0x1209 / PID 0x0001) | ✅ | Windows enumerates as game controller + COM port |
| Custom HID descriptor: 6×i16 axes + 32 buttons, no report ID | ✅ | 16-byte report, 1 kHz tick via `Timer::at` |
| CRSF parsing | ✅ | in-fork framer in `crsf-core` (sync on address, length 2..62, CRC8 DVB‑S2): `RcChannelsPacked` (0x16) + `LinkStatistics` (0x14: RSSI/LQ/SNR, valid 2 s). Replaces the `crsf` 2.0.1 crate, whose `next_raw_packet` popped 64 bytes per packet and discarded every frame after the first in a UART read |
| Axis scaling / deadband / invert | ✅ | parity with upstream C++ including 991-center asymmetry |
| Buttons (16) with configurable channel + threshold | ✅ | default CH7..CH16 + CH7..CH12 repeat |
| PT1 axis smoothing (configurable cutoff, 0.1–1000 Hz) | ✅ | default off, 50 Hz; applies to the 6 axes at HID rate; state resets to failsafe report when link is inactive |
| Failsafe after 500 ms without frames | ✅ | valid HID report: sticks centered, throttle −32767, buttons released (smoothing bypassed) |
| Extended `app get status` (28 keys) | ✅ | all 24 upstream companion-web fields (`uptime_ms`, `mode`, `packet_rate_hz`, `link_quality_pct`, `rf_*`, `loop0_hz`, `loop1_hz`, `process_avg/p95/max_us`, `transport_*`, `mem_free`, …) + fork metrics (`packets`, `hid_hz`, `hid_jitter_max_us`, `hid_missed_ticks`) |
| Upstream CLI compatibility | ✅ | `app sub telemetry <ms>` / `app unsub`, extended `status`, `app set map <json>`, upstream 2/3-arg `app set axis/button`, `app set defaults`, `exit`, Betaflight `get ...`; upstream-format mutations ack + auto-save (see protocol below) |
| Config persistence in flash | ✅ | last two 4 KiB sectors, CRC32 record v2 (99 B), alternating slots, verify-after-write; v1 records migrate with smoothing defaults |
| CLI: `app get status/channels/map/config`, `app set ...`, `app save/reset/reboot` | ✅ | fork-native JSON setters return `{"type":"ok"}` and need `app save`; see protocol below |
| `dfu` / `bootloader` | ✅ | ROM `reset_to_usb_boot` → `RPI-RP2` |
| Web companion app (`companion-web/`) | ✅ | React + Vite single-file static app: Web Serial connect, live telemetry (all 28 status keys), gamepad preview, channels, smoothing/cutoff/deadband, mapping editor with validation + `app set map`, save/factory reset/reboot/DFU, raw CLI console, demo mode (`?demo=1`); 17 Node tests; prebuilt `companion-web/companion-app.html` |
| CRSF simulator harness over USB-UART | ✅ | `tools/crsf_debug.py`, 182 checks |
| `serialpassthrough` raw CDC↔UART bridge | ✅ | text reply + raw bytes, custom baud, 5 s idle watchdog + DTR-drop exit, HID stays at 1 kHz failsafe |
| Comparison against upstream C++ on the same Pico + CH340 | ✅ | [docs/upstream-comparison.md](docs/upstream-comparison.md), `tools/compare_upstream.py` (mapping/buttons/PT1 parity; failsafe, CLI, config and HID cadence differences) |
| ELRS Configurator end-to-end (real receiver) | ⏳ | protocol shape matches upstream; verify with receiver |
| WS2812 status LED on GP16 (upstream colors) + plain LED on GP25 | ✅ | PIO+DMA 800 kHz GRB, brightness 40: orange 150 ms blink = passthrough, red 500 ms blink = failsafe, green = active link, cyan = active link with smoothing; GP25 on while active |
| Profiles, Expo/rates | ⏳ | not ported yet |
| XInput / VID-PID spoof | ❌ | deliberately not implemented yet |

Latest verified run on real hardware (RP2040 Pico + CH340 adapter, no receiver):
**182/182 harness checks**, **36/36 host unit tests**, `hid_hz=1000`,
`hid_missed_ticks=0`, `hid_jitter_max_us≈1.0–1.4 ms` at idle/streaming
(≈1.43 ms in the latest run; a single ~20 ms stall appears only in the 1 s
window that contains a blocking flash sector erase on `app save` or an
auto-saving upstream-format command). PT1 smoothing is verified end-to-end
over USB: 5 Hz cutoff yields 16 distinct intermediate HID values per 200 ms
step (`0 → 3813 → 13400 → 19405 → … → 32766`), monotonic in both directions,
persists across `app save`/`app reboot`, and disabling it makes the next step
instant. v1→v2 flash migration was verified on the first boot (v1 record
seq 8 decoded as version 2, `smoothing=false`, `cutoff_hz=50.0`, axes/buttons
preserved). Passthrough was verified bidirectionally at 420000 and 115200 baud
(65/65 raw bytes exact at 420000; 60/60 and 62/62 at 115200), idle watchdog
reboot measured at 5.05 s, CDC-close exit at 0.94 s.

CLI compatibility with upstream is verified on the device: status reports all
24 upstream companion-web keys plus the 4 fork keys; injected CRSF
`LinkStatistics` frames (0x14) appear as `rf_lq_pct=90`, `rf_uplink_rssi_dbm=-72`,
`rf_uplink_snr_db=-6` and feed `link_quality_pct` (falls back to the
rate/age formula and expires after 2 s); `app sub telemetry 100` pushes
`status` with raw `channels` every ~101 ms and `app unsub` stops the stream;
`app set map` accepts a 549-character compact companion payload (>256),
applies it live, auto-saves (seq +1) and rejects invalid maps with
`bad_map_json`; upstream-style `app set axis/button`, `app set defaults`,
`exit` (`Rebooting...`), `get serialrx_provider` and fork-native setters all
behave as documented below, and auto-saved state survives the `exit` reboot.
The comparison run against the current build is
[docs/upstream-comparison.md](docs/upstream-comparison.md). UF2 is 203264 B.

The in-fork CRSF framer replaces the `crsf` 2.0.1 crate: its `next_raw_packet`
popped 64 bytes from the ring buffer per packet instead of `2 + len_byte`, so
when an RC frame and a `LinkStatistics` frame arrived in the same UART read the
stats frame was silently swallowed (and RC frames were dropped). The previous
firmware build was also confirmed working with a real CRSF receiver attached;
the cyan LED with smoothing on was visually confirmed by the user. A live ELRS
receiver was also verified on another Pico with this build: ~327 frames/s,
`LinkStatistics` valid (LQ ~97–98%, RSSI −53…−48 dBm, SNR 9–10 dB),
`link_quality_pct` ~96–97, HID `1000 Hz`, jitter ~1.2 ms, 0 missed ticks.

The web companion (`companion-web/`) is covered by 17 Node tests
(`npm test`: protocol validation/formatting + Web Serial line parsing, prompt
stripping, `sendAndWait`, disconnect and watchdog paths); the built
single-file page was checked in Chromium (demo mode, all panels, no console
errors, `npm audit` clean).

## Layout

```
crsf-core/   #![no_std] hardware-independent logic + tests (runs on host)
  CRSF framer/CRC + LinkStatistics decode, axis mapping, HID report builder, failsafe,
  JSON replies/status, map/config parsing + codec, LED patterns
firmware/    # embassy-rp firmware (binary crsf-gamepad-rs)
  USB composite, UART task (CRSF / passthrough), 1 kHz HID task, WS2812 LED task,
  CDC CLI (native + upstream-compatible commands, telemetry stream), flash slots
tools/       # crsf_debug.py: CRSF simulator + HID reader + CLI checker; flash.py: UF2 flashing;
             # compare_upstream.py: side-by-side run/report against upstream C++
companion-web/  # React + Vite Web Serial companion (single-file build, Node tests, README)
docs/        # upstream-comparison.md: hardware comparison report (same Pico + CH340)
```

Architecture: single core, no dual-core sync, no async mutexes; shared state
is `Mutex<CriticalSectionRawMutex, Cell<...>>` with single-writer semantics.

## Build & flash

Prebuilt `firmware.uf2` is attached to
[GitHub Releases](https://github.com/SSpicha/RP2040-CRSF-Gamepad-RS/releases/latest);
to build from source:

Prerequisites: Rust stable, `thumbv6m-none-eabi` target, `elf2uf2-rs`.

```powershell
rustup target add thumbv6m-none-eabi
cargo install elf2uf2-rs

cargo test -p crsf-core --target x86_64-pc-windows-msvc   # 36 host tests
cargo build --release -p crsf-gamepad-rs
elf2uf2-rs target\thumbv6m-none-eabi\release\crsf-gamepad-rs firmware.uf2
```

Flash: hold BOOTSEL, plug Pico, copy `firmware.uf2` to `RPI-RP2`. Once the
fork is running, `dfu`/`bootloader` over the CDC port reboots straight into
the bootloader (no BOOTSEL needed).

## Companion web app (`companion-web/`)

Static single-page Web Serial configurator (React 18 + Vite 8 + TypeScript,
one self-contained HTML file, no backend). It works with fork firmware
`0.2.0-fork` and adapts to upstream `1.0` where the protocol allows.

- Connect → sends `app get proto`, `app get map`, `app sub telemetry <ms>`
  (50–1000 ms selectable); disconnect sends `app unsub`.
- Telemetry cards for all 24 upstream status fields + fork extras
  (`packets`, `hid_hz`, `hid_jitter_max_us`, `hid_missed_ticks`), live
  gamepad preview and 16 channel bars.
- Filters & device: PT1 smoothing toggle, cutoff 0.1–1000 Hz, deadband
  0–1000, `Apply settings` (fork: native JSON setters + `app save`; upstream:
  legacy `set smoothing`/`set cutoff`), `Save to flash`, `Factory reset`,
  `Reboot device`, `Bootloader (DFU)`.
- Mapping editor: 6 axes (X/Roll, Y/Pitch, Z/Throttle, RX/Yaw, RY/AUX1,
  RZ/AUX2) with CH/min/max/capture/invert and 16 buttons (CH/threshold);
  client-side validation with firmware rules; `Apply mapping` sends one
  compact `app set map <json>` and awaits `ack map` / device `error`
  (`bad_map_json` etc.); `Reload from device`; `Reset axes/buttons to
  defaults` (`app set defaults`).
- Logs & console: timestamped replies/acks/errors/text lines, raw CLI input.
- Demo mode (`?demo=1` or Start demo): simulated `0.2.0-fork-demo` telemetry,
  works without hardware and on any browser.

```powershell
cd companion-web
npm ci                # Node 20.19+ (tested on Node 24)
npm run dev           # dev server: http://127.0.0.1:5173
npm test              # 17 Node tests (protocol + serial service)
npm run build         # tsc + vite build -> dist/index.html (single file)
```

A prebuilt copy is committed as `companion-web/companion-app.html`. Web
Serial requires Chrome or Edge (desktop) and a secure context: `https://…` or
`localhost`/`127.0.0.1`. Any static host works for hosting (GitHub Pages,
Cloudflare Pages, Netlify, a plain web server) — upload the one HTML file or
publish `dist/`; serial traffic stays in the browser. See
[companion-web/README.md](companion-web/README.md) for details.

## Wiring

- USB‑UART adapter **3.3 V TTL** (CP2102/FT232/CH340) at **420000 8N1**:
  `TX → GP1 (pin 7)`, `GND → GND`. Connect `RX ← GP0 (pin 1)` too for full
  duplex (CDC → receiver direction, required for passthrough/configurator use).
- CRSF receiver: `TX → GP1`, `GND → GND` (same UART0 RX; receiver is
  half-duplex on that single wire, as usual).
- WS2812 status LED (one pixel, GRB, e.g. an onboard NeoPixel): data in ←
  **GP16 (pin 21)**, module power per its spec (5 V/VBUS or 3.3 V if supported),
  common GND; logic is 3.3 V, brightness is fixed at 40/255.
  - orange blinking every 150 ms: passthrough mode;
  - red blinking every 500 ms: failsafe / no CRSF link;
  - green: CRSF link active, smoothing off;
  - cyan: CRSF link active, smoothing on.
- Plain LED on **GP25** (on-board Pico LED): on while the CRSF link is active,
  off in failsafe/passthrough. You can use either LED or both.

## CLI protocol (over CDC, JSON lines)

Fork-native commands (JSON replies end with LF; legacy text replies with CRLF):

```
app ping                                   -> {"type":"pong"}
app get proto                              -> {"type":"proto","version":"0.2.0-fork"}
app get status | app get telemetry         -> extended status JSON (see below); legacy `status` returns the same JSON
app get channels                           -> status + "channels":[16 raw values]
app get map                                -> axes + buttons mapping JSON
app get config                             -> full config + seq
app set axis <0-5> ch|min|max|invert <v>   -> {"type":"ok"} (RAM only; `app save` to persist)
app set button <0-15> ch|th <v>            -> {"type":"ok"} (th 0..2047)
app set deadband <0-1000>                  -> {"type":"ok"}
app set smoothing 0|1|on|off|true|false     -> {"type":"ok"}
app set cutoff <hz>                         -> {"type":"ok"} (0.1..1000)
app reset                                  -> defaults in RAM (not saved until `app save`)
app save                                   -> write config to flash, seq += 1, verified read-back
app reboot                                 -> {"type":"ok","rebooting":true} then reset
dfu | bootloader                           -> reboot to USB bootloader (RPI-RP2)
serialpassthrough [baud]                   -> raw CDC <-> UART bridge, default 420000
serialpassthrough <port> <baud>            -> same, Betaflight CLI style (last token = baud)
set smoothing on|off                       -> upstream text reply: `Smoothing: ON|OFF`
set cutoff <hz>                            -> upstream text reply: `Cutoff: <hz> Hz`
version                                    -> Betaflight-style identification
```

Upstream-compatible commands (upstream JSON shapes, ack replies, **auto-save**
immediately to flash with seq += 1; line buffer is 1024 bytes so compact
companion-web `app set map` payloads of ~540 bytes fit):

```
get <...>                                  -> `serialrx_provider = CRSF` if the line contains
                                              `serialrx_provider`, otherwise `OK`
app sub telemetry <ms>                     -> {"type":"ack","stream":"telemetry","interval_ms":N}
                                              N clamped to 50..2000; pushes `status` incl. 16 raw
                                              `channels` immediately and then every N ms
app unsub                                  -> {"type":"ack","stream":"off"} (stops the stream)
app set axis <idx> <ch>                    -> {"type":"ack","set":"axis"}; errors
                                              invalid_axis_or_channel / bad_format
app set button <idx> <ch> <th>             -> {"type":"ack","set":"button"} (th 900..1900); errors
                                              invalid_button_mapping / bad_format
app set defaults                           -> {"type":"ack","set":"defaults"}; resets axes ch, button ch
                                              and thresholds 1500; keeps calibration (min/max/invert),
                                              deadband, smoothing
app set map <json>                         -> {"type":"ack","set":"map"}; flat JSON with required
                                              a0..a5 (axis ch 0..15), b0..b15 (button ch 0..15),
                                              optional t0..t15 (900..1900, default 1500),
                                              min0..5 (0..2047, default 172), max0..5 (0..2047,
                                              default 1811), inv0..5 (0/1, default 0); unknown keys
                                              ignored; min < max enforced; errors -> bad_map_json
exit                                       -> `Rebooting...` then reset (alias of upstream reboot)
```

Dual syntax is resolved by the field keyword: `app set axis 0 3` (2 args) is
upstream format; `app set axis 0 ch 3` / `app set axis 0 max 1500` is
fork-native. Same for `app set button 0 4 1600` vs `app set button 0 ch 4` /
`app set button 0 th 1600`.

`app get status` JSON contains 28 keys: all 24 upstream companion-web fields
(`proto`, `uptime_ms`, `mode` = `gamepad`/`passthrough`, `link_active`,
`packet_rate_hz`, `last_packet_age_ms` (501 while inactive), `link_quality_pct`,
`rf_stats_valid`, `rf_lq_pct`, `rf_uplink_rssi_dbm` (`-uplink_rssi_1`),
`rf_uplink_snr_db`, `rf_stats_age_ms` (0 when invalid), `smoothing`,
`cutoff_hz`, `deadband`, `loop0_hz`, `loop1_hz`, `process_avg_us`,
`process_p95_us`, `process_max_us`, `transport_overflow`,
`transport_max_buffered`, `mem_free`, …) plus fork metrics `packets`, `hid_hz`,
`hid_jitter_max_us`, `hid_missed_ticks`. `link_quality_pct` follows upstream:
fresh RF LQ (`rf_stats_age_ms` < 2000) gives `clamp(LQ − age·0.02)`, otherwise
`clamp(packet_rate/2.5 − last_packet_age_ms·0.12)`, and 0 while inactive.
`loop0_hz` is the HID tick rate, `loop1_hz` counts UART reads with data,
`process_*_us` measures snapshot + PT1 + HID report build, and `mem_free` is
free RAM below the current stack pointer (the fork has no heap).

Status/config JSON include `deadband`, `smoothing` (bool) and `cutoff_hz`
(float). Smoothing is a per-axis first-order low-pass filter
(`rc = 1/(2π·cutoff)`, `alpha = dt/(rc + dt)`) evaluated at the 1 kHz HID tick
with the measured tick `dt`; when the link is inactive/failsafe the HID report
is the failsafe report and the filter state is reset to it, so recovery ramps
from the failsafe axis values instead of jumping from a stale value.

### Passthrough mode (`serialpassthrough`)

Replies with the upstream text line `Entering Passthrough mode...`, switches
UART0 to the requested baud (1200–4 000 000; invalid values return a JSON
`bad baud` error and stay in CLI), and then bridges bytes transparently in both
directions (8-bit clean, no line/JSON processing): CDC OUT → UART0 TX, UART0
RX → CDC IN. CRSF parsing and CLI are suspended; HID keeps its 1 kHz cadence
and reports failsafe (`[0,0,-32767,0,0,0]`, no buttons) while bypassed.

Exit is automatic, back into gamepad mode at 420000 baud, by MCU reset on:
- 5 s without any byte after traffic has flowed (upstream watchdog, tested: 5.05 s);
- host closing CDC / dropping DTR (tested: 0.94 s);
- USB CDC read/write error.

Config in flash is untouched by passthrough.

Config validation: min < max, values 0..2047, axis/button/channel indices in
range, cutoff finite and 0.1..=1000 Hz. Flash record: magic `CRSF`, version 2,
seq, 99 bytes total (smoothing flag + f32 cutoff before CRC32); legacy 94-byte
version 1 records are still decoded and get smoothing off / 50 Hz defaults.
Slots at offsets `0x1FE000` and `0x1FF000` (last 8 KiB of 2 MiB flash),
alternating writes so a failed save cannot destroy the previous record.

## Debugging without a receiver

`tools/crsf_debug.py` plays the CRSF transmitter: builds real
`RcChannelsPacked` frames (CRC8 DVB‑S2 over type+payload, 11-bit LSB-first
packing) and `LinkStatistics` (0x14) frames, sends them over the adapter,
reads Windows HID input reports via `hid.dll` and queries the Pico CLI. The
simulator paces frames with `time.perf_counter()` (`time.monotonic()` on
Windows is 15.6 ms `GetTickCount64`, which capped the stream at ~64 Hz).

```powershell
python tools\crsf_debug.py --sim COMx      # Pico CDC auto-detected (VID 1209:0001)
python tools\crsf_debug.py --selftest      # encoder checks only, no hardware
```

Scenarios (182 checks):

1. Neutral stream: link up, HID ~1000 Hz, device metrics.
2. Full axis sweep: each of 6 axes 1811 → +32767, 172 → −32767, others 0.
3. Deadband/scaling parity: 994→0, 995→159, 988→0, 987→−160, 1401→16383,
   581→−16403, 0/2047 clamp → ∓32767.
4. Buttons: threshold >1500, CH7..CH16 and CH7..CH12 duplication.
5. `app get channels` raw echo.
6. Bad CRC: frames ignored, failsafe after >500 ms, recovery on good stream.
7. Silence: failsafe at 500 ms, recovery on resume.
8. Garbage/noise prefix before valid frames: parser resyncs.
9. Stream rates 50 Hz and 250 Hz.
10. CLI sanity + HID rate after the whole run.
11. Config: setters, live HID remap (clamp+invert, button move), JSON
    validation errors, `app save`, `app reboot`, persistence across reboot,
    `app reset` + save defaults + HID default mapping.
12. Passthrough: bad-baud rejection, `serialpassthrough 420000` reply, exact
    raw bytes both directions at 420000, failsafe HID at 1 kHz, idle watchdog
    reboot at ~5 s, gamepad restore; `serialpassthrough 0 115200` exact bytes
    at 115200; CDC close → reboot → CRSF/HID restored. (Needs both UART wires:
    adapter TX → GP1 and adapter RX ← GP0.)
13. PT1 smoothing: default config/status fields (off, 50 Hz), invalid
    smoothing/cutoff rejection, legacy `set smoothing on` / `set cutoff 5`
    text replies, step response (many intermediate HID values, monotonic,
    settles at full scale, both directions), `app save` + `app reboot`
    persistence, live disable → instant step, `app reset` defaults. (Needs
    both UART wires.)
14. Extended status + RF stats + telemetry stream: all 24 upstream keys plus
    fork metrics, `mode`/`uptime_ms`/`packet_rate_hz` (~150 at a 150 Hz
    stream)/loop/process/transport values, `LinkStatistics` parsing
    (`rf_lq_pct`, `rf_uplink_rssi_dbm`, `rf_uplink_snr_db`, `rf_stats_valid`,
    live updates), `link_quality_pct` from RF LQ, stale RF stats after 2 s
    (age 0, rate-based fallback), `app sub telemetry 100` ack + immediate
    pushes with raw `channels` at ~100 ms cadence, `app unsub` ack and silence
    afterwards, interval clamping 50..2000 ms, CLI still responsive.
15. Upstream CLI compat: `get serialrx_provider` → `serialrx_provider = CRSF`,
    other `get` → `OK`; `app set axis 0 3` ack + auto-save (calibration
    untouched) while fork-native `app set axis 1 ch 2` still replies
    `{"type":"ok"}` without saving; `app set button 0 4 1600` ack; upstream
    error messages (`invalid_axis_or_channel`, `invalid_button_mapping`,
    `bad_format`); 549-char `app set map` payload → ack, exact map, live HID
    remap, auto-save, seq +1, keeps deadband/smoothing; invalid maps rejected
    (`min >= max`, calibration > 2047, threshold outside 900..1900, malformed
    JSON) without changing saved config; `app set defaults` ack + auto-save,
    restores mapping/buttons/thresholds and keeps calibration/deadband/smoothing.
16. `exit` → `Rebooting...` + reboot; auto-saved map/calibration/defaults
    persist across the reboot and HID uses them after recovery; cleanup
    `app reset` + `app save` leaves factory defaults saved.

## Next steps

- Verify the companion app against the device in Chrome/Edge over Web Serial
  (apply mapping, filters, save/reboot) and optionally host the single-file
  build (e.g. GitHub Pages / Cloudflare Pages).
- Verify `serialpassthrough` against the real ELRS Configurator and a receiver.
- More config fields: expo/rates, profiles, button modes.
- Board profiles / pin config, configurable LED pin/brightness.
