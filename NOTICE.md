# NOTICE — independent fork

This repository is an **independent Rust fork** of:

- https://github.com/SSpicha/RP2040-CRSF-to-USB-Gamepad

It is not a new upstream version and does not claim to be endorsed by the
upstream author.

## Licensing status (read before publishing)

At the time this fork was created, the upstream repository had **no LICENSE
file**, which under default copyright means "all rights reserved". This fork
reuses the upstream protocol/CLI shape, default mappings and behaviour, so it
is a derivative work and **must not be redistributed publicly** until one of
the following is true:

1. the upstream author grants a license (MIT/Apache-2.0/GPL-3.0) — ideally by
   adding a LICENSE file upstream, or
2. the reused logic is reimplemented from the CRSF specification and the
   public companion-app protocol only, without copying upstream code, or
3. the upstream author gives explicit written permission.

Until then treat this fork as private/experimental. `LICENSE` is intentionally
absent; do not add one unilaterally.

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
