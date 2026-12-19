# RP2040 CRSF Companion (web app)

![Companion web app in demo mode](../docs/images/companion-web.png)

*Demo mode (`?demo=1`): simulated telemetry, gamepad preview and channels.*

Web Serial configurator for **RP2040-CRSF-Gamepad-RS** (fork, protocol `0.2.0-fork`).
It also talks to upstream RP2040 CRSF gamepad firmware (`1.0`) where the
protocol allows; fork-only controls are hidden or disabled automatically.

The UI is a static single-page app (React + Vite, built into one HTML file).
There is no backend: all communication happens locally over Web Serial, and
demo mode (`?demo=1`) simulates a device without hardware.

## Features

- **Connect / telemetry**: sends `app get proto`, `app get map` and
  `app sub telemetry <ms>` (50–1000 ms selectable), then shows live telemetry.
- **Telemetry cards**: all 24 upstream companion-web status fields (link
  quality, RF LQ/RSSI/SNR, packet rate, ages, loop/process metrics, transport
  counters, free memory) plus the fork extras (`packets`, `hid_hz`,
  `hid_jitter_max_us`, `hid_missed_ticks`, `failsafe_ms`, `failsafe_hold`,
  `button_hysteresis`, `profile`, `profile_ch`, `profile_th`,
  `profile_active`, `expo0`, `expo1`), with `link_quality_pct` and RF-stat
  freshness formulas matching the firmware.
- **Telemetry history**: sparklines for link quality, RF LQ, RSSI and HID
  jitter (last 90 telemetry samples) with current/min/max values.
- **Live preview**: gamepad schematic driven by the mapped channels (left
  stick = Yaw/Throttle, right stick = Roll/Pitch, AUX1/AUX2 bars) with a
  **Mode 2 / Mode 1** stick-layout selector, plus 16 channel bars.
