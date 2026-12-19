export type DeviceMode = "gamepad" | "passthrough";

export interface AxisMapping {
  ch: number;
  min?: number;
  max?: number;
  invert?: boolean;
}

export interface ButtonMapping {
  idx: number;
  ch: number;
  th: number;
}

/**
 * `app get status` / telemetry push.
 *
 * The first block is the upstream companion-web schema (24 keys, protocol
 * 1.0). The fork (protocol 0.2.0-fork) returns the same keys plus the
 * fork-specific `packets` and `hid_*` metrics, which are optional so the
 * same UI works with both firmwares.
 */
export interface DeviceStatus {
  type: "status";
  proto: string;
  uptime_ms: number;
  mode: DeviceMode;
  link_active: boolean;
  packet_rate_hz: number;
  last_packet_age_ms: number;
  link_quality_pct: number;
  rf_stats_valid: boolean;
  rf_lq_pct: number;
  rf_uplink_rssi_dbm: number;
  rf_uplink_snr_db: number;
  rf_stats_age_ms: number;
  smoothing: boolean;
  cutoff_hz: number;
  deadband: number;
  loop0_hz: number;
  loop1_hz: number;
  process_avg_us: number;
  process_p95_us: number;
  process_max_us: number;
  transport_overflow: number;
  transport_max_buffered: number;
  mem_free: number;
  channels?: number[];
  // Fork-only extras (protocol 0.2.0-fork).
  packets?: number;
  hid_hz?: number;
  hid_jitter_max_us?: number;
  hid_missed_ticks?: number;
  /** Configurable failsafe timeout in ms (default 500). */
  failsafe_ms?: number;
  /** true: failsafe holds the last output instead of the safe axes. */
  failsafe_hold?: boolean;
  /** Button hysteresis half-band in raw counts (0 = single threshold). */
  button_hysteresis?: number;
  /** Manual expo profile (0 or 1) used while `profile_ch` is off. */
  profile?: number;
  /** RC channel (0–15) selecting profile 1 above `profile_th`; 16 = manual. */
  profile_ch?: number;
  /** Profile switch threshold in raw counts (0–2047). */
  profile_th?: number;
  /** Expo profile currently applied by the firmware (runtime value). */
  profile_active?: number;
  /** Expo percentage per HID axis (X, Y, Z, RX, RY, RZ) for profile 1. */
  expo0?: number[];
  /** Expo percentage per HID axis for profile 2. */
  expo1?: number[];
}

export interface MapPayload {
  type: "map";
  axes: AxisMapping[];
  buttons: ButtonMapping[];
}

export interface ProtoPayload {
  type: "proto";
  version: string;
}

export interface AckPayload {
  type: "ack";
  set?: string;
  stream?: string;
  interval_ms?: number;
  [key: string]: unknown;
}

export interface OkPayload {
  type: "ok";
  saved?: boolean;
  seq?: number;
  reset?: boolean;
  rebooting?: boolean;
  [key: string]: unknown;
}

export interface ErrorPayload {
  type: "error";
  msg?: string;
  message?: string;
  [key: string]: unknown;
}

/** A JSON message decoded from the serial line. */
export type IncomingMessage =
  | DeviceStatus
  | MapPayload
  | ProtoPayload
  | AckPayload
  | OkPayload
  | ErrorPayload
  | ({ type: string } & Record<string, unknown>);
