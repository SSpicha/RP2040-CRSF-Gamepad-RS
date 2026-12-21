# RP2040-CRSF-Gamepad-RS

[![CI](https://github.com/SSpicha/RP2040-CRSF-Gamepad-RS/actions/workflows/ci.yml/badge.svg)](https://github.com/SSpicha/RP2040-CRSF-Gamepad-RS/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/SSpicha/RP2040-CRSF-Gamepad-RS?label=release)](https://github.com/SSpicha/RP2040-CRSF-Gamepad-RS/releases/latest)
[![Companion](https://img.shields.io/badge/companion-RP2040--CRSF--Companion-ff9f1c)](https://github.com/SSpicha/RP2040-CRSF-Companion)
[![License: MIT](https://img.shields.io/badge/license-MIT-42c983.svg)](LICENSE)

An **independent Rust (embassy) fork** of [SSpicha/RP2040-CRSF-to-USB-Gamepad](https://github.com/SSpicha/RP2040-CRSF-to-USB-Gamepad)
for RP2040 (Raspberry Pi Pico): turns CRSF/ELRS receiver channels into a USB
HID gamepad with a CDC-ACM CLI, flash-persisted configuration, PT1 axis
smoothing, `serialpassthrough`, an upstream-compatible CLI and a shared web
companion ([RP2040-CRSF-Companion](https://github.com/SSpicha/RP2040-CRSF-Companion),
separate MIT repository). It is not a new upstream version — see
[NOTICE.md](NOTICE.md).

## Why this fork?

- **Rust + embassy**: hardware-independent logic lives in a `#![no_std]` crate
  (`crsf-core`) with host unit tests (including deterministic fuzz-style tests)
  for the CRSF framer, mapping, smoothing, failsafe/hysteresis, config codec
  and flash log; the firmware is an `embassy-rp` task set instead of one C++
  loop.
- **In-fork CRSF parser**: consumes exactly one frame per packet, so a
  `LinkStatistics` frame arriving in the same UART read as an RC frame is no
  longer dropped; it resyncs after noise and bad CRCs.
- **1 kHz HID tick decoupled from USB IN writes**: the tick task only signals
  the newest report and a separate sender task awaits the host, so a slow host
  poll does not delay the timer. `hid_hz`, `hid_jitter_max_us` and
  `hid_missed_ticks` report the actual cadence.
- **Log-structured flash config**: saves append a 120-byte v4 record to one of
  two 32-slot sectors — one page program (~8–11 ms HID tick) instead of an
  erase-every-save (~20 ms), with a sector erase only once per 32 saves. A
  torn newest record falls back to the previous one, upstream-format
  mutations roll RAM back if the flash write fails, and v1/v2/v3/single-record
  layouts migrate automatically.
- **Configurable failsafe, button hysteresis and expo profiles**: timeout
  100–5000 ms (default 500), optional hold-last-output failsafe, button
  hysteresis 0–500 counts (default 0 = upstream single threshold), and two
  expo profiles (0–100% per axis, `y = (1−e)·x + e·x³`, 0% = exact linear
  default, manual profile or RC channel switch with threshold) — through the
  CLI and the web companion.
- **Shared web companion**: [RP2040-CRSF-Companion](https://github.com/SSpicha/RP2040-CRSF-Companion)
  (separate MIT repository, hosted on GitHub Pages with offline `?demo=1` demo):
  Web Serial mapping editor with calibration wizard, AETR/TAER presets, map JSON
  export/import, telemetry sparklines, Gamepad API HID test, settings with
  expo profiles and raw CLI console; 23 Node tests and a single-file build.
- **Upstream-CLI compatible where it matters**: telemetry subscription, `app
  set map`, upstream `app set axis/button/defaults`, `exit`, `get ...` keep
  upstream reply shapes and auto-save semantics; measured differences are in
  [docs/upstream-comparison.md](docs/upstream-comparison.md).

## Quick start

1. Download **`firmware.uf2`** from [Releases](https://github.com/SSpicha/RP2040-CRSF-Gamepad-RS/releases/latest).
2. Hold **BOOTSEL** while plugging the Pico in and copy the file to the `RPI-RP2` drive.
3. Wire power/GND and the receiver (`TX → GP1`; see [Wiring](#wiring)).
4. The board enumerates as USB `1209:0001`: a HID gamepad plus a CDC-ACM COM port.

The COM port speaks the JSON CLI ([docs/cli.md](docs/cli.md)) and works with the
shared web companion ([RP2040-CRSF-Companion](https://sspicha.github.io/RP2040-CRSF-Companion/),
or `companion-app.html` from its Releases).
With the fork already running, `python tools/flash.py` or the CLI command `dfu`
reboots into the bootloader without BOOTSEL.

## Features

- **USB composite**: CDC-ACM CLI + HID gamepad (6 × 16-bit axes + 32 buttons,
  16-byte report, no report ID), fixed 1 kHz HID tick decoupled from USB
  writes (the host always receives the newest report).
- **CRSF input**: in-fork framer in `crsf-core` (sync, length, CRC8 DVB-S2) for
  `RcChannelsPacked` and `LinkStatistics` (RSSI/LQ/SNR, valid 2 s). Default
  AETR mapping, 16 buttons, deadband, per-axis min/max/invert.
- **Failsafe**: after 500 ms without frames sends a valid failsafe report
  (`[0,0,-32767,0,0,0]`, buttons released) and keeps streaming HID. The
  timeout is configurable 100–5000 ms (`app set failsafe <ms>`); optionally the
  last sticks/buttons are held instead (`app set failsafe_hold 1`).
- **Configuration**: deadband, per-axis calibration/invert, 16 buttons with
  channel + threshold and optional hysteresis 0–500 counts (`app set
  hysteresis <n>`; presses above `th+h`, releases at/below `th-h`, default 0
  keeps the single threshold `raw > th`).
- **Expo profiles**: two profiles with per-axis expo 0–100% applied after
  deadband (`y = (1−e)·x + e·x³`; 0% = bit-exact linear default, 100% = pure
  cubic); Profile 2 is selected manually (`app set profile 1`) or by an RC
  channel above a threshold (`app set profile_ch <0-15|off>`,
  `app set profile_th <raw>`), edited with `app set expo <profile> <axis>
  <0-100>`.
- **PT1 axis smoothing**: cutoff 0.1–1000 Hz (default off, 50 Hz), applied to
  6 axes at the HID rate; filter state resets on failsafe unless failsafe hold
  is enabled.
- **Flash config v4**: 120-byte CRC32 records in a two-sector append-only log
  (32 slots per 4 KiB sector; a save programs the next erased slot and erases
  the old sector only once per 32 saves, verify-after-write; legacy
  v1/v2/v3 and single-record layouts migrate automatically).
- **Status LEDs**: WS2812 on GP16 (GRB, brightness 40) — orange 150 ms blink =
  passthrough, red 500 ms blink = failsafe, green = active link, cyan = active
  link with smoothing; plus the GP25 link LED.
- **`serialpassthrough [port] [baud]`**: raw CDC↔UART bridge (default 420000,
  5 s idle watchdog, DTR-drop exit) for ELRS/Betaflight configurator workflows.
- **CLI**: fork-native JSON commands plus upstream-compatible commands
  (telemetry subscription, extended `app get status`, `app set map`, upstream
  `app set axis/button`, `app set defaults`, `exit`, `get ...`). Reference:
  [docs/cli.md](docs/cli.md).
- **Shared web companion**: [RP2040-CRSF-Companion](https://github.com/SSpicha/RP2040-CRSF-Companion)
  — single-file Web Serial app with calibration wizard, AETR/TAER presets, map
  JSON import/export, telemetry history charts, Gamepad API HID test,
  filters/failsafe and expo-profile settings, live telemetry, device actions
  and a raw CLI console. It also works with upstream C++ firmware v4.2.0+.

## Wiring

![Device wiring diagram: Raspberry Pi Pico with a CRSF/ELRS receiver on GP1 (and optional passthrough RX on GP0), an optional WS2812 on GP16 and USB to a PC](docs/images/wiring.svg)

The device is just the Pico plus a CRSF/ELRS receiver (and an optional WS2812
status LED), powered and connected over USB:

| Function | Pico pin | Notes |
|---|---|---|
| CRSF receiver TX | GP1 (physical pin 2) | UART0 RX, 420000 8N1 |
| Receiver GND / VCC | GND (physical pin 3 or any GND) / 5 V VBUS or VSYS (or 3V3) | common ground; power the receiver as its datasheet requires |
| Receiver RX (optional, `serialpassthrough` only) | GP0 (physical pin 1) | UART0 TX; only if the receiver/device has an RX input |
| WS2812 status LED data | GP16 (physical pin 21) | optional, GRB, 3.3 V logic, brightness 40 |
| On-board LED | GP25 | on while the link is active |

All devices share GND. GP1 expects 3.3 V logic and must be driven by the
receiver TX only. A USB-UART adapter is **not** part of the device: it is only
a bench tool for the simulator harness and passthrough tests
([docs/testing.md](docs/testing.md)); do not connect it to GP1 while a
receiver is attached.

## 3D-printed case

A 3D-printable enclosure for the device (design by Spicha) is available on:

- [Printables — RP2040 CRSF to USB Gamepad](https://www.printables.com/model/1657670-rp2040-crsf-to-usb-gamepad)
- [Thingiverse — RP2040 CRSF to USB Gamepad](https://www.thingiverse.com/thing:7326230)

<img src="docs/images/enclosure-photo.jpg" alt="3D-printed enclosure (shown open) with an RP2040 board and an ELRS receiver" width="720">

*3D-printed case (shown open) with an RP2040 board and an ELRS receiver wired inside.*

## Web companion

![RP2040 CRSF Companion in demo mode: telemetry cards, gamepad preview and channel bars](docs/images/companion-web.png)

*Shared RP2040 CRSF Companion in demo mode (`?demo=1`) — live telemetry with history sparklines, gamepad preview with stick-mode toggle and channel bars.*

The shared Web Serial companion moved to its own repository in v0.3.0:
**[SSpicha/RP2040-CRSF-Companion](https://github.com/SSpicha/RP2040-CRSF-Companion)** (MIT).

**Hosted (HTTPS):** <https://sspicha.github.io/RP2040-CRSF-Companion/> —
open it in desktop Chrome/Edge, click **Connect** and pick the Pico's COM port.
Append `?demo=1` (<https://sspicha.github.io/RP2040-CRSF-Companion/?demo=1>)
for a simulated device without hardware. The old URL
<https://sspicha.github.io/RP2040-CRSF-Gamepad-RS/> redirects to the new site.

You can also open `companion-app.html` from the companion repo's Releases. It
supports both this fork (`0.2.0-fork`) and upstream C++ firmware v4.2.0+
(`1.0`, fork-only controls hidden). Development, tests and hosting live in the
companion repository.

## CLI in brief

Two syntaxes coexist:

- **Fork-native**: `app get status/channels/map/config`, `app set axis|button|deadband|smoothing|cutoff ...`
  → `{"type":"ok"}` (RAM only, persist with `app save`), `app reset`, `app save`,
  `app reboot`, `dfu`/`bootloader`, `set smoothing on|off`, `set cutoff <hz>`.
- **Upstream-compatible** (upstream reply shapes, **auto-save**): `app sub telemetry <ms>` /
  `app unsub`, `app set map <json>`, `app set axis <idx> <ch>`,
  `app set button <idx> <ch> <th>`, `app set defaults`, `exit`, `get ...`.

Status keys, map JSON format, validation ranges, passthrough and the flash
record layout are documented in [docs/cli.md](docs/cli.md).

## Status & limitations

- Not implemented: rate multipliers (expo only, no output-rate scaling), button
  modes, XInput / VID-PID spoofing. The HID device stays `1209:0001`; XInput
  would need a Windows-only Xbox 360 descriptor hack and would break the
  generic HID gamepad identity, the Gamepad API test and the harness.
- Not verified yet: ELRS Configurator end-to-end with a real receiver, and
  `serialpassthrough` against real Betaflight/ELRS tools.
- Intentional differences from upstream C++: HID keeps streaming failsafe
  reports during failsafe/passthrough, smoothing state resets on failsafe
  (unless failsafe hold is enabled), configurable failsafe timeout/hold,
  button hysteresis and expo profiles (defaults match upstream), USB VID:PID
  `1209:0001`, protocol string `0.2.0-fork`, legacy `status` returns JSON.
  Hardware comparison: [docs/upstream-comparison.md](docs/upstream-comparison.md).

## Build & test

Prerequisites: Rust stable with the `thumbv6m-none-eabi` target, `elf2uf2-rs`.

```powershell
cargo fmt --all -- --check
cargo clippy -p crsf-core --target x86_64-pc-windows-msvc --all-targets -- -D warnings
cargo test -p crsf-core --target x86_64-pc-windows-msvc   # 59 host tests
cargo build --release -p crsf-gamepad-rs
elf2uf2-rs target\thumbv6m-none-eabi\release\crsf-gamepad-rs firmware.uf2
python tools\crsf_debug.py --selftest                     # encoder self-test, no hardware
```

Hardware harness (Pico + USB-UART adapter on COM12 as the CRSF simulator; see
[docs/testing.md](docs/testing.md)):

```powershell
python tools\crsf_debug.py --sim COMx      # 240 checks, Pico CDC auto-detected
```

Latest verified state: 240/240 harness checks, 59/59 host unit tests, live
ELRS receiver working (~327 frames/s, `LinkStatistics` valid, HID 1000 Hz,
0 missed ticks). Companion tests live in [RP2040-CRSF-Companion](https://github.com/SSpicha/RP2040-CRSF-Companion)
(23/23 Node tests). Pushing a `v*` tag runs the release workflow, which
rebuilds `firmware.uf2`, writes `SHA256SUMS.txt` and publishes them to GitHub
Releases. Test details and scenario list: [docs/testing.md](docs/testing.md).

## Repository layout

```
crsf-core/       #![no_std] hardware-independent logic + host tests
firmware/        # embassy-rp firmware (binary crsf-gamepad-rs)
pages/           # redirect from the old Pages URL to RP2040-CRSF-Companion
tools/           # crsf_debug.py (simulator/HID/CLI harness), measure_perf.py, flash.py, compare_upstream.py
docs/            # cli.md, testing.md, upstream-comparison.md
```

## Documentation

- [docs/cli.md](docs/cli.md) — CLI protocol reference
- [docs/testing.md](docs/testing.md) — harness, tests and verification results
- [docs/upstream-comparison.md](docs/upstream-comparison.md) — hardware comparison vs upstream C++
- [RP2040-CRSF-Companion](https://github.com/SSpicha/RP2040-CRSF-Companion) — shared web companion (separate repo)
- [NOTICE.md](NOTICE.md) — attribution and ownership
- [LICENSE](LICENSE) — MIT License

## License

Licensed under the [MIT License](LICENSE) (`Copyright (c) 2026 SSpicha`).
Third-party Rust crates remain under their own licenses (see `Cargo.lock` and
crate metadata); the shared companion app is distributed separately from
[RP2040-CRSF-Companion](https://github.com/SSpicha/RP2040-CRSF-Companion)
under its own MIT license.
