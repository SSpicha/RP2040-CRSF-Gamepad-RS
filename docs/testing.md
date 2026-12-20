# Testing and verification

## Host unit tests (`crsf-core`)

```powershell
cargo test -p crsf-core --target x86_64-pc-windows-msvc   # 59 tests
cargo clippy -p crsf-core --target x86_64-pc-windows-msvc --all-targets -- -D warnings
cargo fmt --all -- --check
```

The `no_std` logic crate is tested on the host: CRSF framing/CRC and
`LinkStatistics` decoding, axis mapping/deadband/invert, HID report building
and buttons, failsafe (configurable timeout, safe vs hold-last output, state
reset/recovery), PT1 smoothing (lazy f32 seeding, cached `rc` recomputed on
cutoff change, cached-targets builder matching the wrapper), button hysteresis
(band hold/release, h = 0 single threshold fast path, state reset on safe
failsafe), expo curve (integer fixed-point within ±1 LSB of the f32 formula,
0% bit-exact identity, 100% cubic, odd symmetry, monotonicity, clamping) and
profile selection (manual profile vs channel switch above threshold, report
output, status JSON), hold with smoothing off and smoothing toggles,
config codec v1/v2/v3/v4 round-trip and validation (including
v2→v3 migration with failsafe/hysteresis defaults and v3→v4 migration with
expo/profile defaults), the append-only config log (appends without erasing
until both sectors fill, sector reuse/erase, legacy v1 and single-record
layout compatibility, torn/corrupt records), JSON status/config/map
formatting, `link_quality_pct` formulas, `app set map` parsing, passthrough
baud parsing and LED patterns.

Six deterministic fuzz-style robustness tests (xorshift64 PRNG, no extra
dependencies) cover: random CRSF byte streams and chunk boundaries with
injected `RcChannelsPacked`/`LinkStatistics` frames (parser stays bounded,
makes progress and decodes the injected frames in order), pure random garbage,
random and structured `app set map` JSON (every accepted map must encode and
decode cleanly; out-of-range overrides are rejected), random config-log slots
and bit-flipped records (no flipped record ever passes CRC32 validation), and
random `serialpassthrough` command lines.

## Companion web tests (`companion-web/`)

```powershell
cd companion-web
npm ci
npm test              # 23 Node tests (node --test, TypeScript type stripping)
npm run build         # tsc -b + vite build -> dist/index.html (single file)
```

- `tests/protocol.test.ts` — axis order, default/custom map payload,
  validation rules, clone helpers, fork protocol detection, settings ranges
  (cutoff, deadband, failsafe timeout 100–5000 ms, button hysteresis 0–500;
  fork-only drafts ignored for upstream firmware), cutoff/uptime formatting,
  tone helpers, demo frames, axis presets (AETR/TAER), calibration
  capture/apply rules, map JSON export/import round-trip and rejections,
  telemetry history capping and sparkline geometry, expo profile validation
  (profile 0–1, switch channel off/0–15, threshold 0–2047, expo 0–100 per
  profile/axis) and the demo profile fields.
- `tests/serialService.test.ts` — newline-delimited JSON parsing, split
  chunks, `# ` prompt stripping, plain text lines, parse errors,
  `sendAndWait` matching/timeout/disconnect, `onClosed`, stale watchdog.

The built single-file page was checked in Chromium (demo mode, no console
errors, `npm audit` reports 0 vulnerabilities): all panels render and were
exercised in the page — 17 telemetry cards, 4 history sparklines, 16 channel
bars, gamepad preview (Mode 2 / Mode 1 labels switch), calibration wizard
(start → live samples → `Use captured values` writes min/max into the
editor), TAER preset (X←CH2, Z←CH1, RX←CH4), mapping editor and console.
The Gamepad API panel shows an explanatory placeholder when no controller is
present; with the Pico connected it lists the Windows gamepad and its live
axes/buttons once the controller sends input. The fork settings controls
(failsafe timeout, failsafe hold toggle, button hysteresis) render in demo
mode with the demo status values 500 ms / unchecked / 0 counts, and the expo
profile block shows 6 axis rows × 2 profile inputs with manual/switch
selection controls and the active profile label; editing Profile 2 X updated
only that input (0 → 50).

## Hardware simulator harness (`tools/crsf_debug.py`)

