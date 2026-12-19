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
| PT1 axis smoothing (configurable cutoff, 0.1–1000 Hz) | ✅ | default off, 50 Hz; applies to the 6 axes at HID rate; state resets to failsafe report when link is inactive |
| Failsafe after 500 ms without frames | ✅ | valid HID report: sticks centered, throttle −32767, buttons released (smoothing bypassed) |
| Device metrics in status (`hid_hz`, `hid_jitter_max_us`, `hid_missed_ticks`) | ✅ | measured on device |
| Config persistence in flash | ✅ | last two 4 KiB sectors, CRC32 record v2 (99 B), alternating slots, verify-after-write; v1 records migrate with smoothing defaults |
| CLI: `app get status/channels/map/config`, `app set ...`, `app save/reset/reboot` | ✅ | see protocol below |
| `dfu` / `bootloader` | ✅ | ROM `reset_to_usb_boot` → `RPI-RP2` |
| CRSF simulator harness over USB-UART | ✅ | `tools/crsf_debug.py`, 131 checks |
| `serialpassthrough` raw CDC↔UART bridge | ✅ | text reply + raw bytes, custom baud, 5 s idle watchdog + DTR-drop exit, HID stays at 1 kHz failsafe |
| Comparison against upstream C++ on the same Pico + CH340 | ✅ | [docs/upstream-comparison.md](docs/upstream-comparison.md), `tools/compare_upstream.py` (mapping/buttons/PT1 parity; failsafe, CLI, config and HID cadence differences) |
| ELRS Configurator end-to-end (real receiver) | ⏳ | protocol shape matches upstream; verify with receiver |
| WS2812 status LED on GP16 (upstream colors) + plain LED on GP25 | ✅ | PIO+DMA 800 kHz GRB, brightness 40: orange 150 ms blink = passthrough, red 500 ms blink = failsafe, green = active link, cyan = active link with smoothing; GP25 on while active |
| Profiles, Expo/rates | ⏳ | not ported yet |
| XInput / VID-PID spoof | ❌ | deliberately not implemented yet |

Latest verified run on real hardware (RP2040 Pico + CH340 adapter, no receiver):
**131/131 harness checks**, **24/24 host unit tests**, `hid_hz=1000`,
`hid_missed_ticks=0`, `hid_jitter_max_us≈1.0–1.3 ms` at idle/streaming
(one 1.54 ms tick in a single 1 s window right after enabling smoothing under
rapid CLI polling; cleared to 0 in the next window). PT1 smoothing is verified
end-to-end over USB: 5 Hz cutoff yields 15 distinct intermediate HID values
per 200 ms step (`0 → 9453 → 16683 → … → 32766`), monotonic in both directions,
persists across `app save`/`app reboot`, and disabling it makes the next step
instant. v1→v2 flash migration was verified on the first boot (v1 record
seq 8 decoded as version 2, `smoothing=false`, `cutoff_hz=50.0`, axes/buttons
preserved). Passthrough was verified bidirectionally at 420000 and 115200 baud
(65/65 and 60/60 raw bytes exact), idle watchdog reboot measured at 5.03 s,
CDC-close exit at 0.94 s. UF2 is 182272 B after replacing slow `f32` JSON
formatting with integer tenths formatting. The previous firmware build was
also confirmed working with a real CRSF receiver attached; a visual check of
the cyan LED with smoothing on remains for the user.

## Layout

```
crsf-core/   #![no_std] hardware-independent logic + tests (runs on host)
  axis mapping, HID report builder, failsafe, JSON replies, CLI parsing, config codec, LED patterns
firmware/    # embassy-rp firmware (binary crsf-gamepad-rs)
  USB composite, UART task (CRSF / passthrough), 1 kHz HID task, WS2812 LED task, CDC CLI, flash slots
tools/       # crsf_debug.py: CRSF simulator + HID reader + CLI checker; flash.py: UF2 flashing;
             # compare_upstream.py: side-by-side run/report against upstream C++
docs/        # upstream-comparison.md: hardware comparison report (same Pico + CH340)
```

Architecture: single core, no dual-core sync, no async mutexes; shared state
is `Mutex<CriticalSectionRawMutex, Cell<...>>` with single-writer semantics.

## Build & flash

Prerequisites: Rust stable, `thumbv6m-none-eabi` target, `elf2uf2-rs`.

```powershell
rustup target add thumbv6m-none-eabi
cargo install elf2uf2-rs

cargo test -p crsf-core --target x86_64-pc-windows-msvc   # 24 host tests
cargo build --release -p crsf-gamepad-rs
elf2uf2-rs target\thumbv6m-none-eabi\release\crsf-gamepad-rs firmware.uf2
```

Flash: hold BOOTSEL, plug Pico, copy `firmware.uf2` to `RPI-RP2`. Once the
fork is running, `dfu`/`bootloader` over the CDC port reboots straight into
the bootloader (no BOOTSEL needed).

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
app set smoothing 0|1|on|off|true|false     -> {"type":"ok"}
app set cutoff <hz>                         -> {"type":"ok"} (0.1..1000)
app reset                                  -> defaults in RAM (not saved until `app save`)
app save                                   -> write config to flash, seq += 1, verified read-back
app reboot                                 -> system reset (config reloads from flash)
dfu | bootloader                           -> reboot to USB bootloader (RPI-RP2)
serialpassthrough [baud]                   -> raw CDC <-> UART bridge, default 420000
serialpassthrough <port> <baud>            -> same, Betaflight CLI style (last token = baud)
set smoothing on|off                       -> upstream text reply: `Smoothing: ON|OFF`
set cutoff <hz>                            -> upstream text reply: `Cutoff: <hz> Hz`
version                                    -> Betaflight-style identification
```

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
- 5 s without any byte after traffic has flowed (upstream watchdog, tested: 5.03 s);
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
packing), sends them over the adapter, reads Windows HID input reports via
`hid.dll` and queries the Pico CLI.

```powershell
python tools\crsf_debug.py --sim COMx      # Pico CDC auto-detected (VID 1209:0001)
python tools\crsf_debug.py --selftest      # encoder checks only, no hardware
```

Scenarios (131 checks):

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

## Next steps

- Verify `serialpassthrough` against the real ELRS Configurator and a receiver.
- More config fields: expo/rates, profiles, button modes.
- Board profiles / pin config, configurable LED pin/brightness.
- Decide licensing with the upstream author before any public release.
