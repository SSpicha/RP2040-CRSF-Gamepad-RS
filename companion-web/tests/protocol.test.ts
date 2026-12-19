import test from "node:test";
import assert from "node:assert/strict";
import {
  AXIS_COUNT,
  AXIS_NAMES,
  AXIS_ROLES,
  BUTTON_COUNT,
  CALIBRATION_MIN_SPAN,
  CRSF_CHANNEL_MAX,
  CRSF_CHANNEL_MIN,
  CRSF_CHANNEL_CENTER,
  DEFAULT_AXES,
  DEFAULT_BUTTONS,
  HISTORY_LENGTH,
  MAPPING_PRESETS,
  PROFILE_CH_OFF,
  PROFILE_COUNT,
  applyAxisPreset,
  applyCalibrationToAxes,
  buildMapPayload,
  calibrationSpan,
  cloneAxes,
  cloneButtons,
  demoFrame,
  formatCutoff,
  formatUptime,
  historyPoint,
  isForkProto,
  latencyTone,
  neutralChannels,
  newCalibration,
  observeCalibration,
  parseMapFile,
  pushHistory,
  qualityTone,
  serializeMapFile,
  sparklinePoints,
  validateExpoSettings,
  validateSettings,
  type HistoryPoint,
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
  assert.deepEqual(validateSettings("50.0", "4", true), {
    cutoff: 50,
    deadband: 4,
    failsafeMs: 500,
    hysteresis: 0,
    errors: [],
  });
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

  // Fork settings: failsafe timeout 100–5000 ms and button hysteresis 0–500.
  const fork = validateSettings("50.0", "4", true, "1500", "25");
  assert.deepEqual(fork.errors, []);
  assert.equal(fork.failsafeMs, 1500);
  assert.equal(fork.hysteresis, 25);
  assert.deepEqual(validateSettings("50", "4", true, "100", "0").errors, []);
  assert.deepEqual(validateSettings("50", "4", true, "5000", "500").errors, []);
  for (const [f, h, re] of [
    ["99", "0", /Failsafe timeout/],
    ["5001", "0", /Failsafe timeout/],
    ["500.5", "0", /Failsafe timeout/],
    ["abc", "0", /Failsafe timeout/],
    ["500", "-1", /hysteresis/],
    ["500", "501", /hysteresis/],
    ["500", "1.5", /hysteresis/],
  ] as const) {
    const res = validateSettings("50", "4", true, f, h);
    assert.ok(
      res.errors.some((e) => re.test(e)),
      `${f}/${h} accepted: ${res.errors.join("; ")}`,
    );
  }
  // Upstream firmware: fork-only drafts are ignored, not validated.
  assert.deepEqual(validateSettings("50", "nonsense", false, "0", "9999").errors, []);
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

test("axis presets remap channels in HID order without touching calibration", () => {
  assert.deepEqual(
    MAPPING_PRESETS.map((p) => p.id),
    ["aetr", "taer"],
  );
  assert.deepEqual(applyAxisPreset(DEFAULT_AXES, "aetr").map((a) => a.ch), [0, 1, 2, 3, 4, 5]);
  const src: AxisMapping[] = cloneAxes(DEFAULT_AXES).map((a, i) => ({
    ...a,
    min: 200 + i,
    max: 1700 + i,
    invert: i % 2 === 1,
  }));
  const taer = applyAxisPreset(src, "taer");
  assert.deepEqual(
    taer.map((a) => a.ch),
    [1, 2, 0, 3, 4, 5],
  );
  taer.forEach((a, i) => {
    assert.equal(a.min, src[i].min);
    assert.equal(a.max, src[i].max);
    assert.equal(a.invert, src[i].invert);
  });
  assert.deepEqual(
    src.map((a) => a.ch),
    [0, 1, 2, 3, 4, 5],
    "source must not be mutated",
  );
  const unknown = applyAxisPreset(src, "nope");
  assert.deepEqual(
    unknown.map((a) => a.ch),
    [0, 1, 2, 3, 4, 5],
  );
  assert.notEqual(unknown, src);
});

test("calibration captures live extremes only for mapped axis channels", () => {
  const axes = cloneAxes(DEFAULT_AXES);
  axes[2] = { ...axes[2], ch: 9 }; // Throttle on CH10 (index 9)
  let cal = newCalibration();
  assert.equal(cal.samples, 0);
  assert.equal(calibrationSpan(cal, 0), 0);

  cal = observeCalibration(cal, neutralChannels(), axes); // all 992
  assert.equal(cal.samples, 1);
  assert.deepEqual(cal.min.slice(0, AXIS_COUNT), [992, 992, 992, 992, 992, 992]);
  assert.deepEqual(cal.max.slice(0, AXIS_COUNT), [992, 992, 992, 992, 992, 992]);

  const ch = neutralChannels();
  ch[0] = 172;
  ch[1] = 1811;
  ch[2] = 992;
  ch[3] = 2047;
  ch[4] = 0;
  ch[5] = 1500;
  ch[9] = 900;
  cal = observeCalibration(cal, ch, axes);
  assert.equal(cal.samples, 2);
  assert.deepEqual(cal.min.slice(0, AXIS_COUNT), [172, 992, 900, 992, 0, 992]);
  assert.deepEqual(cal.max.slice(0, AXIS_COUNT), [992, 1811, 992, 2047, 992, 1500]);
  assert.equal(calibrationSpan(cal, 0), 820);
  assert.equal(calibrationSpan(cal, 2), 92);

  // Values beyond 0..2047 are clamped to the calibration limits.
  const big = observeCalibration(
    newCalibration(),
    [5000, -3, 992, 992, 992, 992, 992, 992, 992, 992, 992, 992, 992, 992, 992, 992],
    axes,
  );
  assert.equal(big.min[0], 2047);
  assert.equal(big.max[1], 0);
});

test("applyCalibrationToAxes updates moved axes and skips the rest", () => {
  const axes = cloneAxes(DEFAULT_AXES).map((a, i) => ({
    ...a,
    min: 150 + i,
    max: 1900 - i,
  }));
  let cal = newCalibration();
  const before = neutralChannels();
  const after = neutralChannels();
  after[0] = 100; // X (CH1): 992 -> 100, span 892
  after[2] = 992 + CALIBRATION_MIN_SPAN - 1; // Z (CH3): span 63 < 64 -> skipped
  after[4] = 2047; // RY (CH5): span 1055
  cal = observeCalibration(cal, before, axes);
  cal = observeCalibration(cal, after, axes);

  const res = applyCalibrationToAxes(axes, cal);
  assert.deepEqual(res.applied, [0, 4]);
  assert.deepEqual(res.skipped, [1, 2, 3, 5]);
  assert.deepEqual([res.axes[0].min, res.axes[0].max], [100, 992]);
  assert.deepEqual([res.axes[4].min, res.axes[4].max], [992, 2047]);
  assert.equal(res.axes[2].min, axes[2].min);
  assert.equal(res.axes[2].max, axes[2].max);
  assert.deepEqual(buildMapPayload(res.axes, DEFAULT_BUTTONS).errors, []);

  // Empty calibration: nothing applied.
  assert.deepEqual(applyCalibrationToAxes(axes, newCalibration()).applied, []);
  // A lower threshold accepts the 63-count axis as well.
  const loose = applyCalibrationToAxes(axes, cal, 60);
  assert.deepEqual(loose.applied, [0, 2, 4]);
  assert.deepEqual(loose.skipped, [1, 3, 5]);
});

test("map export/import round-trips and validates files", () => {
  const ax = cloneAxes(DEFAULT_AXES);
  ax[0] = { ch: 3, min: 150, max: 1900, invert: true };
  ax[5] = { ch: 2, min: 0, max: 2047, invert: false };
  const btn = cloneButtons(DEFAULT_BUTTONS);
  btn[0] = { idx: 0, ch: 15, th: 900 };
  btn[15] = { idx: 15, ch: 1, th: 1900 };

  const text = serializeMapFile(ax, btn);
  assert.ok(text.includes('"type": "map"'));
  assert.ok(text.includes("\n  "));
  const back = parseMapFile(text);
  assert.deepEqual(back.errors, []);
  assert.deepEqual(back.axes, ax);
  assert.deepEqual(back.buttons, btn);
  // The "type" field is optional (hand-written files work too).
  assert.deepEqual(parseMapFile(JSON.stringify({ axes: ax, buttons: btn })).axes, ax);

  assert.ok(parseMapFile("not json").errors.length > 0);
  assert.ok(parseMapFile("").errors.length > 0);
  assert.ok(parseMapFile("[]").errors.length > 0);
  assert.ok(parseMapFile(JSON.stringify({ type: "status", axes: ax, buttons: btn })).errors.length > 0);
  assert.ok(
    parseMapFile(JSON.stringify({ type: "map", axes: ax.slice(0, 5), buttons: btn })).errors.length > 0,
  );
  assert.ok(
    parseMapFile(JSON.stringify({ type: "map", axes: ax, buttons: btn.slice(0, 15) })).errors.length > 0,
  );

  const clone = () => JSON.parse(JSON.stringify({ type: "map", axes: ax, buttons: btn }));
  const badCh = clone();
  badCh.axes[0].ch = "3";
  assert.ok(parseMapFile(JSON.stringify(badCh)).errors.some((e) => /Axis 1: "ch" must be a number/.test(e)));
  const badInv = clone();
  badInv.axes[1].invert = 1;
  assert.ok(parseMapFile(JSON.stringify(badInv)).errors.some((e) => /invert/.test(e)));
  const badTh = clone();
  badTh.buttons[2].th = "1500";
  assert.ok(parseMapFile(JSON.stringify(badTh)).errors.some((e) => /Button 3: "th"/.test(e)));
  const badChannel = clone();
  badChannel.axes[0].ch = 16;
  assert.ok(
    parseMapFile(JSON.stringify(badChannel)).errors.some((e) => /channel must be an integer 0–15/.test(e)),
  );
  const badRange = clone();
  badRange.buttons[0].th = 800;
  assert.ok(
    parseMapFile(JSON.stringify(badRange)).errors.some((e) =>
      /threshold must be an integer 900–1900/.test(e),
    ),
  );
});

test("history keeps the newest samples and sparkline geometry inverts values", () => {
  const st = demoFrame(500, 10).status;
  const point = historyPoint(st);
  assert.equal(point.lq, st.link_quality_pct);
  assert.equal(point.rfLq, st.rf_lq_pct);
  assert.equal(point.rssi, st.rf_uplink_rssi_dbm);
  assert.equal(point.jitterUs, st.hid_jitter_max_us);

  let history: HistoryPoint[] = [];
  for (let i = 0; i < HISTORY_LENGTH + 5; i++) {
    history = pushHistory(history, { lq: i, rfLq: i, rssi: -i, jitterUs: i * 100 });
  }
  assert.equal(history.length, HISTORY_LENGTH);
  assert.equal(history[0].lq, 5);
  assert.equal(history[history.length - 1].lq, HISTORY_LENGTH + 4);
  const before = history;
  const after = pushHistory(history, { lq: 999, rfLq: 0, rssi: 0, jitterUs: 0 });
  assert.notEqual(after, before);
  assert.equal(before[before.length - 1].lq, HISTORY_LENGTH + 4);

  assert.equal(sparklinePoints([]), "");
  // Single value sits in the horizontal middle at mid height (200x36, pad 3 -> y = 18).
  assert.equal(sparklinePoints([5]), "100.0,18.0");
  // Higher value -> smaller y (SVG y grows downwards).
  assert.deepEqual(sparklinePoints([0, 10], 200, 36, 3).split(" "), ["3.0,33.0", "197.0,3.0"]);
  // Constant series does not divide by zero and stays centred.
  const flat = sparklinePoints([7, 7, 7]).split(" ");
  assert.equal(flat.length, 3);
  assert.ok(flat.every((p) => p.endsWith(",18.0")));
});

test("expo profile validation accepts the firmware ranges and rejects bad drafts", () => {
  const zeros = () =>
    Array.from({ length: PROFILE_COUNT }, () => Array.from({ length: AXIS_COUNT }, () => "0"));
  const ok = validateExpoSettings({
    profile: "1",
    profileCh: "6",
    profileTh: "1500",
    expo: [
      ["0", "10", "20", "30", "40", "50"],
      ["100", "0", "50", "0", "25", "0"],
    ],
  });
  assert.deepEqual(ok.errors, []);
  assert.equal(ok.profile, 1);
  assert.equal(ok.profileCh, 6);
  assert.equal(ok.profileTh, 1500);
  assert.deepEqual(ok.expo, [
    [0, 10, 20, 30, 40, 50],
    [100, 0, 50, 0, 25, 0],
  ]);
  const manual = validateExpoSettings({
    profile: "0",
    profileCh: "off",
    profileTh: "0",
    expo: zeros(),
  });
  assert.deepEqual(manual.errors, []);
  assert.equal(manual.profileCh, PROFILE_CH_OFF);
  // Boundaries: CH16 (index 15) is a valid switch channel, threshold 0..2047.
  const edge = validateExpoSettings({
    profile: "0",
    profileCh: "15",
    profileTh: "2047",
    expo: zeros(),
  });
  assert.deepEqual(edge.errors, []);
  assert.equal(edge.profileCh, 15);

  for (const [patch, re] of [
    [{ profile: "2" }, /Manual profile/],
    [{ profile: "-1" }, /Manual profile/],
    [{ profile: "0.5" }, /Manual profile/],
    [{ profile: "abc" }, /Manual profile/],
    [{ profileCh: "16" }, /switch channel/],
    [{ profileCh: "abc" }, /switch channel/],
    [{ profileTh: "2048" }, /threshold/],
    [{ profileTh: "-1" }, /threshold/],
    [{ profileTh: "1500.5" }, /threshold/],
  ] as const) {
    const res = validateExpoSettings({
      profile: "0",
      profileCh: "off",
      profileTh: "1500",
      expo: zeros(),
      ...patch,
    });
    assert.ok(
      res.errors.some((e) => re.test(e)),
      `${JSON.stringify(patch)} accepted: ${res.errors.join("; ")}`,
    );
  }
  for (const bad of ["-1", "101", "50.5", "abc"]) {
    const expo = zeros();
    expo[1][3] = bad;
    const res = validateExpoSettings({ profile: "0", profileCh: "off", profileTh: "1500", expo });
    assert.ok(
      res.errors.some((e) => /Profile 2 RX: expo must be an integer 0–100%/.test(e)),
      `${bad}: ${res.errors.join("; ")}`,
    );
  }

  // Demo status carries the fork profile defaults so the controls sync.
  const demo = demoFrame(500, 10).status;
  assert.equal(demo.profile, 0);
  assert.equal(demo.profile_ch, PROFILE_CH_OFF);
  assert.equal(demo.profile_th, 1500);
  assert.equal(demo.profile_active, 0);
  assert.deepEqual(demo.expo0, [0, 0, 0, 0, 0, 0]);
  assert.deepEqual(demo.expo1, [0, 0, 0, 0, 0, 0]);
});