`tools/crsf_debug.py` plays the CRSF transmitter: it builds real
`RcChannelsPacked` frames (CRC8 DVB-S2 over type + payload, 11-bit LSB-first
packing) and `LinkStatistics` (0x14) frames, sends them over a USB-UART
adapter, reads Windows HID input reports via `hid.dll` and queries the Pico
CLI. The simulator paces frames with `time.perf_counter()` (on Windows
`time.monotonic()` is 15.6 ms `GetTickCount64`, which capped the stream at
~64 Hz).

Requirements: RP2040 running the fork (CDC port auto-detected by VID
`1209:0001`) and a 3.3 V USB-UART adapter at 420000 8N1, adapter TX → GP1;
for passthrough scenarios also adapter RX ← GP0. Do not drive GP1 from the
adapter and a real receiver at the same time.

```powershell
python tools\crsf_debug.py --sim COMx      # full hardware run (240 checks)
python tools\crsf_debug.py --selftest      # encoder checks only, no hardware
```

Scenarios:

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
11. Config: setters (incl. failsafe 750 ms, failsafe hold on, hysteresis 25,
    profile 1, profile_ch 7, profile_th 1650, expo `0 2 30` / `1 5 100`),
    live HID remap (clamp+invert, button move), JSON validation errors,
    `app save`, `app reboot`, persistence of all fields across reboot,
    `app reset` + save defaults + HID default mapping.
12. Passthrough: bad-baud rejection, `serialpassthrough 420000` reply, exact
    raw bytes both directions at 420000, failsafe HID at 1 kHz, idle watchdog
    reboot at ~5 s, gamepad restore; `serialpassthrough 0 115200` exact bytes
    at 115200; CDC close → reboot → CRSF/HID restored.
13. PT1 smoothing: default config/status fields (off, 50 Hz, version 4,
    failsafe 500 ms/hold off/hysteresis 0, profile 0/ch 16/th 1500, expo all
    0), invalid smoothing/cutoff rejection, legacy `set smoothing on` /
    `set cutoff 5`
    text replies, step response (many intermediate HID values, monotonic,
    settles at full scale, both directions), `app save` + `app reboot`
    persistence, live disable → instant step, `app reset` defaults.
14. Extended status + RF stats + telemetry stream: all 24 upstream keys plus
    fork metrics, `mode`/`uptime_ms`/packet rate/loop/process/transport
    values, `LinkStatistics` parsing and live updates, `link_quality_pct` from
    RF LQ, stale RF stats after 2 s (age 0, rate-based fallback),
    `app sub telemetry 100` ack + immediate pushes with raw `channels` at
    ~100 ms cadence, `app unsub` ack and silence afterwards, interval clamping
    50..2000 ms, CLI still responsive.
15. Upstream CLI compat: `get serialrx_provider` → `serialrx_provider = CRSF`,
    other `get` → `OK`; `app set axis 0 3` ack + auto-save (calibration
    untouched) while fork-native `app set axis 1 ch 2` still replies
    `{"type":"ok"}` without saving; `app set button 0 4 1600` ack; upstream
    error messages; 549-char `app set map` payload → ack, exact map, live HID
    remap, auto-save, seq +1, keeps deadband/smoothing; invalid maps rejected
    (`min >= max`, calibration > 2047, threshold outside 900..1900, malformed
    JSON) without changing saved config; `app set defaults` ack + auto-save,
    restores mapping/buttons/thresholds and keeps calibration/deadband/smoothing.
16. `exit` → `Rebooting...` + reboot; auto-saved map/calibration/defaults
    persist across the reboot and HID uses them after recovery.
17. Configurable failsafe + button hysteresis: status default fields;
    rejection of out-of-range/invalid `failsafe` (99, 5001, abc),
    `failsafe_hold` (maybe) and `hysteresis` (−1, 501); failsafe timeout
    1500 ms keeps `link_active` true and holds X/Z at ~750 ms of silence and
    enters failsafe after >1500 ms (`last_packet_age_ms` 1501, safe axes),
    then recovers; hold mode keeps X=32767/Z=−32767/buttons 0x401 through
    silence and ignores stale input changes; turning hold off immediately
    restores the safe report; hysteresis 25 keeps 1505 released, presses at
    1526 (buttons 0+10), stays pressed at 1505, releases at 1474, stays
    released at 1502 from the released state; hysteresis 0 presses at 1501.
