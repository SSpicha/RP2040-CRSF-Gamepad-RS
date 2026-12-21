# CLI protocol reference

The fork exposes a CDC-ACM serial port (115200 8N1, USB VID:PID `1209:0001`,
protocol `0.2.0-fork`). Commands are newline-terminated lines:

- JSON replies are single-line JSON terminated by LF (like upstream). The
  fork prints no prompt; the upstream `# ` prompt is stripped by the companion
  app.
- Legacy text replies (`set smoothing`, `set cutoff`, `version`, `get ...`,
  `exit`, `serialpassthrough`) are terminated by CRLF.
- The CLI line buffer is 1024 bytes, so compact companion `app set map`
  payloads (~530 bytes) fit. Upstream C++ v4.2.0+ also uses a 1024-byte buffer
  and order-independent parsing; older upstream builds truncated at 256 bytes.
- Errors are JSON: `{"type":"error","msg":"..."}` (for example `bad cutoff`,
  `bad smoothing`, `bad axis index`, `min must be < max`, `bad baud`); unknown
  commands answer `{"type":"error","msg":"unknown","cmd":"..."}`.

## Fork-native commands

These return `{"type":"ok"}` and change RAM only; persist with `app save`.

| Command | Reply / notes |
|---|---|
| `app ping` | `{"type":"pong"}` |
| `app get proto` | `{"type":"proto","version":"0.2.0-fork"}` |
| `app get status` / `app get telemetry` | status JSON (37 keys, see below); legacy `status` returns the same JSON |
| `app get channels` | status JSON + `"channels":[16 raw 11-bit values]` |
| `app get map` | `{"type":"map","axes":[{ch,min,max,invert}×6],"buttons":[{idx,ch,th}×16]}` |
| `app get config` | `{"type":"config","version":4,"seq":N,"deadband":…,"smoothing":…,"cutoff_hz":…,"failsafe_ms":…,"failsafe_hold":…,"button_hysteresis":…,"profile":…,"profile_ch":…,"profile_th":…,"axes":[…],"buttons":[…],"expo0":[…6…],"expo1":[…6…]}` |
| `app set axis <0-5> ch\|min\|max\|invert <v>` | `{"type":"ok"}`; `ch` 0..15, `min`/`max` 0..2047 with min < max, `invert` 0/1 |
| `app set button <0-15> ch\|th <v>` | `{"type":"ok"}`; `ch` 0..15, `th` 0..2047 |
| `app set deadband <0-1000>` | `{"type":"ok"}` |
| `app set smoothing 0\|1\|on\|off\|true\|false` | `{"type":"ok"}` |
| `app set cutoff <hz>` | `{"type":"ok"}`; finite 0.1..1000 Hz |
| `app set failsafe <100-5000>` | `{"type":"ok"}`; failsafe timeout in ms (default 500) |
| `app set failsafe_hold 0\|1\|on\|off\|true\|false` | `{"type":"ok"}`; hold last output during failsafe (default off) |
| `app set hysteresis <0-500>` (alias `button_hysteresis`) | `{"type":"ok"}`; button hysteresis half-band in raw counts (default 0) |
| `app set profile <0-1>` | `{"type":"ok"}`; manual expo profile (default 0), used while no switch channel is configured |
| `app set profile_ch <0-15\|off\|none\|manual>` | `{"type":"ok"}`; RC channel selecting Profile 2 while `raw > profile_th`; `off` = manual selection (stored as 16) |
| `app set profile_th <0-2047>` | `{"type":"ok"}`; profile switch threshold in raw counts (default 1500) |
| `app set expo <profile 0-1> <axis 0-5> <0-100>` | `{"type":"ok"}`; expo percentage for that profile and axis (0 = linear, default) |
| `app reset` | `{"type":"ok","reset":true}`; factory defaults in RAM, not saved until `app save` |
| `app save` | `{"type":"ok","saved":true,"seq":N}`; writes config to flash (erase, write, read-back verify, `seq += 1`) |
| `app reboot` (alias `reboot`) | `{"type":"ok","rebooting":true}` then system reset |
| `dfu` / `bootloader` | `{"type":"ok","msg":"rebooting_to_bootloader"}` then ROM USB bootloader (`RPI-RP2`) |
| `serialpassthrough [baud]` | raw CDC↔UART bridge, default 420000 (see below) |
| `serialpassthrough <port> <baud>` | same, Betaflight CLI style (last token = baud) |
| `set smoothing on\|off` | text `Smoothing: ON` / `Smoothing: OFF` (upstream legacy command; RAM only on the fork, use `app save` to persist) |
| `set cutoff <hz>` | text `Cutoff: <hz> Hz` (validated 0.1..1000; RAM only on the fork, use `app save` to persist) |
| `version` | `Betaflight / RP2040-CRSF-RS (fork) 0.2.0` |

