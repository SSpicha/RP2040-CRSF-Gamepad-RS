# NOTICE — independent fork

This repository (<https://github.com/SSpicha/RP2040-CRSF-Gamepad-RS>) is an
**independent Rust fork** of:

- https://github.com/SSpicha/RP2040-CRSF-to-USB-Gamepad

It is not a new upstream version.

## Licensing / ownership

This repository is licensed under the [MIT License](LICENSE)
(`Copyright (c) 2026 SSpicha`); both workspace crates declare
`license = "MIT"` in their `Cargo.toml`. The upstream C++ project
(`SSpicha/RP2040-CRSF-to-USB-Gamepad`) belongs to the author of this fork and
is also MIT-licensed. The fork is an independent Rust implementation and does
not vendor upstream C++ source code; the upstream checkout was only used
locally in a temporary directory for behavioural comparison
(`docs/upstream-comparison.md`). Third-party Rust crates (embassy, etc.)
remain under their own licenses as declared in `Cargo.lock` and their crate
metadata.

## Upstream behaviour kept for compatibility

- CLI text/JSON protocol used by the companion web app (`app ping`,
  `app get status/channels/map/config`, `app set ...`, `app save`), plus the
  upstream-compatible commands: `app sub telemetry <ms>` / `app unsub`,
  extended `status` (24 upstream keys + fork metrics), `app set map <json>`,
  two/three-argument `app set axis` / `app set button`, `app set defaults`,
  `exit` and Betaflight-style `get ...`. Upstream-format mutations ack and
  auto-save immediately, as upstream does; the fork-native JSON setters keep
  their explicit `app save` semantics.
- `serialpassthrough` command shape and text reply (`Entering Passthrough
  mode...`), its 420000 default baud, and its 5 s idle auto-reboot watchdog,
  for ELRS/Betaflight configurator workflows.
- Default AETR axis mapping and CH7..CH16 button mapping.
- Axis scaling/deadband semantics, including the C++ integer asymmetry
  (center 991, spans 820/819).
- PT1 axis smoothing behaviour (first-order low-pass with cutoff in Hz, range
  0.1–1000, default 50 Hz) and CLI `set smoothing on|off` / `set cutoff <hz>`
  text replies. Intentional difference: the Rust filter advances on the 1 kHz
  HID tick and resets its state to the failsafe report while the link is
  inactive, whereas the C++ loop filters only active frames.
- Status LED semantics: WS2812 on GP16 with brightness 40; orange 150 ms blink
  in passthrough, red 500 ms blink in failsafe, cyan/green for active link
  with/without smoothing.

The Rust implementation itself is new code: embassy async tasks, an in-fork
CRSF framer in `crsf-core` (sync/length/CRC8 DVB-S2, `RcChannelsPacked` and
`LinkStatistics`; replaces the `crsf` 2.0.1 crate, whose parser discarded
bytes after the first frame in a read), a CRC32-protected flash config record
and a host-side test harness.

The shared Web Serial companion started as `companion-web/` in this fork,
based on the `companion-web` app from the same upstream project (Web Serial
CLI client for the RP2040 CRSF gamepad), updated for this fork (extended/fork
status fields, smoothing/cutoff/deadband, failsafe, hysteresis, expo
profiles, device actions, mapping validation, ack/error handling, corrected
axis order, demo mode via `?demo=1`, tests and a Vite single-file build). In
v0.3.0 it was extracted into its own MIT-licensed repository,
[SSpicha/RP2040-CRSF-Companion](https://github.com/SSpicha/RP2040-CRSF-Companion)
(git history preserved); it is not vendored here anymore and serves both this
fork and upstream C++ firmware v4.2.0+.