18. Expo profiles: default config v4 and status fields; rejection of invalid
    `profile` (2), `profile_ch` (17, maybe), `profile_th` (2048, −1) and
    `expo` (profile 2, axis 6, percent 101/−5, missing value); `app set expo`
    edits only the addressed profile/axis; manual Profile 1 keeps exact linear
    parity (raw 1401 → X=16383), manual Profile 2 with X expo 100% gives the
    cubic X=4096 (= expected 4096) while other axes stay linear; channel
    switch on CH7 > 1500 selects Profile 1 at raw 1500 (X=16383) and
    Profile 2 at raw 1501 (X=4096), `profile_ch off` returns to the manual
    profile; profile/expo settings persist across `app save` + `app reboot`
    (manual profile 2 active, X=4096, Z expo 60 gives Z=9010 vs expected
    9011). Cleanup `app reset` + `app save` leaves factory defaults saved.

### Latest verified results

The harness resets the device to saved factory defaults (`app reset` +
`app save`) before the first check, so a user configuration or an interrupted
earlier run cannot leak into the results; serial writes use a timeout so a
stalled USB CDC endpoint fails fast instead of hanging the run.

RP2040 Pico + CH340 adapter (no receiver), current main firmware `firmware.uf2`
215,552 B, SHA256 `CA42F16B…` (post-v0.2.1 HID-tick performance pass; the
v0.2.1 release assets are the earlier 215,040 B builds and are unchanged):

- **240/240** harness checks on the optimized build (also passed on the
  previous optimization revision and on the v0.2.1 firmware), **59/59** host
  unit tests, 23/23 companion Node tests, `hid_hz=1000–1001`,
  `hid_missed_ticks=0`, `hid_jitter_max_us` ≈ 1.0–1.4 ms at idle/streaming.
  The 1 kHz HID tick is decoupled from USB IN writes (the tick task signals
  the newest report; a separate sender task awaits the host), so windows
  measured right after boot and during CLI/telemetry polling stay at
  ~1.0–1.1 ms with 0 missed ticks, where a stalled host poll could previously
  show ~20 ms. `hid_hz` counts reports actually handed to the USB endpoint.
- Flash saves append a record to the config log without erasing: one page
  program costs a single ~8–11 ms tick (`hid_missed_ticks` 1–2), down from
  ~20 ms for the old erase-every-save layout; only the sector-reuse save
  (every 32nd save) erases a 4 KiB sector (~25 ms). Upstream-format mutating
  commands roll the RAM config back and reply `flash_write_failed` if the
  flash write fails.
- Config log on hardware (verified on build `34c55f6`; log layout/planner
  unchanged since): after flashing over a legacy single-record sector
  (`seq 186`) the firmware loaded it and appended saves 187..217 into the
  same sector with no erase (31 consecutive appends); save 218 triggered the
  predicted sector reuse + erase (~25 ms stall), and the full harness then
  passed with wraps, `app save` persistence and `app reboot` checks.
- Expo profiles on hardware (section 18): manual Profile 1 (0% expo) kept the
  linear parity raw 1401 → X=16383; Profile 2 with X expo 100% produced
  X=4095 (expected ~4096; the integer fixed-point curve is within ±1 LSB of
  the f32 evaluation) while other axes stayed linear; the CH7 switch selected
  Profile 1 at raw 1500 (X=16383) and Profile 2 at raw 1501 (X=4095);
  `profile_ch off` returned to the manual profile; profile/expo settings
  (`profile 1`, `profile_ch off`, `profile_th 1600`, expo `0 1 25` /
  `1 2 60`) survived `app save` + `app reboot`, after which Profile 2 still
  produced X=4095 and Z expo 60 gave Z=9010 (expected ~9011).
- Failsafe/hysteresis on hardware (section 17): `app set failsafe 1500` kept
  the link active with X=Z=32767 through ~750 ms of silence and reported
  failsafe at age 1501 ms with safe axes after ~1.7 s; `app set
  failsafe_hold 1` held X=32767, Z=−32767 and buttons 0x401 through 1 s of
  silence while stale channel changes did not leak, and `app set
  failsafe_hold 0` switched back to `[0,0,-32767,0,0,0]` on the next report;
  hysteresis 25 pressed at 1526, stayed pressed at 1505, released at 1474,
  stayed released at 1502 from the released state, and hysteresis 0 pressed
  at 1501. Invalid values (`failsafe` 99/5001/abc, `failsafe_hold` maybe,
  `hysteresis` −1/501) were rejected with errors.
- PT1 smoothing at 5 Hz yields 16 distinct intermediate HID values per 200 ms
  step (`0 → 3813 → 13400 → 19405 → … → 32766`), monotonic in both directions,
  persists across `app save`/`app reboot`, and disabling it makes the next
  step instant.
