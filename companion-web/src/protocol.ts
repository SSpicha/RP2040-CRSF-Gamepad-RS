import type { AxisMapping, ButtonMapping, DeviceStatus } from "./types";

/** CRSF 11-bit channel range (Betaflight 172..1811 = 1000..2000 us). */
export const CRSF_CHANNEL_MIN = 172;
export const CRSF_CHANNEL_MAX = 1811;
export const CRSF_CHANNEL_CENTER = 992;

/** Calibration limits accepted by the fork (flash codec: u16 0..2047, min < max). */
export const AXIS_LIMIT_MIN = 0;
export const AXIS_LIMIT_MAX = 2047;
/** Threshold limits accepted by both firmwares. */
export const BUTTON_TH_MIN = 900;
export const BUTTON_TH_MAX = 1900;
/** Legacy fork-native `app set button <idx> th <v>` limit (0..2047). */
export const BUTTON_TH_FORK_NATIVE_MAX = 2047;

export const SMOOTHING_CUTOFF_MIN = 0.1;
export const SMOOTHING_CUTOFF_MAX = 1000;
export const DEADBAND_MIN = 0;
export const DEADBAND_MAX = 1000;
/** Fork: configurable failsafe timeout (no RC frame for longer -> failsafe). */
export const FAILSAFE_MS_MIN = 100;
export const FAILSAFE_MS_MAX = 5000;
export const DEFAULT_FAILSAFE_MS = 500;
/** Fork: button hysteresis half-band in raw counts (0 = single threshold). */
export const HYSTERESIS_MIN = 0;
export const HYSTERESIS_MAX = 500;
export const DEFAULT_HYSTERESIS = 0;
/** Fork: expo profiles (two profiles, each with per-axis expo 0–100%). */
export const PROFILE_COUNT = 2;
/** `profile_ch` value meaning manual profile selection (no RC switch). */
export const PROFILE_CH_OFF = 16;
export const EXPO_MIN = 0;
export const EXPO_MAX = 100;
export const PROFILE_TH_MIN = 0;
export const PROFILE_TH_MAX = 2047;
export const TELEMETRY_MIN_MS = 50;
export const TELEMETRY_MAX_MS = 2000;

export const AXIS_COUNT = 6;
export const BUTTON_COUNT = 16;

/** Axis order = HID report order: X, Y, Z, RX, RY, RZ (firmware axes 0..5). */
export const AXIS_NAMES = ["X", "Y", "Z", "RX", "RY", "RZ"] as const;
export const AXIS_ROLES = ["Roll", "Pitch", "Throttle", "Yaw", "AUX1", "AUX2"] as const;

export const DEFAULT_AXES: AxisMapping[] = AXIS_NAMES.map((_, i) => ({
  ch: i,
  min: CRSF_CHANNEL_MIN,
  max: CRSF_CHANNEL_MAX,
  invert: false,
}));

/** Buttons 1..16 <- CH7..CH16, then CH7..CH12 again (upstream `applyDefaultMapping`). */
export const DEFAULT_BUTTONS: ButtonMapping[] = Array.from({ length: BUTTON_COUNT }, (_, i) => ({
  idx: i,
  ch: 6 + (i % 10),
  th: 1500,
}));

export function neutralChannels(): number[] {
  return new Array<number>(16).fill(CRSF_CHANNEL_CENTER);
}

/** Copy axes into a fixed 6-entry list, filling missing fields with defaults. */
export function cloneAxes(axes: AxisMapping[]): AxisMapping[] {
  return Array.from({ length: AXIS_COUNT }, (_, i) => {
    const a = axes[i];
    return {
      ch: typeof a?.ch === "number" && Number.isFinite(a.ch) ? a.ch : i,
      min: typeof a?.min === "number" && Number.isFinite(a.min) ? a.min : CRSF_CHANNEL_MIN,
      max: typeof a?.max === "number" && Number.isFinite(a.max) ? a.max : CRSF_CHANNEL_MAX,
      invert: !!a?.invert,
    };
  });
}

