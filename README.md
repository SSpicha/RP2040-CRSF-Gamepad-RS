# RP2040-CRSF-Gamepad-RS (independent Rust fork)

An **independent fork** of [SSpicha/RP2040-CRSF-to-USB-Gamepad](https://github.com/SSpicha/RP2040-CRSF-to-USB-Gamepad)
rewritten in Rust (embassy) for RP2040. It is not a new upstream version and
is not affiliated with or endorsed by the upstream author. See
[NOTICE.md](NOTICE.md) for attribution and licensing status before publishing.

Goal: a cleaner, testable alternative implementation — composite USB
(CDC-ACM CLI + HID gamepad), CRSF via the `crsf` crate, deterministic 1 kHz
HID cadence, flash-persistent configuration, host unit tests on the same code
that runs on the MCU.

## Status

| Feature | Status | Notes |
|---|---|---|
| Composite USB: CDC-ACM + HID gamepad (VID 0x1209 / PID 0x0001) | ✅ | Windows enumerates as game controller + COM port |
| Custom HID descriptor: 6×i16 axes + 32 buttons, no report ID | ✅ | 16-byte report, 1 kHz tick via `Timer::at` |
| CRSF parsing | ✅ | `crsf` 2.0.1 crate, `RcChannelsPacked` |
| Axis scaling / deadband / invert | ✅ | parity with upstream C++ including 991-center asymmetry |
| Buttons (16) with configurable channel + threshold | ✅ | default CH7..CH16 + CH7..CH12 repeat |
| Failsafe after 500 ms without frames | ✅ | valid HID report: sticks centered, throttle −32767, no buttons |
| Device metrics in status (`hid_hz`, `hid_jitter_max_us`, `hid_missed_ticks`) | ✅ | measured on device |
| Config persistence in flash | ✅ | last two 4 KiB sectors, CRC32 record, alternating slots, verify-after-write |
| CLI: `app get status/channels/map/config`, `app set ...`, `app save/reset/reboot` | ✅ | see protocol below |
| `dfu` / `bootloader` | ✅ | ROM `reset_to_usb_boot` → `RPI-RP2` |
| CRSF simulator harness over USB-UART | ✅ | `tools/crsf_debug.py`, 91 checks |
| `serialpassthrough` (ELRS Configurator) | ⏳ | returns `passthrough_not_yet` |
| Smoothing (PT1), profiles, Expo/rates, WS2812 | ⏳ | not ported yet |
| XInput / VID-PID spoof | ❌ | deliberately not implemented yet |

Latest run on real hardware (RP2040 Pico + CH340 adapter, no receiver):
**91/91 harness checks**, 15/15 host unit tests, `hid_hz=1000`,
`hid_missed_ticks=0`, `hid_jitter_max_us≈1.0–1.3 ms`.

## Layout

```
crsf-core/   #![no_std] hardware-independent logic + tests (runs on host)
  axis mapping, HID report builder, failsafe, JSON replies, config codec
firmware/    # embassy-rp firmware (binary crsf-gamepad-rs)
  USB composite, CRSF task, 1 kHz HID task, CDC CLI, flash config slots
tools/       # crsf_debug.py: CRSF simulator + HID reader + CLI checker
```

Architecture: single core, no dual-core sync, no async mutexes; shared state
is `Mutex<CriticalSectionRawMutex, Cell<...>>` with single-writer semantics.

## Build & flash

Prerequisites: Rust stable, `thumbv6m-none-eabi` target, `elf2uf2-rs`.

```powershell
rustup target add thumbv6m-none-eabi
cargo install elf2uf2-rs

cargo test -p crsf-core --target x86_64-pc-windows-msvc   # 15 host tests
cargo build --release -p crsf-gamepad-rs
elf2uf2-rs target\thumbv6m-none-eabi\release\crsf-gamepad-rs firmware.uf2
```

Flash: hold BOOTSEL, plug Pico, copy `firmware.uf2` to `RPI-RP2`. Once the
fork is running, `dfu`/`bootloader` over the CDC port reboots straight into
the bootloader (no BOOTSEL needed).

## Wiring

- USB‑UART adapter **3.3 V TTL** (CP2102/FT232/CH340) at **420000 8N1**:
  `TX → GP1 (pin 7)`, `GND → GND`. Optional `RX ← GP0 (pin 1)`.
- CRSF receiver: `TX → GP1`, `GND → GND` (same UART0 RX).
- Status LED: GP25 (on when link active).

## CLI protocol (over CDC, JSON lines)

```
app ping                                   -> {"type":"pong"}
app get proto                              -> {"type":"proto","version":"0.2.0-fork"}
app get status | status                    -> status (link_active, last_packet_age_ms, packets, hid_*)
app get telemetry                          -> alias for status
app get channels                           -> status + "channels":[16 raw values]
app get map                                -> axes + buttons mapping JSON
app get config                             -> full config + seq
app set axis <0-5> ch|min|max|invert <v>
app set button <0-15> ch|th <v>
app set deadband <0-1000>
app reset                                  -> defaults in RAM (not saved until `app save`)
app save                                   -> write config to flash, seq += 1, verified read-back
app reboot                                 -> system reset (config reloads from flash)
dfu | bootloader                           -> reboot to USB bootloader (RPI-RP2)
serialpassthrough <baud>                   -> not implemented yet
version                                    -> Betaflight-style identification
```

Config validation: min < max, values 0..2047, axis/button/channel indices in
range. Flash record: magic `CRSF`, version 1, seq, 94 bytes total, CRC32;
slots at offsets `0x1FE000` and `0x1FF000` (last 8 KiB of 2 MiB flash),
alternating writes so a failed save cannot destroy the previous record.

## Debugging without a receiver

`tools/crsf_debug.py` plays the CRSF transmitter: builds real
`RcChannelsPacked` frames (CRC8 DVB‑S2 over type+payload, 11-bit LSB-first
packing), sends them over the adapter, reads Windows HID input reports via
`hid.dll` and queries the Pico CLI.

```powershell
python tools\crsf_debug.py --sim COMx      # Pico CDC auto-detected (VID 1209:0001)
python tools\crsf_debug.py --selftest      # encoder checks only, no hardware
```

Scenarios (91 checks):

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

## Next steps

- `serialpassthrough <baud>` (needs a rework of UART/CDC ownership) and
  ELRS Configurator compatibility check.
- More config fields: per-axis invert already there; smoothing cutoff,
  expo/rates, profiles, button modes.
- Board profiles / pin config, WS2812 status LED.
- Decide licensing with the upstream author before any public release.