- Flash migrations on hardware: v1→v2 was verified on an earlier build (v1
  record seq 8 decoded as version 2, `smoothing=false`, `cutoff_hz=50.0`,
  axes/buttons preserved). v2→v3 was verified when flashing the config-v3
  build over the previous firmware's saved record: version-2 `seq 316`
  decoded as version 3 with `seq 316` and `deadband 4`, smoothing off,
  `failsafe_ms=500`, `failsafe_hold=false`, `button_hysteresis=0`, and the
  status JSON reported the new fields immediately. v3→v4 was verified when
  flashing this build: version-3 `seq 336` decoded as version 4 with
  `seq 336`, `deadband 4`, smoothing off, failsafe/hysteresis preserved
  (`500`, `false`, `0`) and `profile 0`, `profile_ch 16`, `profile_th 1500`,
  `expo0`/`expo1` all zeros in both config and status JSON.
- Passthrough at 420000 and 115200 baud: 65/65 raw bytes exact at 420000,
  60/60 and 62/62 at 115200; idle watchdog reboot at 5.05 s; CDC-close exit at
  0.94 s.
- CLI compatibility: status reports all 24 upstream keys + fork extras
  (`packets`, `hid_hz`, `hid_jitter_max_us`, `hid_missed_ticks`,
  `failsafe_ms`, `failsafe_hold`, `button_hysteresis`, `profile`,
  `profile_ch`, `profile_th`, `profile_active`, `expo0`, `expo1` = 37 keys);
  injected `LinkStatistics` frames appear as `rf_lq_pct=90`,
  `rf_uplink_rssi_dbm=-72`, `rf_uplink_snr_db=-6` and feed
  `link_quality_pct` (falls back to rate/age and expires after 2 s); telemetry
  pushes every ~101 ms at 100 ms; 549-character `app set map` payload applies
  live and auto-saves; invalid maps return `bad_map_json`; upstream
  axis/button/defaults/exit/get commands and auto-saved state survive the
  `exit` reboot.
- Live ELRS receiver on another Pico with this firmware: ~327 frames/s,
  `LinkStatistics` valid (LQ ~97–98%, RSSI −53…−48 dBm, SNR 9–10 dB),
  `link_quality_pct` ~96–97, HID `1000 Hz`, jitter ~1.2 ms, 0 missed ticks;
  config migrated from v1 to v2 (`deadband 4`, smoothing off, cutoff 50.0).
  The v0.2.1 release firmware was also checked on a live receiver with a game
  using the HID gamepad and the companion open simultaneously (~330 frames/s,
  RF LQ 100%, RSSI −33 dBm, SNR 10–11 dB, HID 1000 Hz, 0 missed ticks).

### HID tick performance pass (post-v0.2.1 main)

Measured on the bench Pico + CH340 with `python tools\measure_perf.py --sim COM12`
(150 Hz CRSF simulator; the script temporarily changes RAM settings and
restores them with `app reset`, never writing flash). `process_*_us` is the
device's per-tick metric (snapshot + mapping/PT1 + HID report build). Baseline
= v0.2.1-era build (`403ad70` sources); optimized = current main (`CA42F16B…`,
+512 B UF2).

| Workload | `process_avg_us` before → after | p95 max before → after | max before → after |
|---|---|---|---|
| idle active link | 33.0 → 23.0 (−30%) | 43 → 44 | 69 → 46 |
| telemetry push 50 ms | 34.4 → 24.2 (−30%) | 42 → 44 | 65 → 56 |
| `app get status` flood (~135 q/s) | 43.0 → 27.6 (−36%) | 73 → 53 | 79 → 61 |
| PT1 smoothing @ 50 Hz | 96.7 → 72.3 (−25%) | 107 → 98 | 134 → 106 |
| smoothing @ 50 Hz + telemetry 50 ms | 98.0 → 73.6 (−25%) | 113 → 100 | 133 → 107 |
| expo 100% on all 6 axes (manual profile 2) | 123.3 → 28.3 (−77%) | 132 → 80 | 153 → 83 |
| expo 100% + telemetry 50 ms | 124.8 → 28.8 (−77%) | 148 → 81 | 175 → 108 |

On the optimized build: `hid_hz` stayed 1000–1001 and `hid_jitter_max_us` was
1.08–1.63 ms depending on host USB/CLI load; missed ticks were 0–1 in the
idle/telemetry/smoothing/expo windows. The synthetic ~135 status queries/s
flood still triggers 5–9 missed ticks (status JSON formatting and CDC writes
are synchronous in `cli_task`; that is the next place to optimize if CLI-flood
latency matters, not the HID tick itself).