/** Copy buttons into a fixed 16-entry list, filling missing fields with defaults. */
export function cloneButtons(buttons: ButtonMapping[]): ButtonMapping[] {
  return Array.from({ length: BUTTON_COUNT }, (_, i) => {
    const b = buttons[i];
    return {
      idx: i,
      ch: typeof b?.ch === "number" && Number.isFinite(b.ch) ? b.ch : 6 + (i % 10),
      th: typeof b?.th === "number" && Number.isFinite(b.th) ? b.th : 1500,
    };
  });
}

/** The fork reports protocol `0.2.0-fork`; upstream reports `1.0`. */
export function isForkProto(proto: string | null | undefined): boolean {
  return typeof proto === "string" && proto.toLowerCase().includes("fork");
}

export function clampNumber(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

export interface MapBuildResult {
  /** Compact JSON accepted by `app set map <json>` on both firmwares. */
  json: string;
  errors: string[];
}

/**
 * Validate the mapping editor state and build the flat JSON payload for
 * `app set map`: required `a0..a5` / `b0..b15`, optional `min*` / `max*` /
 * `inv*` / `t*`. The firmware rejects `min >= max`, calibration outside
 * 0..2047 and thresholds outside 900..1900 with `bad_map_json`; we surface the
 * same problems before sending.
 */
export function buildMapPayload(axes: AxisMapping[], buttons: ButtonMapping[]): MapBuildResult {
  const errors: string[] = [];
  const payload: Record<string, number> = {};

  if (axes.length !== AXIS_COUNT) {
    errors.push(`Expected ${AXIS_COUNT} axes, got ${axes.length}`);
  }
  axes.slice(0, AXIS_COUNT).forEach((a, i) => {
    const label = `${AXIS_NAMES[i] ?? `A${i}`} (${AXIS_ROLES[i] ?? `axis ${i + 1}`})`;
    const ch = Number(a.ch);
    const min = Number(a.min ?? CRSF_CHANNEL_MIN);
    const max = Number(a.max ?? CRSF_CHANNEL_MAX);
    if (!Number.isInteger(ch) || ch < 0 || ch > 15) {
      errors.push(`${label}: channel must be an integer 0–15`);
    }
    if (!Number.isInteger(min) || min < AXIS_LIMIT_MIN || min > AXIS_LIMIT_MAX) {
      errors.push(`${label}: min must be an integer ${AXIS_LIMIT_MIN}–${AXIS_LIMIT_MAX}`);
    }
    if (!Number.isInteger(max) || max < AXIS_LIMIT_MIN || max > AXIS_LIMIT_MAX) {
      errors.push(`${label}: max must be an integer ${AXIS_LIMIT_MIN}–${AXIS_LIMIT_MAX}`);
    }
    if (Number.isInteger(min) && Number.isInteger(max) && min >= max) {
      errors.push(`${label}: min (${min}) must be less than max (${max})`);
    }
    payload[`a${i}`] = ch;
    payload[`min${i}`] = min;
    payload[`max${i}`] = max;
    payload[`inv${i}`] = a.invert ? 1 : 0;
  });

  if (buttons.length !== BUTTON_COUNT) {
    errors.push(`Expected ${BUTTON_COUNT} buttons, got ${buttons.length}`);
  }
  buttons.slice(0, BUTTON_COUNT).forEach((b, i) => {
    const label = `B${i + 1}`;
    const ch = Number(b.ch);
    const th = Number(b.th);
    if (!Number.isInteger(ch) || ch < 0 || ch > 15) {
      errors.push(`${label}: channel must be an integer 0–15`);
    }
    if (!Number.isInteger(th) || th < BUTTON_TH_MIN || th > BUTTON_TH_MAX) {
      errors.push(`${label}: threshold must be an integer ${BUTTON_TH_MIN}–${BUTTON_TH_MAX}`);
    }
    payload[`b${i}`] = ch;
    payload[`t${i}`] = th;
  });

  return { json: JSON.stringify(payload), errors };
}

export interface SettingsValidation {
  cutoff: number;
  deadband: number;
  failsafeMs: number;
  hysteresis: number;
  errors: string[];
}

/**
 * Validate the settings drafts. When `checkForkFields` is true (fork firmware)
 * the deadband, failsafe timeout (100–5000 ms) and button hysteresis (0–500)
 * are validated too; upstream firmware only knows cutoff and smoothing.
 */
export function validateSettings(
  cutoffText: string,
  deadbandText: string,
  checkForkFields: boolean,
  failsafeText = String(DEFAULT_FAILSAFE_MS),
  hysteresisText = String(DEFAULT_HYSTERESIS),
): SettingsValidation {
  const errors: string[] = [];
  const cutoff = Number(cutoffText);
  if (!Number.isFinite(cutoff) || cutoff < SMOOTHING_CUTOFF_MIN || cutoff > SMOOTHING_CUTOFF_MAX) {
    errors.push(`Cutoff must be ${SMOOTHING_CUTOFF_MIN}–${SMOOTHING_CUTOFF_MAX} Hz`);
  }
  const deadband = Number(deadbandText);
  if (checkForkFields && (!Number.isInteger(deadband) || deadband < DEADBAND_MIN || deadband > DEADBAND_MAX)) {
    errors.push(`Deadband must be an integer ${DEADBAND_MIN}–${DEADBAND_MAX}`);
  }
  const failsafeMs = Number(failsafeText);
  if (
    checkForkFields &&
    (!Number.isInteger(failsafeMs) || failsafeMs < FAILSAFE_MS_MIN || failsafeMs > FAILSAFE_MS_MAX)
  ) {
    errors.push(`Failsafe timeout must be an integer ${FAILSAFE_MS_MIN}–${FAILSAFE_MS_MAX} ms`);
  }
  const hysteresis = Number(hysteresisText);
  if (
    checkForkFields &&
    (!Number.isInteger(hysteresis) || hysteresis < HYSTERESIS_MIN || hysteresis > HYSTERESIS_MAX)
  ) {
    errors.push(`Button hysteresis must be an integer ${HYSTERESIS_MIN}–${HYSTERESIS_MAX}`);
  }
  return { cutoff, deadband, failsafeMs, hysteresis, errors };
}

export interface ExpoSettingsDraft {
  /** Manual profile "0" | "1" (used while the switch channel is off). */
  profile: string;
  /** "off" (manual) or channel index "0".."15" as a string. */
  profileCh: string;
  /** Raw threshold "0".."2047": channel above it selects profile 2. */
  profileTh: string;
  /** `[PROFILE_COUNT][AXIS_COUNT]` expo percentages as input strings. */
  expo: string[][];
}

export interface ExpoSettingsValidation {
  profile: number;
  /** 0..15, or PROFILE_CH_OFF (16) for manual selection. */
  profileCh: number;
  profileTh: number;
  expo: number[][];
  errors: string[];
}

/**
 * Validate the expo-profile drafts for the fork-native setters:
 * `app set profile 0|1`, `app set profile_ch off|0..15`,
 * `app set profile_th 0..2047` and `app set expo <profile> <axis> <0..100>`.
 */
export function validateExpoSettings(draft: ExpoSettingsDraft): ExpoSettingsValidation {
  const errors: string[] = [];
  const profile = Number(draft.profile);
  if (!Number.isInteger(profile) || profile < 0 || profile >= PROFILE_COUNT) {
    errors.push(`Manual profile must be an integer 0–${PROFILE_COUNT - 1}`);
  }
  let profileCh = PROFILE_CH_OFF;
  if (draft.profileCh !== "off" && draft.profileCh !== "") {
    profileCh = Number(draft.profileCh);
    if (!Number.isInteger(profileCh) || profileCh < 0 || profileCh > 15) {
      errors.push("Profile switch channel must be 0–15 or off");
      profileCh = PROFILE_CH_OFF;
    }
  }
  const profileTh = Number(draft.profileTh);
  if (!Number.isInteger(profileTh) || profileTh < PROFILE_TH_MIN || profileTh > PROFILE_TH_MAX) {
    errors.push(`Profile switch threshold must be an integer ${PROFILE_TH_MIN}–${PROFILE_TH_MAX}`);
  }
  const expo = Array.from({ length: PROFILE_COUNT }, (_, p) =>
    Array.from({ length: AXIS_COUNT }, (_, a) => {
      const value = Number(draft.expo[p]?.[a] ?? "0");
      if (!Number.isInteger(value) || value < EXPO_MIN || value > EXPO_MAX) {
        errors.push(`Profile ${p + 1} ${AXIS_NAMES[a]}: expo must be an integer ${EXPO_MIN}–${EXPO_MAX}%`);
      }
      return value;
    }),
  );
  return { profile, profileCh, profileTh, expo, errors };
}

export function formatCutoff(value: number | null | undefined): string {
  if (typeof value !== "number" || !Number.isFinite(value)) return "50.0";
  return (Math.round(value * 10) / 10).toFixed(1);
}

export function formatUptime(ms: number | null | undefined): string {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms < 0) return "—";
  const totalSec = Math.floor(ms / 1000);
  const days = Math.floor(totalSec / 86400);
  const hours = Math.floor((totalSec % 86400) / 3600);
  const mins = Math.floor((totalSec % 3600) / 60);
  const secs = totalSec % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  const hms = `${pad(hours)}:${pad(mins)}:${pad(secs)}`;
  return days > 0 ? `${days}d ${hms}` : hms;
}

