import test from "node:test";
import assert from "node:assert/strict";
import {
  AXIS_COUNT,
  AXIS_NAMES,
  AXIS_ROLES,
  BUTTON_COUNT,
  CRSF_CHANNEL_MAX,
  CRSF_CHANNEL_MIN,
  CRSF_CHANNEL_CENTER,
  DEFAULT_AXES,
  DEFAULT_BUTTONS,
  buildMapPayload,
  cloneAxes,
  cloneButtons,
  demoFrame,
  formatCutoff,
  formatUptime,
  isForkProto,
  latencyTone,
  neutralChannels,
  qualityTone,
  validateSettings,
} from "../src/protocol.ts";
import type { AxisMapping, ButtonMapping } from "../src/types.ts";

const axes = (): AxisMapping[] => cloneAxes(DEFAULT_AXES);
const buttons = (): ButtonMapping[] => cloneButtons(DEFAULT_BUTTONS);

test("axis order matches the HID report / firmware axes 0..5", () => {
  assert.deepEqual([...AXIS_NAMES], ["X", "Y", "Z", "RX", "RY", "RZ"]);
  assert.deepEqual([...AXIS_ROLES], ["Roll", "Pitch", "Throttle", "Yaw", "AUX1", "AUX2"]);
  assert.equal(AXIS_COUNT, 6);
  assert.equal(BUTTON_COUNT, 16);
  assert.equal(DEFAULT_AXES.length, 6);
  assert.equal(DEFAULT_BUTTONS.length, 16);
});

test("default maps build a valid compact app set map payload", () => {
  const { json, errors } = buildMapPayload(DEFAULT_AXES, DEFAULT_BUTTONS);
  assert.deepEqual(errors, []);
  const p = JSON.parse(json) as Record<string, number>;
  assert.equal(Object.keys(p).length, 6 * 4 + 16 * 2);
  for (let i = 0; i < 6; i++) {
    assert.equal(p[`a${i}`], i);
    assert.equal(p[`min${i}`], CRSF_CHANNEL_MIN);
    assert.equal(p[`max${i}`], CRSF_CHANNEL_MAX);
    assert.equal(p[`inv${i}`], 0);
  }
  for (let i = 0; i < 16; i++) {
    assert.equal(p[`b${i}`], 6 + (i % 10));
    assert.equal(p[`t${i}`], 1500);
  }
  // Bigger than the old 256-byte CLI buffer, fits the fork's 1024-byte line.
  assert.ok(json.length > 256, `payload len ${json.length}`);
  assert.ok(json.length < 900, `payload len ${json.length}`);
  assert.ok(!json.includes(" "), "payload must be compact (no whitespace)");
});

test("custom map values and inversion are encoded", () => {
  const a = axes();
  a[0] = { ch: 9, min: 200, max: 1700, invert: true };
  a[5] = { ch: 2, min: 0, max: 2047, invert: false };
  const b = buttons();
  b[0] = { idx: 0, ch: 15, th: 900 };
  b[15] = { idx: 15, ch: 0, th: 1900 };
  const { json, errors } = buildMapPayload(a, b);
  assert.deepEqual(errors, []);
  const p = JSON.parse(json) as Record<string, number>;
  assert.equal(p.a0, 9);
  assert.equal(p.min0, 200);
  assert.equal(p.max0, 1700);
  assert.equal(p.inv0, 1);
  assert.equal(p.a5, 2);
  assert.equal(p.min5, 0);
  assert.equal(p.max5, 2047);
  assert.equal(p.inv5, 0);
  assert.equal(p.b0, 15);
  assert.equal(p.t0, 900);
  assert.equal(p.b15, 0);
  assert.equal(p.t15, 1900);
});