## Upstream-compatible commands

These use upstream reply shapes and **auto-save immediately to flash**
(`seq += 1`) like upstream does to its EEPROM.

| Command | Reply / notes |
|---|---|
| `get <...>` | `serialrx_provider = CRSF` if the line contains `serialrx_provider`, otherwise `OK` |
| `app sub telemetry <ms>` | `{"type":"ack","stream":"telemetry","interval_ms":N}`; `N` clamped to 50..2000; pushes status JSON including 16 raw `channels` immediately and then every `N` ms |
| `app unsub` | `{"type":"ack","stream":"off"}`; stops the telemetry stream |
| `app set axis <idx> <ch>` | `{"type":"ack","set":"axis"}`; errors `invalid_axis_or_channel` / `bad_format` |
| `app set button <idx> <ch> <th>` | `{"type":"ack","set":"button"}`, `th` 900..1900; errors `invalid_button_mapping` / `bad_format` |
| `app set defaults` | `{"type":"ack","set":"defaults"}`; resets axis channels to 0..5, button channels to CH7..CH16 + CH7..CH12 and thresholds to 1500; keeps calibration (min/max/invert), deadband and smoothing |
| `app set map <json>` | `{"type":"ack","set":"map"}` or `{"type":"error","msg":"bad_map_json"}`; format below |
| `exit` | text `Rebooting...` then reset (upstream alias of `reboot`) |

Dual syntax is resolved by the field keyword: `app set axis 0 3` (2 arguments)
is the upstream format, while `app set axis 0 ch 3` / `app set axis 0 max 1500`
is fork-native. Likewise `app set button 0 4 1600` is upstream format and
`app set button 0 ch 4` / `app set button 0 th 1600` is fork-native.

### `app set map <json>`

A flat JSON object:

- required: `a0..a5` (axis channels 0..15) and `b0..b15` (button channels 0..15);
- optional: `t0..t15` thresholds (900..1900, default 1500), `min0..min5` and
  `max0..max5` calibration (0..2047, defaults 172 and 1811, `min < max`
  enforced), `inv0..inv5` inversion (0/1, default 0);
- unknown keys are ignored; omitted optional fields reset to the defaults
  above (they do not keep the previous map);
- on any validation error the reply is `{"type":"error","msg":"bad_map_json"}`
  and the configuration is left unchanged.

The companion app sends this command with a compact payload of about 540 bytes.

## `app get status` fields

The status JSON has 37 keys: all 24 upstream companion-web fields plus the
fork extras (`packets`, the `hid_*` metrics, the fork settings `failsafe_ms`,
`failsafe_hold`, `button_hysteresis`, `profile`, `profile_ch`, `profile_th`,
`profile_active`, and the two `expo0`/`expo1` arrays). A telemetry push adds
`"channels":[…]`; `app get status` and `app get channels` do not.

| Key | Meaning |
|---|---|
| `type` | `"status"` |
| `proto` | `"0.2.0-fork"` (upstream `1.0`) |
| `uptime_ms` | milliseconds since boot |
| `mode` | `"gamepad"` or `"passthrough"` |
| `packets` | fork: RC frames received since boot |
| `packet_rate_hz` | RC frames per second in the last 1 s window |
| `link_active` | true if the newest RC frame is at most `failsafe_ms` old (default 500 ms) |
| `last_packet_age_ms` | age of the newest RC frame; `failsafe_ms + 1` while inactive (`501` by default) |
| `link_quality_pct` | upstream formula, see below |
| `rf_stats_valid` | true if a `LinkStatistics` frame arrived within 2 s |
| `rf_lq_pct` | last uplink link quality from `LinkStatistics` (kept after expiry) |
| `rf_uplink_rssi_dbm` | `-uplink_rssi_1` from `LinkStatistics` |
| `rf_uplink_snr_db` | uplink SNR from `LinkStatistics` |
| `rf_stats_age_ms` | age of `LinkStatistics`; `0` when invalid |
| `smoothing` | bool |
| `cutoff_hz` | one decimal, e.g. `50.0` |
| `deadband` | raw counts |
| `failsafe_ms` | fork: failsafe timeout in ms (100–5000, default 500) |
| `failsafe_hold` | fork: `true` = hold last output during failsafe, `false` = safe axes (default) |
| `button_hysteresis` | fork: button hysteresis half-band in raw counts (0–500, default 0) |
| `profile` | fork: manual expo profile (0 or 1, default 0) |
| `profile_ch` | fork: switch channel index 0–15, or 16 = manual selection (`PROFILE_CH_OFF`) |
| `profile_th` | fork: profile switch threshold in raw counts (0–2047, default 1500) |
| `profile_active` | fork: expo profile currently applied (0 or 1) — the manual profile, or 1 while the switch channel is above `profile_th` |
| `expo0`, `expo1` | fork: 6-number arrays of expo percentages (X, Y, Z, RX, RY, RZ) for Profile 1 and Profile 2 (0–100, default all 0) |
| `loop0_hz` | fork: HID tick rate; upstream: core 0 loop rate |
| `loop1_hz` | fork: UART reads with data per second; upstream: core 1 loop rate |
| `process_avg_us`, `process_p95_us`, `process_max_us` | fork: snapshot + PT1 + HID report build (max/p95/avg over up to 64 samples per 1 s window); upstream: axis/button processing |
| `transport_overflow` | cumulative UART RX error/overrun count |
| `transport_max_buffered` | largest single UART read in bytes |
| `mem_free` | fork: free RAM below the current stack pointer (no heap); upstream: free heap |
| `hid_hz` | fork: HID reports actually handed to the USB endpoint in the last 1 s window |
| `hid_jitter_max_us` | fork: maximum interval between 1 kHz HID tick wakeups in that window |
| `hid_missed_ticks` | fork: tick intervals that exceeded 1.5 ms |