export type Tone = "ok" | "warn" | "danger" | "neutral" | "muted";

/** Higher is better: >= okAt is ok, >= warnAt is warn, otherwise danger. */
export function qualityTone(value: number, okAt = 80, warnAt = 60): Tone {
  if (!Number.isFinite(value)) return "neutral";
  if (value >= okAt) return "ok";
  if (value >= warnAt) return "warn";
  return "danger";
}

/** Lower is better: <= okAt is ok, <= warnAt is warn, otherwise danger. */
export function latencyTone(value: number, okAt: number, warnAt: number): Tone {
  if (!Number.isFinite(value)) return "neutral";
  if (value <= okAt) return "ok";
  if (value <= warnAt) return "warn";
  return "danger";
}

export interface DemoFrame {
  status: DeviceStatus;
  channels: number[];
}

/**
 * Simulated device for the offline demo mode (`?demo=1` or "Start demo").
 * Uses the fork status shape (proto 0.2.0-fork-demo) so every panel can be
 * previewed without hardware, including when the page is hosted statically.
 */
export function demoFrame(elapsedMs: number, tick: number): DemoFrame {
  const t = elapsedMs;
  const wave = (phase: number, amp: number) =>
    Math.round(CRSF_CHANNEL_CENTER + Math.sin((t + phase) / 420) * amp);
  const channels = Array.from({ length: 16 }, (_, i) => {
    if (i < 6) return clampNumber(wave(i * 160, 700 - i * 60), CRSF_CHANNEL_MIN, CRSF_CHANNEL_MAX);
    if (i < 10) return Math.sin((t + i * 200) / 900) > 0 ? 1800 : 200;
    return Math.sin((t + i * 120) / 1300) > 0 ? 1600 : 900;
  });
  const packetRate = 250 + Math.round(Math.sin(t / 1800) * 6);
  const age = 2 + Math.round((Math.sin(t / 600) + 1) * 2);
  const rfLq = clampNumber(95 + Math.round(Math.sin(t / 2500) * 4), 75, 100);
  const quality = clampNumber(rfLq - Math.round(age * 1.5), 0, 100);
  const linkActive = true;
  const status: DeviceStatus = {
    type: "status",
    proto: "0.2.0-fork-demo",
    uptime_ms: t,
    mode: "gamepad",
    link_active: linkActive,
    packet_rate_hz: packetRate,
    last_packet_age_ms: age,
    link_quality_pct: quality,
    rf_stats_valid: true,
    rf_lq_pct: rfLq,
    rf_uplink_rssi_dbm: -58 - Math.round(Math.sin(t / 1700) * 5),
    rf_uplink_snr_db: 9 + Math.round(Math.sin(t / 2100) * 3),
    rf_stats_age_ms: age,
    smoothing: true,
    cutoff_hz: 45,
    deadband: 4,
    failsafe_ms: DEFAULT_FAILSAFE_MS,
    failsafe_hold: false,
    button_hysteresis: DEFAULT_HYSTERESIS,
    profile: 0,
    profile_ch: PROFILE_CH_OFF,
    profile_th: 1500,
    profile_active: 0,
    expo0: [0, 0, 0, 0, 0, 0],
    expo1: [0, 0, 0, 0, 0, 0],
    loop0_hz: 1000,
    loop1_hz: 250 + Math.round(Math.sin(t / 2300) * 18),
    process_avg_us: 22 + Math.round(Math.sin(t / 1500) * 6),
    process_p95_us: 40 + Math.round(Math.sin(t / 1300) * 8),
    process_max_us: 55 + Math.round(Math.sin(t / 1600) * 10),
    transport_overflow: 0,
    transport_max_buffered: 14,
    mem_free: 258500 + Math.round(Math.sin(t / 2600) * 300),
    channels,
    packets: tick,
    hid_hz: 1000,
    hid_jitter_max_us: 1100 + Math.round((Math.sin(t / 1900) + 1) * 60),
    hid_missed_ticks: 0,
  };
  return { status, channels };
}

