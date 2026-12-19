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
  errors: string[];
}

export function validateSettings(
  cutoffText: string,
  deadbandText: string,
  checkDeadband: boolean,
): SettingsValidation {
  const errors: string[] = [];
  const cutoff = Number(cutoffText);
  if (!Number.isFinite(cutoff) || cutoff < SMOOTHING_CUTOFF_MIN || cutoff > SMOOTHING_CUTOFF_MAX) {
    errors.push(`Cutoff must be ${SMOOTHING_CUTOFF_MIN}–${SMOOTHING_CUTOFF_MAX} Hz`);
  }
  const deadband = Number(deadbandText);
  if (checkDeadband && (!Number.isInteger(deadband) || deadband < DEADBAND_MIN || deadband > DEADBAND_MAX)) {
    errors.push(`Deadband must be an integer ${DEADBAND_MIN}–${DEADBAND_MAX}`);
  }
  return { cutoff, deadband, errors };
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