What changed (all behavior-preserving for the upstream-parity contract):

- `apply_expo` uses integer fixed point (Q30 for x/x²/x³, Q16 blend weight)
  instead of f32 software float; `0%` still returns `v` bit-exactly and
  non-zero expo is within ±1 LSB of the f32 curve (e.g. 16383 @ 100% → 4095).
- Axis targets (`axis_targets`: mapping + expo) are cached in the 1 kHz tick
  keyed by `snap.packets` and the config epoch, so the six divisions and expo
  math run per CRSF frame instead of per 1 ms tick; PT1, hysteresis and
  failsafe still advance every tick (`build_report_smoothed_cached`).
- The tick caches the config via `CONFIG_EPOCH` (only re-reads under the
  critical section after `set_config`), samples `now_ms` once and passes it
  to `snapshot_at` (no extra `Instant::now()` inside the measured path), and
  skips the `dt_s` f32 conversion unless smoothing is enabled.
- `Smoother` keeps integer axes while smoothing is off (no f32 tracking on the
  default path), seeds the f32 filter lazily when smoothing is enabled (still
  starting from the current stick position), caches `rc = 1/(2π·cutoff)` and
  recomputes it only when the clamped cutoff changes; hysteresis `h = 0`
  uses the simple upstream single-threshold loop.
- `opt-level = 3` was tried and rejected: the UF2 grew 215,040 → 300,032 B
  and real-time metrics got worse (13–29 missed ticks and `hid_hz` 995–998
  under telemetry/CLI load, smoothing `proc_avg` 137 µs), so the release
  profile stays `opt-level = "s"` + LTO.

## Comparison against upstream C++

```powershell
python tools\compare_upstream.py run --target fork --sim COM12 --out fork.json
python tools\compare_upstream.py run --target upstream --sim COM12 --out upstream.json
python tools\compare_upstream.py report fork.json upstream.json --md docs\upstream-comparison.md
```

`tools/compare_upstream.py` drives the same CRSF/HID/CLI scenarios on the
Rust fork and the upstream C++ firmware (upstream reference:
`SSpicha/RP2040-CRSF-to-USB-Gamepad` `9a772de`) and produces the Markdown
report in [upstream-comparison.md](upstream-comparison.md): mapping/axes
12/12, deadband 8/8, buttons 4/4, identical defaults, matching PT1 step
curves, with failsafe/passthrough/HID cadence/CLI/config differences
documented in section 7.

## CI and releases

`.github/workflows/ci.yml` runs on every push and pull request (with Cargo and
npm caches):

- `host-tests` — `cargo fmt --all -- --check`,
  `cargo clippy -p crsf-core --target x86_64-unknown-linux-gnu --all-targets -- -D warnings`,
  `cargo test -p crsf-core --target x86_64-unknown-linux-gnu` and
  `python3 tools/crsf_debug.py --selftest`;
- `firmware` — `cargo clippy -p crsf-gamepad-rs --target thumbv6m-none-eabi -- -D warnings`
  and `cargo build --release -p crsf-gamepad-rs` for `thumbv6m-none-eabi`;
- `companion-web` — `npm ci`, `npm test`, `npm run build` and
  `cmp dist/index.html companion-app.html` (the committed single-file build
  must match the current sources).

`.github/workflows/pages.yml` builds and deploys the companion app to GitHub
Pages on pushes touching `companion-web/`. `.github/workflows/release.yml`
runs on `v*` tags: it builds `firmware.uf2`, the single-file
`companion-app.html`, writes `SHA256SUMS.txt` and publishes them as a GitHub
Release (or uploads/replaces the assets if the release already exists).

Release `v0.2.1` (tag `7c35fb9`, same firmware/companion sources as `403ad70`)
ran the release workflow end to end: the `firmware` job installs
`libudev-dev`/`pkg-config` before `cargo install elf2uf2-rs --locked` (needed
by `libudev-sys` on the Linux runner), and the published assets are
`firmware.uf2` 215,040 B (SHA256 `6DF9A73F…`, CI Linux build of the same
sources as the local 215,040 B `079D434E…` build), `companion-app.html`
(SHA256 `6C382F62…`, identical to the committed build) and `SHA256SUMS.txt`.
An earlier `v0.2.1` tag run failed at `Install elf2uf2-rs` before publishing
anything; the tag was moved to the workflow fix commit and re-run
successfully.