// ---------------------------------------------------------------------------
// Mapping presets
// ---------------------------------------------------------------------------

export interface MappingPreset {
  id: string;
  name: string;
  description: string;
  /** Axis channel indices in HID axis order X, Y, Z, RX, RY, RZ. */
  axes: number[];
}

/** Common RC channel orders mapped onto the HID axes X/Y/Z/RX/RY/RZ. */
export const MAPPING_PRESETS: MappingPreset[] = [
  {
    id: "aetr",
    name: "AETR (Betaflight / ELRS)",
    description:
      "CH1 Roll, CH2 Pitch, CH3 Throttle, CH4 Yaw, CH5 AUX1, CH6 AUX2 — Betaflight / ExpressLRS default.",
    axes: [0, 1, 2, 3, 4, 5],
  },
  {
    id: "taer",
    name: "TAER (Spektrum / FrSky)",
    description:
      "CH1 Throttle, CH2 Roll, CH3 Pitch, CH4 Yaw, CH5 AUX1, CH6 AUX2 — Spektrum / FrSky channel order.",
    axes: [1, 2, 0, 3, 4, 5],
  },
];

/** Copy of `axes` with the preset's channel numbers on the 6 axes; calibration and buttons are untouched. */
export function applyAxisPreset(axes: AxisMapping[], presetId: string): AxisMapping[] {
  const base = cloneAxes(axes);
  const preset = MAPPING_PRESETS.find((p) => p.id === presetId);
  if (!preset) return base;
  return base.map((a, i) => ({ ...a, ch: preset.axes[i] ?? a.ch }));
}