- **HID output test (Gamepad API)**: lists controllers visible to
  `navigator.getGamepads()` (i.e. the Windows HID gamepad built from the
  Pico's reports), showing live axis values, pressed buttons and the device
  name, to verify the HID output end to end without external tools.
- **Filters & device** (fork):
  - PT1 smoothing on/off and cutoff 0.1–1000 Hz (`app set smoothing`,
    `app set cutoff`, saved with `app save`);
  - deadband 0–1000 raw counts (`app set deadband`);
  - failsafe timeout 100–5000 ms (`app set failsafe`, default 500), failsafe
    hold-last-output toggle (`app set failsafe_hold 1|0`, default off = safe
    axes `[0,0,-32767,0,0,0]` / buttons released) and button hysteresis 0–500
    counts (`app set hysteresis`, default 0 = single threshold `raw > th`;
    with `h` a button presses above `th+h` and releases at/below `th-h`);
  - expo profiles: two profiles with per-axis expo 0–100% for X/Y/Z/RX/RY/RZ
    (curve `y = (1 − e)·x + e·x³` after deadband; 0% = linear, 100% = pure
    cubic). Profile 2 is selected while a chosen RC switch channel is above
    the threshold (`app set profile_ch <0-15|off>`, `app set profile_th
    <0-2047>`), otherwise the manual profile (`app set profile`) is used;
    `app set expo <profile> <axis> <0-100>` edits each cell and the card shows
    the firmware's active profile (`profile_active`);
  - `Apply settings` sends smoothing/cutoff, deadband, failsafe, hysteresis
    and all expo-profile setters, then `app save` (one flash record);
  - `Save to flash` (`app save`), `Factory reset` (`app reset` + `app save`),
    `Reboot device` (`reboot`) and `Bootloader (DFU)` (`dfu`).
  - On upstream `1.0` firmware the app uses the legacy `set smoothing on|off`
    / `set cutoff <hz>` text commands (auto-saved in EEPROM) instead.
- **Mapping editor**: axes (X/Roll, Y/Pitch, Z/Throttle, RX/Yaw, RY/AUX1,
  RZ/AUX2 — firmware axes 0..5) with channel, calibrated min/max, capture
  buttons (`M`/`X`) and invert; 16 buttons with channel and threshold. Values
  are validated client-side with the firmware rules (channels 0–15, min/max
  0–2047 with min < max, thresholds 900–1900) and applied with one compact
  `app set map <json>` command (auto-saved by the device). `Reload from
  device` sends `app get map`; `Reset axes/buttons to defaults` sends
  `app set defaults`.
  - **Axis presets**: `AETR (Betaflight / ELRS)` and `TAER (Spektrum / FrSky)`
    set the six axis channels in the editor (calibration and buttons kept);
    click Apply mapping to save.
  - **Calibration wizard**: Start captures the live raw extremes of each
    mapped axis channel while sticks/sliders/switches are moved through their
    range; `Use captured values` writes min/max into the editor for axes that
    moved at least 64 counts and leaves the others unchanged.
  - **Export JSON / Import JSON**: download the editor mapping as
    `crsf-gamepad-map.json` (`{"type":"map","axes":[...],"buttons":[...]}`, the
    same shape as the `app get map` reply) or load such a file back into the
    editor; imported files are validated with the firmware rules (field types
    and ranges). Both act on the editor only — click Apply mapping to persist.
- **Logs & console**: timestamped log (non-telemetry replies, acks, device
  errors, text lines), raw CLI input, clear / autoscroll.

## Protocol notes

- Incoming lines are newline-delimited JSON; plain text lines (legacy
  replies, upstream `# ` prompt) are logged as text. A leading `# ` prompt is
  stripped before JSON parsing so the app also works with upstream firmware,
  which prints `# ` after every command.
- `app sub telemetry` pushes `status` including the 16 raw `channels`; the UI
  ignores channel updates from status replies without `channels`.
- `sendAndWait()` waits for the matching reply (`ack`/`ok`/`map`/`proto` or
  `error`) with a timeout, so `Apply mapping` reports device errors such as
  `bad_map_json` instead of failing silently.
- The compact default mapping payload is ~540 bytes. Fork firmware has a
  1024-byte CLI line buffer; upstream C++ truncates at 256 bytes, so bulk
  mapping on upstream `1.0` is rejected by the device (`bad_map_json`) and the
  UI shows a hint when it detects a non-fork protocol.
- A keep-alive `app ping` is sent if no message arrived for 3 s; the service
  drops the connection after 10 s without any data.
- `?demo=1` (or **Start demo**) starts simulated telemetry with protocol
  `0.2.0-fork-demo`; all device commands are disabled in demo mode.

## Development

Requirements: Node.js 20.19+ (tested with 24), npm.

```powershell
cd companion-web
npm ci                 # install dependencies
npm run dev            # dev server on http://127.0.0.1:5173
npm test               # node --test: protocol + serial service tests (23)
npm run build          # tsc + vite build -> dist/index.html (single file)
npm run preview        # serve the production build locally
```

`npm run build` inlines JavaScript and CSS into one self-contained
`dist/index.html` (`vite-plugin-singlefile`), ~207 kB (65 kB gzip).
A copy of the latest build is kept at `companion-app.html` for opening
directly. The README screenshot (`../docs/images/companion-web.png`) is a
headless Chromium capture of `dist/index.html?demo=1` at 1440 px width.

Structure:

```
src/
  App.tsx              connection, protocol actions, calibration/history/settings drafts, layout
  serialService.ts     Web Serial line reader, prompt stripping, sendAndWait
  protocol.ts          defaults, validation, presets, calibration math, map file
                       import/export, history + sparkline geometry, demo frame
  MappingEditor.tsx    axes/buttons editor, presets, JSON import/export
  CalibrationWizard.tsx live min/max capture table
  TelemetryPanel.tsx   telemetry metric cards
  TelemetryHistory.tsx sparkline history (LQ, RF LQ, RSSI, HID jitter)
  GamepadTester.tsx    Gamepad API HID output test
  GamepadSvg.tsx       live gamepad preview (Mode 2 / Mode 1 layouts)
  types.ts             status/map/ack/error message types
tests/                 Node tests (protocol.test.ts, serialService.test.ts)
```

## Running and hosting

Web Serial is available only in Chromium-based browsers (Chrome, Edge) and
only in a secure context: `https://…` or `http://localhost` / `127.0.0.1`.
Firefox and Safari do not implement Web Serial; demo mode still works there.

- **Hosted (GitHub Pages)**:
  <https://sspicha.github.io/RP2040-CRSF-Gamepad-RS/> — demo mode:
  <https://sspicha.github.io/RP2040-CRSF-Gamepad-RS/?demo=1>. Deployed by
  `.github/workflows/pages.yml` (`npm ci`, `npm test`, `npm run build`,
  publish `dist/`) on pushes touching `companion-web/`.
- **Local dev**: `npm run dev` and open `http://127.0.0.1:5173`.
- **Local production build**: `npm run preview` (or any static file server on
  localhost) serving `dist/index.html`.
- **Other hosts**: the app is a single static HTML file with no backend, so
  any static host works — Cloudflare Pages, Netlify, Vercel, or a plain web
  server. Upload `dist/index.html` (or publish the `dist` directory built
  with `npm run build`). HTTPS is provided by the host, which satisfies the
  Web Serial secure-context requirement. Nothing is sent to the host: serial
  traffic stays between the browser and the RP2040.
- Add `?demo=1` to the URL to open directly in demo mode (useful for a hosted
  landing page or testing the UI without hardware).

## Origin

Based on the `companion-web` app from
[SSpicha/RP2040-CRSF-to-USB-Gamepad](https://github.com/SSpicha/RP2040-CRSF-to-USB-Gamepad),
updated for the Rust fork: fork status fields, smoothing/cutoff/deadband,
failsafe, button-hysteresis and expo-profile controls, device actions,
client-side validation, ack/error handling, Web Serial service tests,
corrected axis order/labels, demo mode via `?demo=1`, calibration wizard, axis
presets, map JSON import/export, telemetry history sparklines, Gamepad API HID
test and a Vite 8 / single-file build.