test("mapping validation rejects bad channels, calibration and thresholds", () => {
  {
    const a = axes();
    a[0].ch = 16;
    const { errors } = buildMapPayload(a, buttons());
    assert.equal(errors.length, 1);
    assert.match(errors[0], /X \(Roll\): channel/);
  }
  {
    const a = axes();
    a[1].ch = -1;
    assert.equal(buildMapPayload(a, buttons()).errors.length, 1);
  }
  {
    const a = axes();
    a[2].ch = 3.5;
    assert.equal(buildMapPayload(a, buttons()).errors.length, 1);
  }
  {
    const a = axes();
    a[0].min = -1;
    a[0].max = 2048;
    const { errors } = buildMapPayload(a, buttons());
    assert.equal(errors.length, 2);
    assert.ok(errors.some((e) => /min must be an integer/.test(e)));
    assert.ok(errors.some((e) => /max must be an integer/.test(e)));
  }
  {
    const a = axes();
    a[0].min = 1811;
    a[0].max = 1811;
    const { errors } = buildMapPayload(a, buttons());
    assert.equal(errors.length, 1);
    assert.match(errors[0], /must be less than max/);
  }
  {
    const b = buttons();
    b[0].th = 899;
    b[15].th = 1901;
    b[3].th = 1500.5;
    const { errors } = buildMapPayload(axes(), b);
    assert.equal(errors.length, 3);
    assert.ok(errors.every((e) => /threshold must be an integer 900–1900/.test(e)));
  }
  {
    const b = buttons();
    b[7].ch = 20;
    const { errors } = buildMapPayload(axes(), b);
    assert.equal(errors.length, 1);
    assert.match(errors[0], /^B8: channel/);
  }
  {
    const { errors } = buildMapPayload(axes().slice(0, 5), buttons());
    assert.ok(errors.some((e) => /Expected 6 axes/.test(e)));
    const short = buildMapPayload(axes(), buttons().slice(0, 15)).errors;
    assert.ok(short.some((e) => /Expected 16 buttons/.test(e)));
  }
});

test("clone helpers normalise missing fields and copy objects", () => {
  const src = [
    { ch: 3 },
    { ch: 1, min: 100, max: 900, invert: true },
  ] as unknown as AxisMapping[];
  const copy = cloneAxes(src);
  assert.equal(copy.length, 6);
  assert.deepEqual(copy[0], { ch: 3, min: 172, max: 1811, invert: false });
  assert.deepEqual(copy[1], { ch: 1, min: 100, max: 900, invert: true });
  assert.equal(copy[5].ch, 5);
  copy[1].min = 5;
  assert.equal(src[1].min, 100, "source must not be mutated");

  const bsrc = [{ idx: 0, ch: 9, th: 1600 }] as ButtonMapping[];
  const bcopy = cloneButtons(bsrc);
  assert.equal(bcopy.length, 16);
  assert.deepEqual(bcopy[0], { idx: 0, ch: 9, th: 1600 });
  assert.deepEqual(bcopy[1], { idx: 1, ch: 7, th: 1500 });
  bcopy[0].th = 1000;
  assert.equal(bsrc[0].th, 1600);
});

test("protocol detection distinguishes the fork from upstream 1.0", () => {
  assert.equal(isForkProto("0.2.0-fork"), true);
  assert.equal(isForkProto("0.2.0-fork-demo"), true);
  assert.equal(isForkProto("0.3.0-FORK"), true);
  assert.equal(isForkProto("1.0"), false);
  assert.equal(isForkProto(""), false);
  assert.equal(isForkProto(null), false);
  assert.equal(isForkProto(undefined), false);
});

test("settings validation mirrors firmware ranges", () => {
  assert.deepEqual(validateSettings("50.0", "4", true), { cutoff: 50, deadband: 4, errors: [] });
  assert.deepEqual(validateSettings("0.1", "0", true).errors, []);
  assert.deepEqual(validateSettings("1000", "1000", true).errors, []);
  assert.equal(validateSettings("0.05", "4", true).errors.length, 1);
  assert.equal(validateSettings("1000.1", "4", true).errors.length, 1);
  assert.equal(validateSettings("abc", "4", true).errors.length, 1);
  assert.equal(validateSettings("50", "1001", true).errors.length, 1);
  assert.equal(validateSettings("50", "-1", true).errors.length, 1);
  assert.equal(validateSettings("50", "4.5", true).errors.length, 1);
  // Non-fork firmware: deadband is not sent, so its draft is not validated.
  assert.deepEqual(validateSettings("50", "nonsense", false).errors, []);
});