// ---------------------------------------------------------------------------
// Calibration wizard (capture live raw channel extremes per axis)
// ---------------------------------------------------------------------------

/** Minimum captured max-min span (raw counts) for an axis to be considered calibrated. */
export const CALIBRATION_MIN_SPAN = 64;

export interface Calibration {
  /** Captured minimum per axis (raw counts, HID axis order). */
  min: number[];
  /** Captured maximum per axis. */
  max: number[];
  /** Number of channel snapshots observed. */
  samples: number;
}

/** Empty calibration: min/max at opposite limits so the first sample sets both. */
export function newCalibration(): Calibration {
  return {
    min: new Array<number>(AXIS_COUNT).fill(AXIS_LIMIT_MAX),
    max: new Array<number>(AXIS_COUNT).fill(AXIS_LIMIT_MIN),
    samples: 0,
  };
}

/** Fold one live channel snapshot into the captured min/max of each mapped axis channel. */
export function observeCalibration(
  cal: Calibration,
  channels: number[],
  axes: AxisMapping[],
): Calibration {
  const min = cal.min.slice(0, AXIS_COUNT);
  const max = cal.max.slice(0, AXIS_COUNT);
  while (min.length < AXIS_COUNT) min.push(AXIS_LIMIT_MAX);
  while (max.length < AXIS_COUNT) max.push(AXIS_LIMIT_MIN);
  for (let i = 0; i < AXIS_COUNT; i++) {
    const chIdx = axes[i]?.ch ?? i;
    const raw = channels[chIdx];
    if (typeof raw !== "number" || !Number.isFinite(raw)) continue;
    const v = clampNumber(Math.round(raw), AXIS_LIMIT_MIN, AXIS_LIMIT_MAX);
    if (v < min[i]) min[i] = v;
    if (v > max[i]) max[i] = v;
  }
  return { min, max, samples: cal.samples + 1 };
}