`link_quality_pct`: if the link is active and `rf_stats_age_ms < 2000`,
`clamp(rf_lq_pct - rf_stats_age_ms * 0.02, 0, 100)`; otherwise if active,
`clamp(min(packet_rate_hz / 2.5, 100) - last_packet_age_ms * 0.12, 0, 100)`;
0 while inactive (integer truncation like upstream).

HID cadence: the 1 kHz tick task generates reports and signals the newest one
to a separate USB sender task, so waiting for the host to poll the IN endpoint
never delays the tick. If the host temporarily stops polling, intermediate
reports are overwritten and it receives the latest state when polling resumes
(`hid_hz` then reflects the fewer reports actually sent, while the tick
metrics stay clean). Only firmware-side stalls such as a flash page program
(one ~8–11 ms tick, `hid_missed_ticks=1..2` during `app save` or an
auto-saving command) or the sector-reuse erase once per 32 saves (~25 ms)
appear in `hid_jitter_max_us`.

## PT1 smoothing

Per-axis first-order low-pass filter evaluated at the 1 kHz HID tick with the
measured tick `dt`: `rc = 1/(2π·cutoff)`, `alpha = dt / (rc + dt)`. Cutoff is
0.1–1000 Hz, default 50.0 Hz, smoothing default off. When the link is
inactive, the HID report is the failsafe report (`[0, 0, -32767, 0, 0, 0]`,
no buttons) and the filter state is reset to it, so recovery ramps from the
failsafe axis values instead of a stale state.

## Failsafe and button hysteresis

- **Timeout**: the link is active while the newest RC frame is at most
  `failsafe_ms` old (100–5000 ms, default 500). Strictly older (or no frame
  since boot) is failsafe. With the default timeout the behaviour matches
  upstream (`link_active` false after >500 ms, `last_packet_age_ms` 501).
- **Safe failsafe** (`failsafe_hold = false`, default): the HID report is
  `[0, 0, -32767, 0, 0, 0]` with all buttons released; the PT1 state and
  button hysteresis state are reset to it, so recovery ramps from the safe
  values.
- **Hold failsafe** (`failsafe_hold = true`): once an active report has been
  emitted, failsafe holds the last axes and button bitmask unchanged (the PT1
  state is kept, so recovery continues from the held values without a jump;
  stale channel changes do not leak through). Before the first active report
  it emits the safe report. Turning hold off while the link is stale returns
  to the safe report immediately.
- **Button hysteresis**: with `button_hysteresis = h` (0–500 counts, default
  0) a released button presses when `raw > th + h` and a pressed button stays
  pressed while `raw > th - h` (releases at `raw <= th - h`), so values in the
  band `[th - h, th + h]` keep their state. `h = 0` is the upstream rule
  `raw > th`. Thresholds are still 900..1900 for `app set map` / upstream
  commands; the fork-native `app set button <idx> th <v>` accepts 0..2047.
  Failsafe resets the pressed state (safe mode) or holds it (hold mode).

## Expo profiles

Each axis value is mapped from raw counts to signed 16-bit (clamp, center,
deadband, calibration, invert) and then passed through the expo curve of the
active profile:

```
x = v / 32767                      (normalized axis, -1..1)
e = expo_pct / 100                 (0..100%)
y = (1 - e) * x + e * x * x * x
out = round(y * 32767)  clamped to -32767..32767
```