test("formatCutoff prints one decimal like the firmware JSON", () => {
  assert.equal(formatCutoff(50), "50.0");
  assert.equal(formatCutoff(45.5), "45.5");
  assert.equal(formatCutoff(33.3), "33.3");
  assert.equal(formatCutoff(0.1), "0.1");
  assert.equal(formatCutoff(1000), "1000.0");
  assert.equal(formatCutoff(undefined), "50.0");
  assert.equal(formatCutoff(Number.NaN), "50.0");
});

test("formatUptime and tone helpers", () => {
  assert.equal(formatUptime(0), "00:00:00");
  assert.equal(formatUptime(61_000), "00:01:01");
  assert.equal(formatUptime(3_661_000), "01:01:01");
  assert.equal(formatUptime(90_061_000), "1d 01:01:01");
  assert.equal(formatUptime(Number.NaN), "—");
  assert.equal(formatUptime(undefined), "—");

  assert.equal(qualityTone(90), "ok");
  assert.equal(qualityTone(80), "ok");
  assert.equal(qualityTone(79), "warn");
  assert.equal(qualityTone(60), "warn");
  assert.equal(qualityTone(59), "danger");
  assert.equal(qualityTone(Number.NaN), "neutral");

  assert.equal(latencyTone(5, 20, 60), "ok");
  assert.equal(latencyTone(20, 20, 60), "ok");
  assert.equal(latencyTone(21, 20, 60), "warn");
  assert.equal(latencyTone(60, 20, 60), "warn");
  assert.equal(latencyTone(61, 20, 60), "danger");
  assert.equal(latencyTone(Number.NaN, 20, 60), "neutral");
});

test("neutralChannels returns a fresh 16 x 992 array", () => {
  const a = neutralChannels();
  const b = neutralChannels();
  assert.equal(a.length, 16);
  assert.ok(a.every((v) => v === CRSF_CHANNEL_CENTER));
  a[0] = 0;
  assert.equal(b[0], CRSF_CHANNEL_CENTER);
});

test("demoFrame emits a complete fork-shaped status with channels", () => {
  const f = demoFrame(1500, 375);
  assert.equal(f.status.type, "status");
  assert.equal(f.status.proto, "0.2.0-fork-demo");
  assert.equal(isForkProto(f.status.proto), true);
  assert.equal(f.channels.length, 16);
  assert.ok(f.channels.every((c) => c >= CRSF_CHANNEL_MIN && c <= CRSF_CHANNEL_MAX));
  assert.deepEqual(f.status.channels, f.channels);
  for (const key of [
    "uptime_ms",
    "mode",
    "link_active",
    "packet_rate_hz",
    "last_packet_age_ms",
    "link_quality_pct",
    "rf_stats_valid",
    "rf_lq_pct",
    "rf_uplink_rssi_dbm",
    "rf_uplink_snr_db",
    "rf_stats_age_ms",
    "smoothing",
    "cutoff_hz",
    "deadband",
    "loop0_hz",
    "loop1_hz",
    "process_avg_us",
    "process_p95_us",
    "process_max_us",
    "transport_overflow",
    "transport_max_buffered",
    "mem_free",
    "packets",
    "hid_hz",
    "hid_jitter_max_us",
    "hid_missed_ticks",
  ] as const) {
    assert.notEqual((f.status as unknown as Record<string, unknown>)[key], undefined, `missing ${key}`);
  }
  assert.equal(f.status.packets, 375);
  const later = demoFrame(2500, 625);
  assert.notDeepEqual(later.channels, f.channels);
  assert.equal(later.status.uptime_ms, 2500);
});