export function calibrationSpan(cal: Calibration, axisIndex: number): number {
  const lo = cal.min[axisIndex] ?? AXIS_LIMIT_MAX;
  const hi = cal.max[axisIndex] ?? AXIS_LIMIT_MIN;
  return cal.samples > 0 ? Math.max(0, hi - lo) : 0;
}

export interface CalibrationApplyResult {
  axes: AxisMapping[];
  /** Axis indices whose calibration was updated. */
  applied: number[];
  /** Axis indices skipped because they did not move enough (or no samples). */
  skipped: number[];
}

/**
 * Write captured min/max into the editor for axes that moved at least
 * `minSpan` counts; untouched axes keep their current calibration. Resulting
 * values always satisfy 0 <= min < max <= 2047 so `app set map` accepts them.
 */
export function applyCalibrationToAxes(
  axes: AxisMapping[],
  cal: Calibration,
  minSpan = CALIBRATION_MIN_SPAN,
): CalibrationApplyResult {
  const base = cloneAxes(axes);
  const applied: number[] = [];
  const skipped: number[] = [];
  const next = base.map((a, i) => {
    const span = calibrationSpan(cal, i);
    if (cal.samples === 0 || span < minSpan) {
      skipped.push(i);
      return a;
    }
    applied.push(i);
    const min = clampNumber(Math.round(cal.min[i]), AXIS_LIMIT_MIN, AXIS_LIMIT_MAX);
    const max = clampNumber(Math.round(cal.max[i]), AXIS_LIMIT_MIN, AXIS_LIMIT_MAX);
    return { ...a, min, max };
  });
  return { axes: next, applied, skipped };
}

// ---------------------------------------------------------------------------
// Map import / export (same shape as the `app get map` reply)
// ---------------------------------------------------------------------------

/** Pretty JSON for download: `{"type":"map","axes":[...],"buttons":[...]}`. */
export function serializeMapFile(axes: AxisMapping[], buttons: ButtonMapping[]): string {
  return JSON.stringify(
    { type: "map", axes: cloneAxes(axes), buttons: cloneButtons(buttons) },
    null,
    2,
  );
}

export interface MapFileResult {
  axes: AxisMapping[];
  buttons: ButtonMapping[];
  errors: string[];
}