- `expo_pct = 0` returns `v` bit-exactly (no f32 round trip), so the default
  all-zero profiles keep the upstream linear parity.
- `expo_pct = 100` is a pure cubic: a stick at half deflection (16383) maps
  to ~4096 instead of 16383, softening the centre while keeping full scale at
  ±32767. The curve is odd (`apply_expo(-v) == -apply_expo(v)`).
- The curve is evaluated in integer fixed point (Q30 for x/x²/x³, Q16 blend
  weight) to keep the 1 kHz tick free of software-float work on the FPU-less
  Cortex-M0+: `0%` is bit-exact, and non-zero expo stays within ±1 LSB of the
  f32 formula (e.g. 16383 at 100% → 4095).
- There are two profiles (index 0/1 = Profile 1/2), each with six expo values
  in HID axis order X, Y, Z, RX, RY, RZ (0–100%, default 0). Expo is applied
  after calibration and inversion.
- **Selection**: with `profile_ch` = 16 (`off`, default) the manual `profile`
  is used. With `profile_ch` = 0..15, Profile 2 is active while that raw
  channel is strictly above `profile_th` and Profile 1 otherwise; the manual
  `profile` value is then ignored. `profile_active` in the status JSON reports
  which profile is currently applied. Switching profiles changes the target
  axis values; with PT1 smoothing enabled the change is smoothed like any
  other target step.

## Passthrough mode (`serialpassthrough`)

Replies with the upstream text line `Entering Passthrough mode...`, switches
UART0 to the requested baud (1200–4 000 000; invalid values return a JSON
`bad baud` error and stay in CLI), then bridges bytes transparently in both
directions (8-bit clean, no line/JSON processing): CDC OUT → UART0 TX,
UART0 RX → CDC IN. CRSF parsing and the CLI are suspended; HID keeps its
1 kHz cadence and reports failsafe while bypassed. Config in flash is
untouched.

Exit is automatic, back into gamepad mode at 420000 baud, by MCU reset on:

- 5 s without any byte after traffic has flowed (upstream watchdog);
- host closing CDC / dropping DTR;
- USB CDC read/write error.

## Config validation and flash record

Validation: `min < max`, calibration 0..2047, axis/button/channel indices in
range, deadband 0..1000, cutoff finite 0.1..=1000 Hz, map thresholds
900..1900, failsafe timeout 100..=5000 ms, button hysteresis 0..=500 counts,
profile 0..1, profile_ch 0..=16, profile_th 0..=2047, expo 0..=100 per profile
and axis.

Flash record: magic `CRSF`, version 4, `seq`, 120 bytes total (deadband, axes,
buttons, smoothing flag, f32 cutoff, u16 failsafe_ms, u16 button_hysteresis,
u8 failsafe_hold, u8 profile, u8 profile_ch, u16 profile_th, 2×6 u8 expo,
CRC32). The last two 4 KiB sectors of the 2 MiB flash (`0x1FE000`,
`0x1FF000`) form an append-only log: each sector has 32 slots of 128 bytes
holding one record each.

- A save scans both sectors, picks the newest valid record (highest `seq`,
  CRC32 and field validation) and programs the next erased slot of that
  sector. That is a single page program with no sector erase (~8 ms HID stall
  instead of ~20 ms for the previous erase-every-save layout).
- When the active sector is full (32 records), the other sector is erased and
  reused; all its records are older than the newest record, which stays intact
  in the active sector. This erase happens once per 32 saves (~25 ms stall).
- A record torn by power loss or corrupted fails validation and is skipped
  (its slot is never overwritten in place): the previous valid record is
  loaded and the next save appends after the damaged slot.
- After programming, the slot is read back and verified before `app save`
  reports success.
- Upstream-compatible mutating commands (`app set map`, `app set axis`,
  `app set button`, `app set defaults`) apply and save as one step: if the
  flash write fails, the RAM configuration is rolled back to the previous
  values and the reply is `{"type":"error","msg":"flash_write_failed"}`.
  Fork-native setters only touch RAM, so a failed `app save` leaves the
  unsaved values in RAM (and the previous saved record in flash).
- Backward compatible: records written by the previous single-record layout at
  offset 0 of a sector are read as slot 0; legacy 94-byte version 1 records
  are decoded with smoothing off / 50 Hz defaults, legacy 99-byte version 2
  records with `failsafe_ms = 500`, `failsafe_hold = false`,
  `button_hysteresis = 0`, and legacy 104-byte version 3 records with
  `profile = 0`, `profile_ch = 16` (manual), `profile_th = 1500`,
  `expo0 = expo1 = [0; 6]` (axes/buttons/deadband/smoothing/cutoff/failsafe
  fields and `seq` are preserved).
