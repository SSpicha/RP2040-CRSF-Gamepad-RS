# NOTICE — independent fork

This repository is an **independent Rust fork** of:

- https://github.com/SSpicha/RP2040-CRSF-to-USB-Gamepad

It is not a new upstream version.

## Licensing / ownership

The upstream project (`SSpicha/RP2040-CRSF-to-USB-Gamepad`) belongs to the
author of this fork; the project owner confirmed this on 2026-12-19 and stated
that no separate license is required for this repository. No `LICENSE` file is
added. The fork is an independent Rust implementation and does not vendor
upstream C++ source code; the upstream checkout was only used locally in a
temporary directory for behavioural comparison (`docs/upstream-comparison.md`).
Third-party Rust crates (embassy, `crsf`, etc.) remain under their own licenses
as declared in `Cargo.lock` and their crate metadata.

## Upstream behaviour kept for compatibility

- CLI text/JSON protocol used by the companion web app (`app ping`,
  `app get status/channels/map/config`, `app set ...`, `app save`).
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

The Rust implementation itself is new code: embassy async tasks, `crsf` crate
parsing, a CRC32-protected flash config record and a host-side test harness.