/** Parse an exported/imported map file and validate it with the firmware rules. */
export function parseMapFile(text: string): MapFileResult {
  const fallback = { axes: cloneAxes(DEFAULT_AXES), buttons: cloneButtons(DEFAULT_BUTTONS), errors: [] as string[] };
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (err) {
    return {
      ...fallback,
      errors: [`Invalid JSON: ${err instanceof Error ? err.message : String(err)}`],
    };
  }
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
    return { ...fallback, errors: ["Map file must be a JSON object like the output of app get map."] };
  }
  const obj = parsed as { type?: unknown; axes?: unknown; buttons?: unknown };
  if (obj.type !== undefined && obj.type !== "map") {
    return { ...fallback, errors: [`Unsupported file type ${JSON.stringify(obj.type)} (expected "map").`] };
  }
  if (!Array.isArray(obj.axes) || !Array.isArray(obj.buttons)) {
    return {
      ...fallback,
      errors: ['Map file needs "axes" (6 entries) and "buttons" (16 entries) arrays.'],
    };
  }
  if (obj.axes.length !== AXIS_COUNT || obj.buttons.length !== BUTTON_COUNT) {
    return {
      ...fallback,
      errors: [`Map file must contain exactly ${AXIS_COUNT} axes and ${BUTTON_COUNT} buttons.`],
    };
  }
  const errors: string[] = [];
  obj.axes.forEach((raw, i) => {
    if (raw === null || typeof raw !== "object" || Array.isArray(raw)) {
      errors.push(`Axis ${i + 1}: expected an object with ch/min/max/invert.`);
      return;
    }
    const rec = raw as Record<string, unknown>;
    for (const key of ["ch", "min", "max"]) {
      if (rec[key] !== undefined && typeof rec[key] !== "number") {
        errors.push(`Axis ${i + 1}: "${key}" must be a number.`);
      }
    }
    if (rec.invert !== undefined && typeof rec.invert !== "boolean") {
      errors.push(`Axis ${i + 1}: "invert" must be true or false.`);
    }
  });
  obj.buttons.forEach((raw, i) => {
    if (raw === null || typeof raw !== "object" || Array.isArray(raw)) {
      errors.push(`Button ${i + 1}: expected an object with ch/th.`);
      return;
    }
    const rec = raw as Record<string, unknown>;
    for (const key of ["ch", "th"]) {
      if (rec[key] !== undefined && typeof rec[key] !== "number") {
        errors.push(`Button ${i + 1}: "${key}" must be a number.`);
      }
    }
  });
  if (errors.length > 0) {
    return { axes: cloneAxes(DEFAULT_AXES), buttons: cloneButtons(DEFAULT_BUTTONS), errors };
  }
  const axes = cloneAxes(obj.axes as AxisMapping[]);
  const buttons = cloneButtons(obj.buttons as ButtonMapping[]);
  const { errors: rangeErrors } = buildMapPayload(axes, buttons);
  if (rangeErrors.length > 0) {
    return { axes, buttons, errors: rangeErrors };
  }
  return { axes, buttons, errors: [] };
}

// ---------------------------------------------------------------------------
// Telemetry history + sparkline geometry
// ---------------------------------------------------------------------------

/** Number of recent telemetry samples kept for the sparkline charts. */
export const HISTORY_LENGTH = 90;

export interface HistoryPoint {
  lq: number;
  rfLq: number;
  rssi: number;
  jitterUs: number;
}

export function historyPoint(st: DeviceStatus): HistoryPoint {
  return {
    lq: Number(st.link_quality_pct ?? 0),
    rfLq: Number(st.rf_lq_pct ?? 0),
    rssi: Number(st.rf_uplink_rssi_dbm ?? 0),
    jitterUs: Number(st.hid_jitter_max_us ?? 0),
  };
}

/** Append a sample, keeping at most the newest `HISTORY_LENGTH` points. */
export function pushHistory(history: HistoryPoint[], point: HistoryPoint): HistoryPoint[] {
  const next =
    history.length >= HISTORY_LENGTH
      ? history.slice(history.length - HISTORY_LENGTH + 1)
      : history.slice();
  next.push(point);
  return next;
}

/** SVG polyline points for `values` inside `width` x `height` (y inverted, auto-scaled). */
export function sparklinePoints(values: number[], width = 200, height = 36, pad = 3): string {
  if (values.length === 0) return "";
  const finite = values.filter((v) => Number.isFinite(v));
  if (finite.length === 0) return "";
  let min = Math.min(...finite);
  let max = Math.max(...finite);
  if (min === max) {
    min -= 1;
    max += 1;
  }
  const usableH = height - pad * 2;
  const denom = values.length > 1 ? values.length - 1 : 1;
  return values
    .map((v, i) => {
      const x = values.length > 1 ? pad + (i * (width - pad * 2)) / denom : width / 2;
      const value = Number.isFinite(v) ? v : min;
      const y = pad + (1 - (value - min) / (max - min)) * usableH;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
}
