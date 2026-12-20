//! Pure, hardware-independent logic of the CRSF -> USB HID gamepad fork.
//!
//! This crate is `no_std` (plus `alloc`-free) and contains **no hardware code**.
//! The firmware crate links it, and `cargo test` on the host exercises the
//! exact same functions that run on the RP2040: axis mapping, HID report
//! building, JSON replies and the flash config codec.

#![no_std]

use core::fmt::Write as _;

pub const CRSF_MIN: u16 = 172;
pub const CRSF_MAX: u16 = 1811;
pub const CRSF_CENTER: u16 = 992;
pub const DEADBAND: i32 = 4;
/// Default failsafe timeout (no RC frame for more than this -> failsafe).
pub const FAILSAFE_MS: u64 = 500;
/// Configurable failsafe timeout limits, in milliseconds.
pub const FAILSAFE_MS_MIN: u16 = 100;
pub const FAILSAFE_MS_MAX: u16 = 5000;
pub const BUTTON_TH: u16 = 1500;
/// Maximum configurable button hysteresis width, in raw CRSF counts.
pub const BUTTON_HYSTERESIS_MAX: u16 = 500;
/// Number of expo profiles (each with its own 6-axis expo array).
pub const PROFILE_COUNT: usize = 2;
/// `profile_ch` value meaning "manual profile selection" (no RC switch).
pub const PROFILE_CH_OFF: u8 = 16;
/// Maximum expo percentage (100 = pure cubic curve).
pub const EXPO_MAX: u8 = 100;
pub const PASSTHROUGH_DEFAULT_BAUD: u32 = 420_000;
pub const SMOOTHING_DEFAULT_CUTOFF_HZ: f32 = 50.0;
pub const CUTOFF_MIN_HZ: f32 = 0.1;
pub const CUTOFF_MAX_HZ: f32 = 1000.0;
/// Status LED brightness, same 0..255 scale as upstream `setBrightness(40)`.
pub const LED_BRIGHTNESS: u8 = 40;

/// Packed 0..255 RGB color (kept local so `crsf-core` stays hardware-free).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LedColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl LedColor {
    pub const OFF: Self = Self { r: 0, g: 0, b: 0 };
}

/// Dim a color like `Adafruit_NeoPixel::setBrightness` (`component * b >> 8`).
pub fn scale_led(color: LedColor, brightness: u8) -> LedColor {
    let s = |c: u8| ((c as u16 * brightness as u16) >> 8) as u8;
    LedColor {
        r: s(color.r),
        g: s(color.g),
        b: s(color.b),
    }
}

/// Status color for the WS2812 on GP16, matching the upstream C++ patterns:
/// - passthrough: orange (255,100,0), blinking every 150 ms;
/// - gamepad failsafe: red (255,0,0), blinking every 500 ms;
/// - active link: cyan (0,255,255) when smoothing is on, else green (0,255,0).
///
/// All colors are scaled by `LED_BRIGHTNESS`; `now_ms` is the uptime in ms.
pub fn status_led_color(passthrough: bool, active: bool, smoothing: bool, now_ms: u32) -> LedColor {
    let raw = if passthrough {
        if !(now_ms / 150).is_multiple_of(2) {
            LedColor {
                r: 255,
                g: 100,
                b: 0,
            }
        } else {
            LedColor::OFF
        }
    } else if !active {
        if !(now_ms / 500).is_multiple_of(2) {
            LedColor { r: 255, g: 0, b: 0 }
        } else {
            LedColor::OFF
        }
    } else if smoothing {
        LedColor {
            r: 0,
            g: 255,
            b: 255,
        }
    } else {
        LedColor { r: 0, g: 255, b: 0 }
    };
    scale_led(raw, LED_BRIGHTNESS)
}

/// Protocol/version string reported by the fork (not the upstream 4.x line).
pub const PROTO: &str = "0.2.0-fork";

pub const CONFIG_MAGIC: u32 = 0x4352_5346; // "CRSF"
pub const CONFIG_VERSION: u16 = 4;
/// magic(4) + version(2) + seq(4) + deadband(2) + axes(30) + buttons(48)
/// + smoothing(1) + cutoff f32(4) + failsafe_ms u16(2)
/// + button_hysteresis u16(2) + failsafe_hold u8(1) + profile u8(1)
/// + profile_ch u8(1) + profile_th u16(2) + expo 2x6 u8(12) + crc32(4)
///   = 120 bytes.
pub const CONFIG_BYTES: usize = 120;
/// Size of a version-3 record (no expo/profile fields), accepted for
/// migration with `profile = 0`, `profile_ch = 16` (manual),
/// `profile_th = 1500`, `expo = [[0; 6]; 2]`.
pub const CONFIG_V3_BYTES: usize = 104;
/// Size of a version-2 record (no failsafe/hysteresis fields), accepted for
/// migration with `failsafe_ms = 500`, `failsafe_hold = false`,
/// `button_hysteresis = 0`.
pub const CONFIG_V2_BYTES: usize = 99;
/// Size of a version-1 record still accepted for migration.
pub const CONFIG_V1_BYTES: usize = 94;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisCfg {
    pub ch: usize,
    pub min: u16,
    pub max: u16,
    pub invert: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ButtonCfg {
    pub ch: usize,
    pub th: u16,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    pub axes: [AxisCfg; 6],
    pub buttons: [ButtonCfg; 16],
    pub deadband: u16,
    pub smoothing: bool,
    pub cutoff_hz: f32,
    /// Failsafe timeout in milliseconds (`FAILSAFE_MS_MIN..=FAILSAFE_MS_MAX`).
    pub failsafe_ms: u16,
    /// `false`: failsafe outputs safe axes (`FAILSAFE_AXES`, no buttons);
    /// `true`: failsafe holds the last output emitted while the link was up.
    pub failsafe_hold: bool,
    /// Button hysteresis half-band in raw counts (`0..=BUTTON_HYSTERESIS_MAX`).
    /// `0` keeps the upstream single-threshold behaviour (`raw > th`).
    pub button_hysteresis: u16,
    /// Manual expo profile (0 or 1), used when `profile_ch == PROFILE_CH_OFF`.
    pub profile: u8,
    /// RC channel (0..15) selecting profile 1 when `raw > profile_th`, or
    /// `PROFILE_CH_OFF` (16) for manual selection by `profile`.
    pub profile_ch: u8,
    /// Threshold for the profile switch channel (`0..=2047`).
    pub profile_th: u16,
    /// Expo percentage per profile and HID axis (`0..=100`; 0 = linear).
    pub expo: [[u8; 6]; PROFILE_COUNT],
}

/// AETR default mapping, identical to the C++ `applyDefaultMapping()`.
pub const AXES: [AxisCfg; 6] = [
    AxisCfg {
        ch: 0,
        min: CRSF_MIN,
        max: CRSF_MAX,
        invert: false,
    }, // Roll     -> X
    AxisCfg {
        ch: 1,
        min: CRSF_MIN,
        max: CRSF_MAX,
        invert: false,
    }, // Pitch    -> Y
    AxisCfg {
        ch: 2,
        min: CRSF_MIN,
        max: CRSF_MAX,
        invert: false,
    }, // Throttle -> Z
    AxisCfg {
        ch: 3,
        min: CRSF_MIN,
        max: CRSF_MAX,
        invert: false,
    }, // Yaw      -> Rx
    AxisCfg {
        ch: 4,
        min: CRSF_MIN,
        max: CRSF_MAX,
        invert: false,
    }, // AUX1     -> Ry
    AxisCfg {
        ch: 5,
        min: CRSF_MIN,
        max: CRSF_MAX,
        invert: false,
    }, // AUX2     -> Rz
];

/// Buttons 1..16 <- CH7..CH16, then CH7..CH12 again (as in the C++ defaults).
pub const DEFAULT_BUTTONS: [ButtonCfg; 16] = [
    ButtonCfg {
        ch: 6,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 7,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 8,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 9,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 10,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 11,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 12,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 13,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 14,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 15,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 6,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 7,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 8,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 9,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 10,
        th: BUTTON_TH,
    },
    ButtonCfg {
        ch: 11,
        th: BUTTON_TH,
    },
];

pub const DEFAULT_CONFIG: Config = Config {
    axes: AXES,
    buttons: DEFAULT_BUTTONS,
    deadband: DEADBAND as u16,
    smoothing: false,
    cutoff_hz: SMOOTHING_DEFAULT_CUTOFF_HZ,
    failsafe_ms: FAILSAFE_MS as u16,
    failsafe_hold: false,
    button_hysteresis: 0,
    profile: 0,
    profile_ch: PROFILE_CH_OFF,
    profile_th: BUTTON_TH,
    expo: [[0; 6]; PROFILE_COUNT],
};

// ---------------------------------------------------------------------------
// CRSF frame parser (in-fork, replaces the `crsf` 2.0.1 crate in the firmware)
// ---------------------------------------------------------------------------
//
// Why not `crsf` 2.0.1: its `PacketParser::next_raw_packet` pops a full
// `MAX_PACKET_LENGTH` (64) bytes from the ring buffer for every packet instead
// of `2 + len_byte`. When several frames arrive in one UART read (e.g. an RC
// frame immediately followed by LinkStatistics), the bytes after the first
// frame are silently discarded: LinkStatistics never parsed and RC frames were
// dropped. This parser consumes exactly one frame per packet and resyncs on
// the next valid address byte after any error.

/// Valid CRSF sync/destination addresses (handset, controller, receiver, transmitter).
pub const CRSF_ADDRESSES: [u8; 4] = [0xEA, 0xC8, 0xEC, 0xEE];
pub const CRSF_TYPE_LINK_STATISTICS: u8 = 0x14;
pub const CRSF_TYPE_RC_CHANNELS_PACKED: u8 = 0x16;
/// Largest CRSF frame: address + length + 62 bytes (type + payload + CRC).
pub const CRSF_FRAME_MAX: usize = 64;
/// Length byte covers type + payload + CRC, so it ranges 2..=62.
const CRSF_LEN_MIN: usize = 2;
const CRSF_LEN_MAX: usize = 62;

/// CRC-8/DVB-S2 (poly 0xD5, init 0) as used by CRSF over type + payload.
pub fn crc8_dvb_s2(data: &[u8]) -> u8 {
    let mut crc: u8 = 0;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0xD5
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Decoded CRSF frame as far as the gamepad needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrsfFrame {
    RcChannels([u16; 16]),
    LinkStatistics {
        rssi: u8,
        lq: u8,
        snr: i8,
    },
    /// Well-formed frame of a type the fork does not interpret.
    Other(u8),
}

/// Incremental CRSF frame parser: push UART bytes, pull complete frames.
pub struct CrsfParser {
    buf: [u8; 128],
    len: usize,
}

impl Default for CrsfParser {
    fn default() -> Self {
        Self::new()
    }
}

impl CrsfParser {
    pub const fn new() -> Self {
        Self {
            buf: [0; 128],
            len: 0,
        }
    }

    /// Append received bytes. The caller drains `next_frame()` after each
    /// `push_bytes` chunk of at most 64 bytes, so 128 bytes never overflows
    /// (at most 63 leftover bytes + 64 new bytes).
    pub fn push_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.len < self.buf.len() {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
    }

    /// Drop the first `n` buffered bytes.
    pub fn consume(&mut self, n: usize) {
        let n = n.min(self.len);
        self.buf.copy_within(n..self.len, 0);
        self.len -= n;
    }

    pub fn buffered(&self) -> usize {
        self.len
    }

    /// Next complete frame, if any. `Err(())` reports a framing/CRC error that
    /// was skipped; parsing resumes on the following bytes.
    pub fn next_frame(&mut self) -> Option<Result<CrsfFrame, ()>> {
        // Sync: drop bytes until a CRSF address byte.
        while self.len > 0 && !CRSF_ADDRESSES.contains(&self.buf[0]) {
            self.consume(1);
        }
        if self.len < 2 {
            return None;
        }
        let len_byte = self.buf[1] as usize;
        if !(CRSF_LEN_MIN..=CRSF_LEN_MAX).contains(&len_byte) {
            self.consume(1);
            return Some(Err(()));
        }
        let total = 2 + len_byte;
        if self.len < total {
            return None;
        }
        let crc = crc8_dvb_s2(&self.buf[2..total - 1]);
        if crc != self.buf[total - 1] {
            // Not a real frame boundary: advance one byte and resync rather
            // than swallowing the bytes that may hold the next valid frame.
            self.consume(1);
            return Some(Err(()));
        }
        let frame_type = self.buf[2];
        let payload = &self.buf[3..total - 1];
        let frame = match frame_type {
            CRSF_TYPE_RC_CHANNELS_PACKED if payload.len() == 22 => {
                let mut ch = [0u16; 16];
                for (i, slot) in ch.iter_mut().enumerate() {
                    // 16 x 11-bit LSB-first bit stream (same packing as crsf).
                    let bit = i * 11;
                    let byte = bit / 8;
                    let shift = bit % 8;
                    let mut raw: u32 = 0;
                    for k in 0..3 {
                        if let Some(&b) = payload.get(byte + k) {
                            raw |= (b as u32) << (8 * k);
                        }
                    }
                    *slot = ((raw >> shift) & 0x07FF) as u16;
                }
                CrsfFrame::RcChannels(ch)
            }
            CRSF_TYPE_LINK_STATISTICS if payload.len() == 10 => CrsfFrame::LinkStatistics {
                rssi: payload[0],
                lq: payload[2],
                snr: payload[3] as i8,
            },
            other => CrsfFrame::Other(other),
        };
        self.consume(total);
        Some(Ok(frame))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channels {
    pub ch: [u16; 16],
    /// Milliseconds since the last RC frame, `None` if never received.
    pub last_age_ms: Option<u64>,
    pub packets: u32,
}

impl Default for Channels {
    fn default() -> Self {
        Self::new()
    }
}

impl Channels {
    pub const fn new() -> Self {
        Self {
            ch: [CRSF_CENTER; 16],
            last_age_ms: None,
            packets: 0,
        }
    }

    /// Failsafe condition with the default timeout (`FAILSAFE_MS`).
    pub fn is_active(&self) -> bool {
        self.is_active_with(FAILSAFE_MS)
    }

    /// Link is active while the newest RC frame is at most `failsafe_ms` old.
    /// No frame yet (`None`) is always inactive.
    pub fn is_active_with(&self, failsafe_ms: u64) -> bool {
        match self.last_age_ms {
            Some(age) => age <= failsafe_ms,
            None => false,
        }
    }
}

/// Port of `RC_Processor::processAxis` with a configurable deadband.
pub fn map_axis_cfg(raw: u16, cfg: &AxisCfg, deadband: u16) -> i16 {
    let raw = raw.clamp(cfg.min, cfg.max) as i32;
    let center = (cfg.min as i32 + cfg.max as i32) / 2;
    let v = if (raw - center).abs() < deadband as i32 {
        0
    } else if raw >= center {
        let span = (cfg.max as i32 - center).max(1);
        (raw - center) * 32767 / span
    } else {
        let span = (center - cfg.min as i32).max(1);
        (raw - center) * 32767 / span
    };
    let v = v.clamp(-32767, 32767) as i16;
    if cfg.invert {
        -v
    } else {
        v
    }
}

/// Convenience wrapper using the default deadband.
pub fn map_axis(raw: u16, cfg: &AxisCfg) -> i16 {
    map_axis_cfg(raw, cfg, DEADBAND as u16)
}

/// Failsafe HID axes: sticks centered, throttle at minimum.
pub const FAILSAFE_AXES: [i16; 6] = [0, 0, -32767, 0, 0, 0];

/// Expo curve: `y = (1 - e)·x + e·x³` on the normalized axis `x = v / 32767`
/// with `e = expo_pct / 100`. `0%` is bit-exact identity (returns `v`
/// unchanged, so the default keeps upstream parity), `100%` is a pure cubic;
/// the curve is odd (`apply_expo(-v) == -apply_expo(v)`), keeps full scale at
/// ±32767 and softens values near the centre.
///
/// Evaluated in integer fixed point (Q30 for x/x²/x³, Q16 for the blend
/// weight), which avoids the software-float cost on the FPU-less Cortex-M0+
/// (the f32 version added ~85 µs per 1 kHz tick with six axes at 100%; the
/// integer curve stays within ±1 LSB of the exact f32 evaluation).
pub fn apply_expo(v: i16, expo_pct: u8) -> i16 {
    if expo_pct == 0 {
        return v;
    }
    let pct = expo_pct.min(EXPO_MAX) as u64;
    let neg = v < 0;
    let a = (v as i32).unsigned_abs() as u64;
    // x = |v| / 32767 in Q30 (1024 = 1.0), rounded to nearest.
    let x = ((a << 30) + 16_383) / 32_767;
    let x2 = (x * x) >> 30;
    let x3 = (x2 * x) >> 30;
    // e = pct / 100 in Q16.
    let e16 = (pct * 65_536 + 50) / 100;
    let y = (x * (65_536 - e16) + x3 * e16) >> 16;
    let mut mag = (y * 32_767 + (1u64 << 29)) >> 30;
    if mag > 32_767 {
        mag = 32_767;
    }
    if neg {
        -(mag as i16)
    } else {
        mag as i16
    }
}

/// Expo profile currently in effect: when `profile_ch` is a channel (0..15),
/// profile 1 is selected while that raw channel is above `profile_th` and
/// profile 0 otherwise; with `PROFILE_CH_OFF` the manual `profile` is used.
pub fn active_profile(ch: &Channels, cfg: &Config) -> u8 {
    if cfg.profile_ch < 16 {
        if ch.ch[(cfg.profile_ch as usize) & 0x0F] > cfg.profile_th {
            1
        } else {
            0
        }
    } else if cfg.profile == 1 {
        1
    } else {
        0
    }
}

/// Map the active expo profile and channel values to the 6 HID axis targets
/// (clamp, center, deadband, calibration, invert, expo). The 1 kHz tick caches
/// this per channel frame and config epoch, because the mapping only changes
/// when a new CRSF frame arrives or the configuration changes.
pub fn axis_targets(ch: &Channels, cfg: &Config) -> [i16; 6] {
    let prof = active_profile(ch, cfg) as usize;
    let expo = &cfg.expo[prof.min(PROFILE_COUNT - 1)];
    [
        apply_expo(
            map_axis_cfg(ch.ch[cfg.axes[0].ch], &cfg.axes[0], cfg.deadband),
            expo[0],
        ),
        apply_expo(
            map_axis_cfg(ch.ch[cfg.axes[1].ch], &cfg.axes[1], cfg.deadband),
            expo[1],
        ),
        apply_expo(
            map_axis_cfg(ch.ch[cfg.axes[2].ch], &cfg.axes[2], cfg.deadband),
            expo[2],
        ),
        apply_expo(
            map_axis_cfg(ch.ch[cfg.axes[3].ch], &cfg.axes[3], cfg.deadband),
            expo[3],
        ),
        apply_expo(
            map_axis_cfg(ch.ch[cfg.axes[4].ch], &cfg.axes[4], cfg.deadband),
            expo[4],
        ),
        apply_expo(
            map_axis_cfg(ch.ch[cfg.axes[5].ch], &cfg.axes[5], cfg.deadband),
            expo[5],
        ),
    ]
}

/// Button bitmask with hysteresis. `pressed` is the previous bitmask (0 when
/// stateless): with hysteresis `h`, a released button presses at
/// `raw > th + h` and a pressed button releases at `raw <= th - h`, so values
/// inside the band keep their state. `h = 0` is the upstream rule `raw > th`.
pub fn buttons_mask_hysteresis(ch: &Channels, cfg: &Config, pressed: u32) -> u32 {
    let mut buttons: u32 = 0;
    let h = cfg.button_hysteresis;
    if h == 0 {
        // Upstream single-threshold fast path (no state needed).
        for (i, b) in cfg.buttons.iter().enumerate() {
            if ch.ch[b.ch] > b.th {
                buttons |= 1 << i;
            }
        }
        return buttons;
    }
    for (i, b) in cfg.buttons.iter().enumerate() {
        let raw = ch.ch[b.ch];
        let was_pressed = pressed & (1 << i) != 0;
        let threshold = if was_pressed {
            b.th.saturating_sub(h)
        } else {
            b.th.saturating_add(h)
        };
        if raw > threshold {
            buttons |= 1 << i;
        }
    }
    buttons
}

fn encode_report(axes: [i16; 6], buttons: u32) -> [u8; 16] {
    let mut report = [0u8; 16];
    for (i, a) in axes.iter().enumerate() {
        report[i * 2..i * 2 + 2].copy_from_slice(&a.to_le_bytes());
    }
    report[12..16].copy_from_slice(&buttons.to_le_bytes());
    report
}

/// 16-byte HID report: 6 x i16 LE axes + u32 LE buttons (no smoothing, no
/// state). Hysteresis is evaluated from the released state, and failsafe
/// always uses [`FAILSAFE_AXES`] because "hold last output" needs the stateful
/// [`build_report_smoothed`] path.
pub fn build_report_cfg(ch: &Channels, cfg: &Config) -> [u8; 16] {
    if ch.is_active_with(cfg.failsafe_ms as u64) {
        encode_report(axis_targets(ch, cfg), buttons_mask_hysteresis(ch, cfg, 0))
    } else {
        encode_report(FAILSAFE_AXES, 0)
    }
}

/// Default-mapping wrapper (kept for tests and simple callers).
pub fn build_report(ch: &Channels) -> [u8; 16] {
    build_report_cfg(ch, &DEFAULT_CONFIG)
}

/// Persistent HID output state: PT1 filter state for the 6 axes (upstream
/// `_lastValues[16]`), the previous button bitmask for hysteresis, and whether
/// an active report has been emitted since boot / the last safe failsafe.
///
/// While smoothing is disabled the integer axes are tracked in `last_axes`
/// (`f32_valid = false`) instead of mirroring them into the f32 filter state,
/// so the default pure-integer path does no software-float work on the
/// FPU-less Cortex-M0+. Enabling smoothing lazily seeds `last` from the
/// current `last_axes`, preserving the "start from the current stick
/// position" behaviour. The cutoff-dependent `rc = 1/(2π·cutoff)` is cached
/// and only recomputed when the (clamped) cutoff changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Smoother {
    last: [f32; 6],
    last_axes: [i16; 6],
    last_buttons: u32,
    has_output: bool,
    f32_valid: bool,
    rc: f32,
    rc_cutoff: f32,
}

impl Default for Smoother {
    fn default() -> Self {
        Self::new()
    }
}

impl Smoother {
    /// Upstream starts with all zeros, so an enabled filter ramps in from 0.
    pub const fn new() -> Self {
        Self {
            last: [0.0; 6],
            last_axes: [0; 6],
            last_buttons: 0,
            has_output: false,
            f32_valid: false,
            rc: 0.0,
            rc_cutoff: 0.0,
        }
    }
}

/// 16-byte HID report with optional per-axis PT1 smoothing, hysteresis and
/// configurable failsafe.
///
/// `dt_s` is the time since the previous tick (1 kHz HID task -> ~0.001).
/// When smoothing is disabled the filter state tracks the mapped target, so
/// enabling it later starts from the current stick position. Buttons use
/// `cfg.button_hysteresis` across ticks.
///
/// While inactive (failsafe, older than `cfg.failsafe_ms`):
/// - `cfg.failsafe_hold == false`: the state is reset to `FAILSAFE_AXES` and
///   no buttons; on recovery the sticks glide out of the failsafe report the
///   host actually received.
/// - `cfg.failsafe_hold == true`: once an active report has been emitted, the
///   last axes and button bitmask are held unchanged (the filter state is kept,
///   so recovery continues from the held values without a jump). Before the
///   first active report the safe failsafe values are emitted.
///
/// Convenience wrapper that recomputes [`axis_targets`] on every call; callers
/// that cache the axis targets (the firmware's 1 kHz tick) use
/// [`build_report_smoothed_cached`] directly.
pub fn build_report_smoothed(
    ch: &Channels,
    cfg: &Config,
    smoother: &mut Smoother,
    dt_s: f32,
) -> [u8; 16] {
    let targets = axis_targets(ch, cfg);
    build_report_smoothed_cached(ch, cfg, &targets, smoother, dt_s)
}

/// Stateful report builder using precomputed axis `targets` (from
/// [`axis_targets`]). `targets` is ignored while the link is in failsafe.
/// Buttons' hysteresis and the PT1 filter state still advance every tick.
pub fn build_report_smoothed_cached(
    ch: &Channels,
    cfg: &Config,
    targets: &[i16; 6],
    smoother: &mut Smoother,
    dt_s: f32,
) -> [u8; 16] {
    if !ch.is_active_with(cfg.failsafe_ms as u64) {
        if cfg.failsafe_hold && smoother.has_output {
            let axes: [i16; 6] = if smoother.f32_valid {
                core::array::from_fn(|i| smoother.last[i].clamp(-32767.0, 32767.0) as i16)
            } else {
                smoother.last_axes
            };
            return encode_report(axes, smoother.last_buttons);
        }
        smoother.last = FAILSAFE_AXES.map(|v| v as f32);
        smoother.last_axes = FAILSAFE_AXES;
        smoother.f32_valid = true;
        smoother.last_buttons = 0;
        smoother.has_output = false;
        return encode_report(FAILSAFE_AXES, 0);
    }

    let mut axes = *targets;
    if cfg.smoothing {
        if !smoother.f32_valid {
            // Seed the filter from the integer state tracked while smoothing
            // was off (or from zero-initialised state at boot).
            for i in 0..6 {
                smoother.last[i] = smoother.last_axes[i] as f32;
            }
            smoother.f32_valid = true;
        }
        let mut cutoff = cfg.cutoff_hz;
        if !cutoff.is_finite() {
            cutoff = SMOOTHING_DEFAULT_CUTOFF_HZ;
        }
        cutoff = cutoff.clamp(CUTOFF_MIN_HZ, CUTOFF_MAX_HZ);
        if smoother.rc_cutoff != cutoff {
            smoother.rc_cutoff = cutoff;
            smoother.rc = 1.0 / (2.0 * core::f32::consts::PI * cutoff);
        }
        let rc = smoother.rc;
        // Same degenerate-dt guard as upstream (dt > 100 ms -> nominal 1 ms).
        let dt = if dt_s.is_finite() && dt_s > 0.0 && dt_s <= 0.1 {
            dt_s
        } else {
            0.001
        };
        let alpha = dt / (rc + dt);
        for i in 0..6 {
            let prev = smoother.last[i];
            let v = prev + alpha * (targets[i] as f32 - prev);
            smoother.last[i] = v;
            axes[i] = v.clamp(-32767.0, 32767.0) as i16;
        }
    } else {
        smoother.last_axes = *targets;
        smoother.f32_valid = false;
    }
    let buttons = buttons_mask_hysteresis(ch, cfg, smoother.last_buttons);
    smoother.last_buttons = buttons;
    smoother.has_output = true;
    encode_report(axes, buttons)
}

/// Cutoff rounded to tenths of a hertz for JSON output. Integer formatting
/// avoids pulling `core::fmt::float` into the firmware (large and slow on
/// Cortex-M0+); this cut the UF2 by ~30 KB.
pub fn cutoff_tenths(cutoff_hz: f32) -> u32 {
    if !cutoff_hz.is_finite() || cutoff_hz <= 0.0 {
        return 0;
    }
    (cutoff_hz * 10.0 + 0.5) as u32
}

/// CRSF uplink LinkStatistics snapshot (0x14), same fields the upstream
/// `printJsonStatus` reports. `rssi` is the positive magnitude from
/// `uplink_rssi_1`; JSON prints it as `-rssi` dBm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RfStats {
    pub rssi: u8,
    pub lq: u8,
    pub snr: i8,
    /// Milliseconds since the last LinkStatistics packet, `None` if never seen.
    pub age_ms: Option<u64>,
}

impl RfStats {
    /// Upstream treats RF stats as valid for 2 s after the last packet.
    pub fn is_valid(&self) -> bool {
        matches!(self.age_ms, Some(age) if age < 2000)
    }
}

/// Runtime metrics and derived values reported in `app get status`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    // Fork-specific device metrics (kept for existing clients/harness).
    pub hid_hz: u32,
    pub jitter_max_us: u32,
    pub missed_ticks: u32,
    // Upstream-compatible runtime metrics.
    pub uptime_ms: u32,
    pub passthrough: bool,
    pub packet_rate_hz: u32,
    pub rf: RfStats,
    pub loop0_hz: u32,
    pub loop1_hz: u32,
    pub process_avg_us: u32,
    pub process_p95_us: u32,
    pub process_max_us: u32,
    pub transport_overflow: u32,
    pub transport_max_buffered: u32,
    pub mem_free: u32,
}

/// Port of upstream `calculateLinkQuality` / `calculateLinkQualityFromLq`:
/// prefer fresh RF uplink LQ, otherwise derive quality from packet rate and
/// frame age. Returns 0..=100 (integer truncation like the C++ casts).
pub fn link_quality_pct(
    packet_rate_hz: u32,
    last_packet_age_ms: u32,
    active: bool,
    rf_lq_pct: u8,
    rf_age_ms: Option<u64>,
) -> u32 {
    if !active {
        return 0;
    }
    if let Some(age) = rf_age_ms {
        if age < 2000 {
            let quality = rf_lq_pct as f32 - age as f32 * 0.02;
            return quality.clamp(0.0, 100.0) as u32;
        }
    }
    let mut rate_score = packet_rate_hz as f32 / 2.5;
    if rate_score > 100.0 {
        rate_score = 100.0;
    }
    let quality = rate_score - last_packet_age_ms as f32 * 0.12;
    quality.clamp(0.0, 100.0) as u32
}

/// Status JSON matching the upstream companion app schema, plus the fork's
/// extra `packets` and `hid_*` metrics.
pub fn status_json(
    channels: &Channels,
    metrics: &Metrics,
    cfg: &Config,
    include_channels: bool,
) -> heapless::String<1408> {
    let mut s: heapless::String<1408> = heapless::String::new();
    let failsafe_ms = cfg.failsafe_ms as u64;
    let active = channels.is_active_with(failsafe_ms);
    let profile_active = active_profile(channels, cfg);
    // Upstream reports FAILSAFE_MS + 1 while inactive (never 999999); the
    // fork reports its configured timeout + 1.
    let inactive_age = cfg.failsafe_ms as u32 + 1;
    let last_age_ms: u32 = if active {
        channels
            .last_age_ms
            .unwrap_or(failsafe_ms + 1)
            .min(u32::MAX as u64) as u32
    } else {
        inactive_age
    };
    let rf_valid = metrics.rf.is_valid();
    let rf_age_reported = if rf_valid {
        metrics.rf.age_ms.unwrap_or(0)
    } else {
        0
    };
    let quality = link_quality_pct(
        metrics.packet_rate_hz,
        last_age_ms,
        active,
        metrics.rf.lq,
        metrics.rf.age_ms,
    );
    let tenths = cutoff_tenths(cfg.cutoff_hz);
    let _ = write!(
        s,
        "{{\"type\":\"status\",\"proto\":\"{}\",\"uptime_ms\":{},\"mode\":\"{}\",\"link_active\":{},\"packets\":{},\"packet_rate_hz\":{},\"last_packet_age_ms\":{},\"link_quality_pct\":{},\"rf_stats_valid\":{},\"rf_lq_pct\":{},\"rf_uplink_rssi_dbm\":-{},\"rf_uplink_snr_db\":{},\"rf_stats_age_ms\":{},\"smoothing\":{},\"cutoff_hz\":{}.{},\"deadband\":{},\"failsafe_ms\":{},\"failsafe_hold\":{},\"button_hysteresis\":{},\"profile\":{},\"profile_ch\":{},\"profile_th\":{},\"profile_active\":{},\"loop0_hz\":{},\"loop1_hz\":{},\"process_avg_us\":{},\"process_p95_us\":{},\"process_max_us\":{},\"transport_overflow\":{},\"transport_max_buffered\":{},\"mem_free\":{},\"hid_hz\":{},\"hid_jitter_max_us\":{},\"hid_missed_ticks\":{}",
        PROTO,
        metrics.uptime_ms,
        if metrics.passthrough { "passthrough" } else { "gamepad" },
        active,
        channels.packets,
        metrics.packet_rate_hz,
        last_age_ms,
        quality,
        rf_valid,
        metrics.rf.lq,
        metrics.rf.rssi,
        metrics.rf.snr,
        rf_age_reported,
        cfg.smoothing,
        tenths / 10,
        tenths % 10,
        cfg.deadband,
        cfg.failsafe_ms,
        cfg.failsafe_hold,
        cfg.button_hysteresis,
        cfg.profile,
        cfg.profile_ch,
        cfg.profile_th,
        profile_active,
        metrics.loop0_hz,
        metrics.loop1_hz,
        metrics.process_avg_us,
        metrics.process_p95_us,
        metrics.process_max_us,
        metrics.transport_overflow,
        metrics.transport_max_buffered,
        metrics.mem_free,
        metrics.hid_hz,
        metrics.jitter_max_us,
        metrics.missed_ticks
    );
    let _ = s.push(',');
    push_expo_json(&mut s, cfg);
    if include_channels {
        let _ = s.push_str(",\"channels\":[");
        for (i, v) in channels.ch.iter().enumerate() {
            if i > 0 {
                let _ = s.push(',');
            }
            let _ = write!(s, "{}", v);
        }
        let _ = s.push(']');
    }
    let _ = s.push('}');
    s
}

fn push_axes_json<const N: usize>(s: &mut heapless::String<N>, cfg: &Config) {
    let _ = s.push_str("\"axes\":[");
    for (i, a) in cfg.axes.iter().enumerate() {
        if i > 0 {
            let _ = s.push(',');
        }
        let _ = write!(
            s,
            "{{\"ch\":{},\"min\":{},\"max\":{},\"invert\":{}}}",
            a.ch, a.min, a.max, a.invert
        );
    }
    let _ = s.push(']');
}

fn push_buttons_json<const N: usize>(s: &mut heapless::String<N>, cfg: &Config) {
    let _ = s.push_str("\"buttons\":[");
    for (i, b) in cfg.buttons.iter().enumerate() {
        if i > 0 {
            let _ = s.push(',');
        }
        let _ = write!(s, "{{\"idx\":{},\"ch\":{},\"th\":{}}}", i, b.ch, b.th);
    }
    let _ = s.push(']');
}

pub fn map_json(cfg: &Config) -> heapless::String<1024> {
    let mut s: heapless::String<1024> = heapless::String::new();
    let _ = s.push_str("{\"type\":\"map\",");
    push_axes_json(&mut s, cfg);
    let _ = s.push(',');
    push_buttons_json(&mut s, cfg);
    let _ = s.push('}');
    s
}

fn push_expo_json<const N: usize>(s: &mut heapless::String<N>, cfg: &Config) {
    for (p, arr) in cfg.expo.iter().enumerate() {
        if p > 0 {
            let _ = s.push(',');
        }
        let _ = write!(s, "\"expo{}\":[", p);
        for (i, v) in arr.iter().enumerate() {
            if i > 0 {
                let _ = s.push(',');
            }
            let _ = write!(s, "{}", v);
        }
        let _ = s.push(']');
    }
}

pub fn config_json(cfg: &Config, seq: u32) -> heapless::String<1280> {
    let mut s: heapless::String<1280> = heapless::String::new();
    let _ = write!(
        s,
        "{{\"type\":\"config\",\"version\":{},\"seq\":{},\"deadband\":{},\"smoothing\":{},\"cutoff_hz\":{}.{},\"failsafe_ms\":{},\"failsafe_hold\":{},\"button_hysteresis\":{},\"profile\":{},\"profile_ch\":{},\"profile_th\":{},",
        CONFIG_VERSION,
        seq,
        cfg.deadband,
        cfg.smoothing,
        cutoff_tenths(cfg.cutoff_hz) / 10,
        cutoff_tenths(cfg.cutoff_hz) % 10,
        cfg.failsafe_ms,
        cfg.failsafe_hold,
        cfg.button_hysteresis,
        cfg.profile,
        cfg.profile_ch,
        cfg.profile_th
    );
    push_axes_json(&mut s, cfg);
    let _ = s.push(',');
    push_buttons_json(&mut s, cfg);
    let _ = s.push(',');
    push_expo_json(&mut s, cfg);
    let _ = s.push('}');
    s
}

/// Upstream `applyDefaultMapping()`: reset channel mapping, buttons and
/// thresholds to factory defaults while leaving axis calibration
/// (min/max/invert), deadband and smoothing untouched.
pub fn reset_mapping(cfg: &mut Config) {
    for (i, a) in cfg.axes.iter_mut().enumerate() {
        a.ch = i;
    }
    for (i, b) in cfg.buttons.iter_mut().enumerate() {
        b.ch = 6 + (i % 10);
        b.th = BUTTON_TH;
    }
}

fn skip_json_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && matches!(b[*i], b' ' | b'\t' | b'\r' | b'\n') {
        *i += 1;
    }
}

/// Error returned by [`parse_map_json`] for malformed or out-of-range maps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapJsonError;

fn parse_json_key<'a>(b: &'a [u8], i: &mut usize) -> Result<&'a str, MapJsonError> {
    skip_json_ws(b, i);
    if *i >= b.len() || b[*i] != b'"' {
        return Err(MapJsonError);
    }
    *i += 1;
    let start = *i;
    while *i < b.len() && b[*i] != b'"' {
        let c = b[*i];
        if !(c.is_ascii_graphic()) || c == b'\\' || *i - start >= 32 {
            return Err(MapJsonError);
        }
        *i += 1;
    }
    if *i >= b.len() {
        return Err(MapJsonError);
    }
    let key = core::str::from_utf8(&b[start..*i]).map_err(|_| MapJsonError)?;
    *i += 1;
    Ok(key)
}

fn parse_json_int(b: &[u8], i: &mut usize) -> Result<i64, MapJsonError> {
    skip_json_ws(b, i);
    let start = *i;
    if *i < b.len() && b[*i] == b'-' {
        *i += 1;
    }
    let digits = *i;
    while *i < b.len() && b[*i].is_ascii_digit() {
        *i += 1;
    }
    if *i == digits || *i - start > 10 {
        return Err(MapJsonError);
    }
    let text = core::str::from_utf8(&b[start..*i]).map_err(|_| MapJsonError)?;
    text.parse::<i64>().map_err(|_| MapJsonError)
}

fn apply_map_field(
    cfg: &mut Config,
    key: &str,
    value: i64,
    seen_a: &mut u8,
    seen_b: &mut u16,
) -> Result<(), MapJsonError> {
    let bytes = key.as_bytes();
    let mut split = 0usize;
    while split < bytes.len() && bytes[split].is_ascii_alphabetic() {
        split += 1;
    }
    if split == 0 || split == bytes.len() || !bytes[split..].iter().all(|c| c.is_ascii_digit()) {
        return Ok(()); // unknown key, like upstream's key-search parser
    }
    let idx: usize = key[split..].parse().map_err(|_| MapJsonError)?;
    let val = value;
    match &key[..split] {
        "a" if idx < 6 => {
            if !(0..=15).contains(&val) {
                return Err(MapJsonError);
            }
            cfg.axes[idx].ch = val as usize;
            *seen_a |= 1 << idx;
        }
        "b" if idx < 16 => {
            if !(0..=15).contains(&val) {
                return Err(MapJsonError);
            }
            cfg.buttons[idx].ch = val as usize;
            *seen_b |= 1 << idx;
        }
        "t" if idx < 16 => {
            if !(900..=1900).contains(&val) {
                return Err(MapJsonError);
            }
            cfg.buttons[idx].th = val as u16;
        }
        "min" if idx < 6 => {
            if !(0..=2047).contains(&val) {
                return Err(MapJsonError);
            }
            cfg.axes[idx].min = val as u16;
        }
        "max" if idx < 6 => {
            if !(0..=2047).contains(&val) {
                return Err(MapJsonError);
            }
            cfg.axes[idx].max = val as u16;
        }
        "inv" if idx < 6 => {
            cfg.axes[idx].invert = val != 0;
        }
        _ => {}
    }
    Ok(())
}

/// Parse the compact flat JSON accepted by upstream `app set map <json>`:
/// required `a0..a5` (axis channels) and `b0..b15` (button channels), optional
/// `t0..t15` (thresholds, default 1500), `min0..min5`/`max0..max5` (defaults
/// 172/1811) and `inv0..inv5` (default 0). Unknown keys are ignored.
/// Missing optional fields reset to upstream defaults, not the previous map.
/// `base` keeps deadband/smoothing/cutoff. Fork limits min/max to 0..=2047 and
/// requires min < max (the flash config validation rules).
pub fn parse_map_json(json: &str, base: &Config) -> Result<Config, MapJsonError> {
    let mut cfg = *base;
    for a in cfg.axes.iter_mut() {
        a.min = CRSF_MIN;
        a.max = CRSF_MAX;
        a.invert = false;
        a.ch = 0;
    }
    for b in cfg.buttons.iter_mut() {
        b.ch = 0;
        b.th = BUTTON_TH;
    }
    let b = json.as_bytes();
    let mut i = 0usize;
    skip_json_ws(b, &mut i);
    if i >= b.len() || b[i] != b'{' {
        return Err(MapJsonError);
    }
    i += 1;
    skip_json_ws(b, &mut i);
    let mut seen_a = 0u8;
    let mut seen_b = 0u16;
    if i < b.len() && b[i] == b'}' {
        i += 1;
    } else {
        loop {
            let key = parse_json_key(b, &mut i)?;
            skip_json_ws(b, &mut i);
            if i >= b.len() || b[i] != b':' {
                return Err(MapJsonError);
            }
            i += 1;
            let value = parse_json_int(b, &mut i)?;
            apply_map_field(&mut cfg, key, value, &mut seen_a, &mut seen_b)?;
            skip_json_ws(b, &mut i);
            if i >= b.len() {
                return Err(MapJsonError);
            }
            match b[i] {
                b',' => i += 1,
                b'}' => {
                    i += 1;
                    break;
                }
                _ => return Err(MapJsonError),
            }
        }
    }
    skip_json_ws(b, &mut i);
    if i != b.len() || seen_a != 0x3F || seen_b != 0xFFFF {
        return Err(MapJsonError);
    }
    for a in cfg.axes.iter() {
        if a.min >= a.max {
            return Err(MapJsonError);
        }
    }
    Ok(cfg)
}

/// Parse `serialpassthrough [baud]` or `serialpassthrough <port> <baud>`.
///
/// The last token is the baud rate (Betaflight CLI style, e.g.
/// `serialpassthrough 0 115200`); a bare command or a single `0` (port
/// placeholder) select the CRSF default of 420000.
pub fn parse_passthrough_baud(line: &str) -> Result<u32, &'static str> {
    let mut args = line.split_whitespace().skip(1);
    let first = args.next();
    let last = args.last();
    let baud = match (first, last) {
        (None, _) => PASSTHROUGH_DEFAULT_BAUD,
        (Some("0"), None) => PASSTHROUGH_DEFAULT_BAUD,
        (Some(tok), None) => tok.parse::<u32>().map_err(|_| "bad baud")?,
        (Some(_), Some(tok)) => tok.parse::<u32>().map_err(|_| "bad baud")?,
    };
    if !(1200..=4_000_000).contains(&baud) {
        return Err("bad baud");
    }
    Ok(baud)
}

// ---------------------------------------------------------------------------
// Flash config codec (pure bytes; the firmware owns the flash driver)
// ---------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Serialize config + sequence number into a fixed-size record.
pub fn encode_config(cfg: &Config, seq: u32) -> [u8; CONFIG_BYTES] {
    let mut out = [0u8; CONFIG_BYTES];
    out[0..4].copy_from_slice(&CONFIG_MAGIC.to_le_bytes());
    out[4..6].copy_from_slice(&CONFIG_VERSION.to_le_bytes());
    out[6..10].copy_from_slice(&seq.to_le_bytes());
    out[10..12].copy_from_slice(&cfg.deadband.to_le_bytes());
    let mut p = 12;
    for a in &cfg.axes {
        out[p] = (a.ch as u8 & 0x7F) | if a.invert { 0x80 } else { 0 };
        out[p + 1..p + 3].copy_from_slice(&a.min.to_le_bytes());
        out[p + 3..p + 5].copy_from_slice(&a.max.to_le_bytes());
        p += 5;
    }
    for b in &cfg.buttons {
        out[p] = b.ch as u8;
        out[p + 1..p + 3].copy_from_slice(&b.th.to_le_bytes());
        p += 3;
    }
    out[p] = cfg.smoothing as u8;
    out[p + 1..p + 5].copy_from_slice(&cfg.cutoff_hz.to_le_bytes());
    p += 5;
    out[p..p + 2].copy_from_slice(&cfg.failsafe_ms.to_le_bytes());
    out[p + 2..p + 4].copy_from_slice(&cfg.button_hysteresis.to_le_bytes());
    out[p + 4] = cfg.failsafe_hold as u8;
    out[p + 5] = cfg.profile;
    out[p + 6] = cfg.profile_ch;
    out[p + 7..p + 9].copy_from_slice(&cfg.profile_th.to_le_bytes());
    let mut q = p + 9;
    for arr in &cfg.expo {
        out[q..q + 6].copy_from_slice(arr);
        q += 6;
    }
    p += 21;
    let crc = crc32(&out[..p]);
    out[p..p + 4].copy_from_slice(&crc.to_le_bytes());
    out
}

/// Parse and validate a record (version 4, or version 3 / version 2 /
/// version 1 for migration). Version-1 records lack smoothing fields and
/// decode with defaults (`smoothing = false`, `cutoff_hz = 50.0`); version-2
/// records decode with defaults for the version-3 fields (`failsafe_ms = 500`,
/// `failsafe_hold = false`, `button_hysteresis = 0`); version-3 records decode
/// with defaults for the version-4 expo/profile fields (`profile = 0`,
/// `profile_ch = 16`, `profile_th = 1500`, `expo = [[0; 6]; 2]`).
pub fn decode_config(data: &[u8]) -> Option<(Config, u32)> {
    if data.len() < CONFIG_V1_BYTES {
        return None;
    }
    let magic = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    if magic != CONFIG_MAGIC {
        return None;
    }
    let version = u16::from_le_bytes([data[4], data[5]]);
    // 0 = v1, 1 = v2 (+ smoothing block), 2 = v3 (+ failsafe/hysteresis),
    // 3 = v4 (+ expo profiles).
    let layout = match version {
        1 => 0u8,
        2 => {
            if data.len() < CONFIG_V2_BYTES {
                return None;
            }
            1
        }
        3 => {
            if data.len() < CONFIG_V3_BYTES {
                return None;
            }
            2
        }
        4 => {
            if data.len() < CONFIG_BYTES {
                return None;
            }
            3
        }
        _ => return None,
    };
    let seq = u32::from_le_bytes([data[6], data[7], data[8], data[9]]);
    let deadband = u16::from_le_bytes([data[10], data[11]]);
    if deadband > 1000 {
        return None;
    }

    let mut cfg = DEFAULT_CONFIG;
    cfg.deadband = deadband;
    let mut p = 12;
    for a in cfg.axes.iter_mut() {
        let ch_byte = data[p];
        let ch = (ch_byte & 0x7F) as usize;
        let min = u16::from_le_bytes([data[p + 1], data[p + 2]]);
        let max = u16::from_le_bytes([data[p + 3], data[p + 4]]);
        if ch >= 16 || min >= max || max > 2047 {
            return None;
        }
        *a = AxisCfg {
            ch,
            min,
            max,
            invert: ch_byte & 0x80 != 0,
        };
        p += 5;
    }

    for b in cfg.buttons.iter_mut() {
        let ch = data[p] as usize;
        let th = u16::from_le_bytes([data[p + 1], data[p + 2]]);
        if ch >= 16 || th > 2047 {
            return None;
        }
        *b = ButtonCfg { ch, th };
        p += 3;
    }

    if layout >= 1 {
        if data[p] > 1 {
            return None;
        }
        cfg.smoothing = data[p] != 0;
        let cutoff = f32::from_le_bytes([data[p + 1], data[p + 2], data[p + 3], data[p + 4]]);
        if !cutoff.is_finite() || !(CUTOFF_MIN_HZ..=CUTOFF_MAX_HZ).contains(&cutoff) {
            return None;
        }
        cfg.cutoff_hz = cutoff;
        p += 5;
    }

    if layout >= 2 {
        let failsafe_ms = u16::from_le_bytes([data[p], data[p + 1]]);
        let hysteresis = u16::from_le_bytes([data[p + 2], data[p + 3]]);
        let hold = data[p + 4];
        if !(FAILSAFE_MS_MIN..=FAILSAFE_MS_MAX).contains(&failsafe_ms)
            || hysteresis > BUTTON_HYSTERESIS_MAX
            || hold > 1
        {
            return None;
        }
        cfg.failsafe_ms = failsafe_ms;
        cfg.button_hysteresis = hysteresis;
        cfg.failsafe_hold = hold != 0;
        p += 5;
    }

    if layout >= 3 {
        let profile = data[p];
        let profile_ch = data[p + 1];
        let profile_th = u16::from_le_bytes([data[p + 2], data[p + 3]]);
        if profile >= PROFILE_COUNT as u8 || profile_ch > PROFILE_CH_OFF || profile_th > 2047 {
            return None;
        }
        cfg.profile = profile;
        cfg.profile_ch = profile_ch;
        cfg.profile_th = profile_th;
        for (pi, arr) in cfg.expo.iter_mut().enumerate() {
            let start = p + 4 + pi * 6;
            for (ai, slot) in arr.iter_mut().enumerate() {
                let e = data[start + ai];
                if e > EXPO_MAX {
                    return None;
                }
                *slot = e;
            }
        }
        p += 4 + 12;
    }

    let expected = u32::from_le_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]);
    if crc32(&data[..p]) != expected {
        return None;
    }
    Some((cfg, seq))
}

// ---------------------------------------------------------------------------
// Append-only config log (two 4 KiB sectors, 32 record slots each)
// ---------------------------------------------------------------------------
//
// Writing a config record used to erase a 4 KiB flash sector every save. On
// the RP2040 a sector erase takes ~20 ms and blocks the core with interrupts
// disabled, stalling the 1 kHz HID tick. Instead, each sector is treated as a
// log of 32 fixed-size slots: a normal save only programs the next erased slot
// (page program, ~1 ms); the *other* sector is erased only when the active
// sector is full (once per 32 saves), while the newest record stays intact in
// the active sector. Power loss during a program only tears the slot being
// written, which fails its CRC and is skipped on the next boot.

/// Size of one record slot in the config log (bytes).
pub const CONFIG_SLOT_SIZE: usize = 128;
/// Record slots in one 4 KiB config sector.
pub const CONFIG_SLOTS_PER_SECTOR: usize = 32;
const _: () = assert!(CONFIG_SLOTS_PER_SECTOR * CONFIG_SLOT_SIZE == 4096);

/// Result of inspecting one config-log slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConfigSlotScan {
    /// Every byte is 0xFF: the slot was never programmed since the last erase
    /// and can be appended to without erasing.
    pub erased: bool,
    /// Decoded record (v1 migrated to v2, CRC verified) if the slot is valid.
    pub record: Option<(Config, u32)>,
}

/// Inspect one [`CONFIG_SLOT_SIZE`]-byte config-log slot. Accepts both the v2
/// (99-byte) and legacy v1 (94-byte) encodings; trailing slot bytes are
/// ignored, which keeps records written by the old single-record layout at
/// offset 0 of a sector readable.
pub fn scan_config_slot(slot: &[u8]) -> ConfigSlotScan {
    let erased = slot.iter().all(|&b| b == 0xFF);
    let record = if erased { None } else { decode_config(slot) };
    ConfigSlotScan { erased, record }
}

/// Where the next record goes, derived from scanning both log sectors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConfigLogPlan {
    /// Newest valid record, or `DEFAULT_CONFIG` when `has_record` is false.
    pub config: Config,
    /// Sequence number of the newest valid record (0 when none).
    pub seq: u32,
    pub has_record: bool,
    /// Target sector for the next record: 0 = first (A), 1 = second (B).
    pub write_sector: u8,
    /// Target slot within the sector (`0..CONFIG_SLOTS_PER_SECTOR`).
    pub write_slot: usize,
    /// The target sector must be erased before programming the new record.
    pub erase_before_write: bool,
}

/// Incremental scanner/planner for the two-sector append-only config log.
///
/// Feed every slot of both sectors with [`observe`](Self::observe), then call
/// [`finish`](Self::finish).
#[derive(Clone, Copy, Debug)]
pub struct ConfigLogPlanner {
    has_record: bool,
    config: Config,
    seq: u32,
    active_sector: u8,
    /// One past the highest non-erased slot seen in each sector.
    next_slot: [usize; 2],
    /// No non-erased slot has been seen in the sector (it is all 0xFF).
    all_erased: [bool; 2],
}

impl ConfigLogPlanner {
    pub const fn new() -> Self {
        Self {
            has_record: false,
            config: DEFAULT_CONFIG,
            seq: 0,
            active_sector: 0,
            next_slot: [0, 0],
            all_erased: [true, true],
        }
    }

    /// Inspect `slot` (bytes of length [`CONFIG_SLOT_SIZE`]) of `sector`
    /// (0 = A, 1 = B). Slots may be fed in any order.
    pub fn observe(&mut self, sector: u8, slot: usize, bytes: &[u8]) {
        let s = (sector & 1) as usize;
        let info = scan_config_slot(bytes);
        if !info.erased {
            self.all_erased[s] = false;
            if slot + 1 > self.next_slot[s] {
                self.next_slot[s] = slot + 1;
            }
        }
        if let Some((cfg, seq)) = info.record {
            // Newest record wins; on a tie the later-fed slot wins.
            if !self.has_record || seq >= self.seq {
                self.has_record = true;
                self.config = cfg;
                self.seq = seq;
                self.active_sector = s as u8;
            }
        }
    }

    /// Choose the sector/slot for the next append.
    pub fn finish(self) -> ConfigLogPlan {
        const FULL: usize = CONFIG_SLOTS_PER_SECTOR;
        if self.has_record {
            let active = self.active_sector as usize;
            let next = self.next_slot[active];
            if next < FULL {
                return ConfigLogPlan {
                    config: self.config,
                    seq: self.seq,
                    has_record: true,
                    write_sector: self.active_sector,
                    write_slot: next,
                    erase_before_write: false,
                };
            }
            // Active sector full: reuse the other sector. Its records are all
            // older than the newest record, which stays intact in the active
            // sector while the other sector is erased.
            let other = active ^ 1;
            ConfigLogPlan {
                config: self.config,
                seq: self.seq,
                has_record: true,
                write_sector: other as u8,
                write_slot: 0,
                erase_before_write: !self.all_erased[other],
            }
        } else {
            // No valid record (fresh flash or only torn writes): append after
            // any garbage first, preferring sector A.
            for (s, &next) in self.next_slot.iter().enumerate() {
                if next < FULL {
                    return ConfigLogPlan {
                        config: DEFAULT_CONFIG,
                        seq: 0,
                        has_record: false,
                        write_sector: s as u8,
                        write_slot: next,
                        erase_before_write: false,
                    };
                }
            }
            ConfigLogPlan {
                config: DEFAULT_CONFIG,
                seq: 0,
                has_record: false,
                write_sector: 0,
                write_slot: 0,
                erase_before_write: true,
            }
        }
    }
}

impl Default for ConfigLogPlanner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(ch: [u16; 16]) -> Channels {
        Channels {
            ch,
            last_age_ms: Some(10),
            packets: 1,
        }
    }

    fn axes_of(r: [u8; 16]) -> [i16; 6] {
        core::array::from_fn(|i| i16::from_le_bytes([r[i * 2], r[i * 2 + 1]]))
    }

    fn buttons_of(r: [u8; 16]) -> u32 {
        u32::from_le_bytes([r[12], r[13], r[14], r[15]])
    }

    #[test]
    fn center_is_zero() {
        // C++ computes center as (min + max) / 2 = 991 (integer division).
        assert_eq!(map_axis(CRSF_CENTER, &AXES[0]), 0);
        assert_eq!(map_axis(991 + 3, &AXES[0]), 0); // inside deadband (< 4)
        assert_eq!(map_axis(991 + 4, &AXES[0]), 159); // deadband edge, same as C++
    }

    #[test]
    fn full_deflection_is_full_scale() {
        assert_eq!(map_axis(CRSF_MAX, &AXES[0]), 32767);
        assert_eq!(map_axis(CRSF_MIN, &AXES[0]), -32767);
    }

    #[test]
    fn clamping_beyond_range() {
        assert_eq!(map_axis(0, &AXES[0]), -32767);
        assert_eq!(map_axis(3000, &AXES[0]), 32767);
    }

    #[test]
    fn invert_flips_axis() {
        let mut cfg = AXES[0];
        cfg.invert = true;
        assert_eq!(map_axis(CRSF_MAX, &cfg), -32767);
        assert_eq!(map_axis(CRSF_MIN, &cfg), 32767);
    }

    #[test]
    fn failsafe_report_zeros_sticks_and_centers() {
        let ch = Channels::new();
        assert!(!ch.is_active());
        let r = build_report(&ch);
        let axes: [i16; 6] = core::array::from_fn(|i| i16::from_le_bytes([r[i * 2], r[i * 2 + 1]]));
        assert_eq!(axes, [0, 0, -32767, 0, 0, 0]);
        assert_eq!(&r[12..16], &0u32.to_le_bytes());
    }

    #[test]
    fn stale_link_triggers_failsafe() {
        let mut ch = active([1500; 16]);
        ch.last_age_ms = Some(FAILSAFE_MS + 1);
        assert!(!ch.is_active());
        assert_eq!(&build_report(&ch)[12..16], &0u32.to_le_bytes());
    }

    #[test]
    fn at_threshold_is_not_failsafe() {
        let mut ch = active([1500; 16]);
        ch.last_age_ms = Some(FAILSAFE_MS);
        assert!(ch.is_active());
    }

    #[test]
    fn buttons_follow_threshold() {
        let mut raw = [CRSF_CENTER; 16];
        raw[6] = 1501; // button 0 (CH7) + button 10 (CH7 again)
        raw[15] = 1500; // exactly threshold -> not pressed
        let r = build_report(&active(raw));
        let buttons = u32::from_le_bytes([r[12], r[13], r[14], r[15]]);
        assert_eq!(buttons, (1 << 0) | (1 << 10));
    }

    #[test]
    fn status_json_shape() {
        let mut ch = active([1000; 16]);
        ch.packets = 42;
        let m = Metrics {
            hid_hz: 1000,
            jitter_max_us: 120,
            missed_ticks: 0,
            uptime_ms: 1234,
            ..Default::default()
        };
        let mut cfg = DEFAULT_CONFIG;
        cfg.smoothing = true;
        cfg.cutoff_hz = 45.5;
        let s = status_json(&ch, &m, &cfg, false);
        assert!(s.contains("\"type\":\"status\""));
        assert!(s.contains("\"link_active\":true"));
        assert!(s.contains("\"packets\":42"));
        assert!(s.contains("\"deadband\":4"));
        assert!(s.contains("\"smoothing\":true"));
        assert!(s.contains("\"cutoff_hz\":45.5"));
        assert!(!s.contains("channels"));
        // Upstream fields and fork metrics must all be present.
        for key in [
            "\"proto\":\"0.2.0-fork\"",
            "\"uptime_ms\":1234",
            "\"mode\":\"gamepad\"",
            "\"packet_rate_hz\":",
            "\"last_packet_age_ms\":",
            "\"link_quality_pct\":",
            "\"rf_stats_valid\":false",
            "\"rf_lq_pct\":0",
            "\"rf_uplink_rssi_dbm\":-0",
            "\"rf_uplink_snr_db\":0",
            "\"rf_stats_age_ms\":0",
            "\"deadband\":4",
            "\"loop0_hz\":",
            "\"loop1_hz\":",
            "\"process_avg_us\":",
            "\"process_p95_us\":",
            "\"process_max_us\":",
            "\"transport_overflow\":",
            "\"transport_max_buffered\":",
            "\"mem_free\":",
            "\"hid_hz\":1000",
            "\"hid_jitter_max_us\":120",
            "\"hid_missed_ticks\":0",
            "\"failsafe_ms\":500",
            "\"failsafe_hold\":false",
            "\"button_hysteresis\":0",
            "\"profile\":0",
            "\"profile_ch\":16",
            "\"profile_th\":1500",
            "\"profile_active\":0",
            "\"expo0\":[0,0,0,0,0,0]",
            "\"expo1\":[0,0,0,0,0,0]",
        ] {
            assert!(s.contains(key), "status missing {key}: {s}");
        }
        let s = status_json(&ch, &m, &DEFAULT_CONFIG, true);
        assert!(s.contains("\"channels\":[1000"));
        assert!(s.ends_with("]}"));
        // The full reply with channels and worst-case values must fit the buffer.
        let mut full = Channels::new();
        full.ch = [2047; 16];
        full.last_age_ms = Some(1);
        full.packets = u32::MAX;
        let m2 = Metrics {
            hid_hz: u32::MAX,
            jitter_max_us: u32::MAX,
            missed_ticks: u32::MAX,
            uptime_ms: u32::MAX,
            packet_rate_hz: u32::MAX,
            rf: RfStats {
                rssi: 120,
                lq: 100,
                snr: -120,
                age_ms: Some(1999),
            },
            loop0_hz: u32::MAX,
            loop1_hz: u32::MAX,
            process_avg_us: u32::MAX,
            process_p95_us: u32::MAX,
            process_max_us: u32::MAX,
            transport_overflow: u32::MAX,
            transport_max_buffered: u32::MAX,
            mem_free: u32::MAX,
            ..Default::default()
        };
        let mut worst = DEFAULT_CONFIG;
        worst.smoothing = true;
        worst.cutoff_hz = 1000.0;
        worst.deadband = 1000;
        worst.failsafe_ms = 5000;
        worst.failsafe_hold = true;
        worst.button_hysteresis = 500;
        worst.profile = 1;
        worst.profile_ch = 15;
        worst.profile_th = 2047;
        worst.expo = [[100; 6]; 2];
        let s = status_json(&full, &m2, &worst, true);
        assert!(s.ends_with("]}"));
        assert!(
            s.len() < s.capacity(),
            "status len {} >= {}",
            s.len(),
            s.capacity()
        );
    }

    #[test]
    fn cplusplus_center_asymmetry_parity() {
        // center = (172+1811)/2 = 991; positive span 820, negative span 819.
        assert_eq!(map_axis(995, &AXES[0]), 159);
        assert_eq!(map_axis(987, &AXES[0]), -160);
        assert_eq!(map_axis(1401, &AXES[0]), 16383);
        assert_eq!(map_axis(581, &AXES[0]), -16403);
    }

    #[test]
    fn map_json_is_not_truncated() {
        let s = map_json(&DEFAULT_CONFIG);
        assert!(s.starts_with("{\"type\":\"map\",\"axes\":["));
        assert!(s.contains("{\"idx\":15,\"ch\":11,\"th\":1500}"));
        assert!(s.ends_with("}]}"));
    }

    #[test]
    fn config_json_is_not_truncated() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.smoothing = true;
        cfg.cutoff_hz = 45.0;
        cfg.failsafe_ms = 750;
        cfg.failsafe_hold = true;
        cfg.button_hysteresis = 30;
        cfg.profile = 1;
        cfg.profile_ch = 7;
        cfg.profile_th = 1650;
        cfg.expo = [[10, 20, 30, 40, 50, 60], [0, 0, 0, 0, 0, 100]];
        let s = config_json(&cfg, 7);
        assert!(s.starts_with("{\"type\":\"config\",\"version\":4"));
        assert!(s.contains("\"seq\":7"));
        assert!(s.contains("\"smoothing\":true"));
        assert!(s.contains("\"cutoff_hz\":45.0"));
        assert!(s.contains("\"failsafe_ms\":750,\"failsafe_hold\":true,\"button_hysteresis\":30"));
        assert!(s.contains("\"profile\":1,\"profile_ch\":7,\"profile_th\":1650"));
        assert!(s.contains("\"idx\":15"));
        assert!(s.contains("\"expo0\":[10,20,30,40,50,60],\"expo1\":[0,0,0,0,0,100]"));
        assert!(s.ends_with("]}"));

        // Worst-case values (every field at its widest) must still fit.
        let mut worst = cfg;
        for a in worst.axes.iter_mut() {
            a.ch = 15;
            a.min = 2047;
            a.max = 2047;
            a.invert = true;
        }
        for b in worst.buttons.iter_mut() {
            b.ch = 15;
            b.th = 2047;
        }
        worst.deadband = 1000;
        worst.cutoff_hz = 1000.0;
        worst.failsafe_ms = 5000;
        worst.button_hysteresis = 500;
        worst.profile_ch = 15;
        worst.profile_th = 2047;
        worst.expo = [[100; 6]; 2];
        let s = config_json(&worst, u32::MAX);
        assert!(s.ends_with("]}"));
        assert!(
            s.len() < s.capacity(),
            "config len {} >= {}",
            s.len(),
            s.capacity()
        );
    }

    #[test]
    fn cutoff_json_rounds_to_tenths() {
        let mut cfg = DEFAULT_CONFIG;
        let ch = active([CRSF_CENTER; 16]);
        let m = Metrics {
            hid_hz: 1000,
            jitter_max_us: 0,
            missed_ticks: 0,
            ..Default::default()
        };
        for (hz, text) in [
            (0.1f32, "0.1"),
            (0.15, "0.2"),
            (33.3, "33.3"),
            (1000.0, "1000.0"),
        ] {
            cfg.cutoff_hz = hz;
            let mut want_cfg: heapless::String<32> = heapless::String::new();
            let _ = write!(want_cfg, "\"cutoff_hz\":{text},");
            assert!(config_json(&cfg, 0).contains(want_cfg.as_str()), "{hz}");
            let mut want_st: heapless::String<32> = heapless::String::new();
            let _ = write!(want_st, "\"cutoff_hz\":{text},");
            assert!(
                status_json(&ch, &m, &cfg, false).contains(want_st.as_str()),
                "{hz}"
            );
        }
    }

    #[test]
    fn config_roundtrip() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.axes[0].max = 1500;
        cfg.axes[0].invert = true;
        cfg.axes[5].ch = 9;
        cfg.buttons[0] = ButtonCfg { ch: 9, th: 1600 };
        cfg.deadband = 10;
        cfg.smoothing = true;
        cfg.cutoff_hz = 33.3;
        cfg.failsafe_ms = 1500;
        cfg.failsafe_hold = true;
        cfg.button_hysteresis = 25;
        cfg.profile = 1;
        cfg.profile_ch = 6;
        cfg.profile_th = 1600;
        cfg.expo = [[0, 10, 20, 0, 0, 100], [5, 0, 0, 35, 0, 0]];
        let bytes = encode_config(&cfg, 1234);
        assert_eq!(bytes.len(), CONFIG_BYTES);
        assert_eq!(&bytes[4..6], &4u16.to_le_bytes());
        let (back, seq) = decode_config(&bytes).expect("decode");
        assert_eq!(seq, 1234);
        assert_eq!(back, cfg);
    }

    #[test]
    fn config_v1_migrates_with_smoothing_defaults() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.axes[0].max = 1500;
        cfg.deadband = 10;
        let v4 = encode_config(&cfg, 77);
        // Version-1 layout: identical header/axes/buttons (first 90 bytes),
        // version=1 and CRC over the first 90 bytes.
        let mut v1 = [0u8; CONFIG_V1_BYTES];
        v1[..90].copy_from_slice(&v4[..90]);
        v1[4..6].copy_from_slice(&1u16.to_le_bytes());
        let crc = crc32(&v1[..90]);
        v1[90..94].copy_from_slice(&crc.to_le_bytes());
        let (back, seq) = decode_config(&v1).expect("v1 must migrate");
        assert_eq!(seq, 77);
        assert_eq!(back.axes[0].max, 1500);
        assert_eq!(back.deadband, 10);
        assert!(!back.smoothing);
        assert_eq!(back.cutoff_hz, 50.0);
        assert_eq!(back.failsafe_ms, 500);
        assert!(!back.failsafe_hold);
        assert_eq!(back.button_hysteresis, 0);
        assert_eq!(back.profile, 0);
        assert_eq!(back.profile_ch, PROFILE_CH_OFF);
        assert_eq!(back.profile_th, 1500);
        assert_eq!(back.expo, [[0; 6]; 2]);
    }

    #[test]
    fn config_v2_migrates_with_failsafe_and_hysteresis_defaults() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.axes[1].max = 1600;
        cfg.deadband = 7;
        cfg.smoothing = true;
        cfg.cutoff_hz = 42.0;
        let v4 = encode_config(&cfg, 88);
        // Version-2 layout: header/axes/buttons + smoothing + cutoff (95 bytes)
        // + CRC over those 95 bytes (99 bytes total), no v3/v4 fields.
        let mut v2 = [0u8; CONFIG_V2_BYTES];
        v2[..95].copy_from_slice(&v4[..95]);
        v2[4..6].copy_from_slice(&2u16.to_le_bytes());
        let crc = crc32(&v2[..95]);
        v2[95..99].copy_from_slice(&crc.to_le_bytes());
        let (back, seq) = decode_config(&v2).expect("v2 must migrate");
        assert_eq!(seq, 88);
        assert_eq!(back.axes[1].max, 1600);
        assert_eq!(back.deadband, 7);
        assert!(back.smoothing);
        assert_eq!(back.cutoff_hz, 42.0);
        assert_eq!(back.failsafe_ms, 500);
        assert!(!back.failsafe_hold);
        assert_eq!(back.button_hysteresis, 0);
        assert_eq!(back.profile, 0);
        assert_eq!(back.profile_ch, PROFILE_CH_OFF);
        assert_eq!(back.profile_th, 1500);
        assert_eq!(back.expo, [[0; 6]; 2]);
    }

    #[test]
    fn config_v3_migrates_with_expo_profile_defaults() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.axes[2].max = 1700;
        cfg.failsafe_ms = 1500;
        cfg.failsafe_hold = true;
        cfg.button_hysteresis = 25;
        let v4 = encode_config(&cfg, 99);
        // Version-3 layout: header/axes/buttons + smoothing + cutoff + failsafe
        // fields (100 bytes) + CRC over those 100 bytes (104 bytes total).
        let mut v3 = [0u8; CONFIG_V3_BYTES];
        v3[..100].copy_from_slice(&v4[..100]);
        v3[4..6].copy_from_slice(&3u16.to_le_bytes());
        let crc = crc32(&v3[..100]);
        v3[100..104].copy_from_slice(&crc.to_le_bytes());
        let (back, seq) = decode_config(&v3).expect("v3 must migrate");
        assert_eq!(seq, 99);
        assert_eq!(back.axes[2].max, 1700);
        assert_eq!(back.failsafe_ms, 1500);
        assert!(back.failsafe_hold);
        assert_eq!(back.button_hysteresis, 25);
        assert_eq!(back.profile, 0);
        assert_eq!(back.profile_ch, PROFILE_CH_OFF);
        assert_eq!(back.profile_th, 1500);
        assert_eq!(back.expo, [[0; 6]; 2]);
    }

    #[test]
    fn config_rejects_corruption() {
        let bytes = encode_config(&DEFAULT_CONFIG, 1);
        for i in 0..CONFIG_BYTES {
            let mut bad = bytes;
            bad[i] ^= 0x01;
            assert!(
                decode_config(&bad).is_none(),
                "byte {i} corruption accepted"
            );
        }
        assert!(decode_config(&bytes[..CONFIG_BYTES - 1]).is_none());
        let mut bad = bytes;
        bad[0] ^= 0xFF;
        assert!(decode_config(&bad).is_none());
        let mut bad = bytes;
        bad[4] ^= 0x02; // version
        assert!(decode_config(&bad).is_none());
    }

    #[test]
    fn config_rejects_invalid_v3_fields_even_with_valid_crc() {
        let fix_crc = |mut b: [u8; CONFIG_BYTES]| {
            let crc = crc32(&b[..116]);
            b[116..120].copy_from_slice(&crc.to_le_bytes());
            b
        };
        let base = encode_config(&DEFAULT_CONFIG, 5);
        // smoothing flag at [90] must be 0 or 1
        let mut bad = base;
        bad[90] = 2;
        assert!(decode_config(&fix_crc(bad)).is_none());
        // cutoff at [91..95] must be finite and within range
        for cutoff in [f32::NAN, f32::INFINITY, 0.0, 0.05, 1000.5] {
            let mut bad = base;
            bad[91..95].copy_from_slice(&cutoff.to_le_bytes());
            assert!(
                decode_config(&fix_crc(bad)).is_none(),
                "cutoff {cutoff} accepted"
            );
        }
        // failsafe_ms at [95..97] must be within 100..=5000
        for ms in [0u16, 99, 5001, u16::MAX] {
            let mut bad = base;
            bad[95..97].copy_from_slice(&ms.to_le_bytes());
            assert!(
                decode_config(&fix_crc(bad)).is_none(),
                "failsafe_ms {ms} accepted"
            );
        }
        for ms in [FAILSAFE_MS_MIN, 500, FAILSAFE_MS_MAX] {
            let mut good = base;
            good[95..97].copy_from_slice(&ms.to_le_bytes());
            let (cfg, _) = decode_config(&fix_crc(good)).expect("in-range failsafe_ms");
            assert_eq!(cfg.failsafe_ms, ms);
        }
        // button_hysteresis at [97..99] must be 0..=BUTTON_HYSTERESIS_MAX
        for h in [BUTTON_HYSTERESIS_MAX + 1, u16::MAX] {
            let mut bad = base;
            bad[97..99].copy_from_slice(&h.to_le_bytes());
            assert!(
                decode_config(&fix_crc(bad)).is_none(),
                "hysteresis {h} accepted"
            );
        }
        // failsafe_hold at [99] must be 0 or 1
        let mut bad = base;
        bad[99] = 2;
        assert!(decode_config(&fix_crc(bad)).is_none());
        // profile at [100] must be 0 or 1; profile_ch at [101] 0..=16
        let mut bad = base;
        bad[100] = 2;
        assert!(decode_config(&fix_crc(bad)).is_none());
        for ch in [PROFILE_CH_OFF + 1, 255] {
            let mut bad = base;
            bad[101] = ch;
            assert!(decode_config(&fix_crc(bad)).is_none());
        }
        for ch in [0u8, 15, PROFILE_CH_OFF] {
            let mut good = base;
            good[101] = ch;
            let (cfg, _) = decode_config(&fix_crc(good)).expect("in-range profile_ch");
            assert_eq!(cfg.profile_ch, ch);
        }
        // profile_th at [102..104] must be within 0..=2047
        for th in [2048u16, u16::MAX] {
            let mut bad = base;
            bad[102..104].copy_from_slice(&th.to_le_bytes());
            assert!(decode_config(&fix_crc(bad)).is_none());
        }
        // expo bytes at [104..116] must be 0..=100
        for off in 104..116usize {
            let mut bad = base;
            bad[off] = 101;
            assert!(
                decode_config(&fix_crc(bad)).is_none(),
                "expo byte {off} = 101 accepted"
            );
        }
        // A v4 record truncated to the old 104-byte size must fail.
        let full = encode_config(&DEFAULT_CONFIG, 1);
        assert!(decode_config(&full[..CONFIG_V3_BYTES]).is_none());
    }

    #[test]
    fn expo_curve_is_linear_at_zero_and_cubic_at_full_scale() {
        for v in [
            -32767i16, -20000, -16383, -4096, -159, -1, 0, 1, 159, 4096, 16383, 20000, 32767,
        ] {
            assert_eq!(apply_expo(v, 0), v, "expo 0 must be the exact identity");
            // Odd curve: sign symmetry around centre.
            assert_eq!(
                apply_expo(-v, 75) as i32,
                -(apply_expo(v, 75) as i32),
                "expo must be odd at v={v}"
            );
            assert_eq!(
                apply_expo(v, 255),
                apply_expo(v, 100),
                "values clamp to 100%"
            );
        }
        // Endpoints stay at full scale; centre stays at zero.
        assert_eq!(apply_expo(32767, 100), 32767);
        assert_eq!(apply_expo(-32767, 100), -32767);
        assert_eq!(apply_expo(0, 100), 0);
        // 100% is a pure cubic: ~0.5 -> 0.125 of full scale (4096).
        assert!((apply_expo(16383, 100) as i32 - 4096).abs() <= 1);
        // 50% is a blend: 0.5 * 0.5 + 0.5 * 0.125 = 0.3125 -> 10240.
        assert!((apply_expo(16383, 50) as i32 - 10240).abs() <= 1);
        // Positive expo softens the centre and is monotonic.
        let mut prev = -32768i32;
        for raw in (-32767..=32767i32).step_by(257) {
            let v = raw.clamp(-32767, 32767) as i16;
            let y = apply_expo(v, 60) as i32;
            assert!(y >= prev, "expo curve must be monotonic at {v}");
            prev = y;
            assert!(y.abs() <= 32767);
        }
        for v in [159i16, 4096, 16383] {
            assert!(apply_expo(v, 60) < v, "expo must soften {v}");
        }
        assert_eq!(apply_expo(-16383, 100), -apply_expo(16383, 100));
    }

    #[test]
    fn profile_selection_manual_and_channel_switch() {
        let mut raw = [CRSF_CENTER; 16];
        raw[0] = 1401; // mapped to axis X = 16383 (~50%): linear 16383, cubic ~4096
        raw[6] = 1000;
        let mut cfg = DEFAULT_CONFIG;
        cfg.expo[0][0] = 0;
        cfg.expo[1][0] = 100;
        // Manual mode (profile_ch == PROFILE_CH_OFF).
        assert_eq!(cfg.profile_ch, PROFILE_CH_OFF);
        assert_eq!(active_profile(&active(raw), &cfg), 0);
        cfg.profile = 1;
        assert_eq!(active_profile(&active(raw), &cfg), 1);
        let linear_x = apply_expo(16383, 0);
        let cubic_x = apply_expo(16383, 100);
        assert_eq!(axes_of(build_report_cfg(&active(raw), &cfg))[0], cubic_x);
        cfg.profile = 0;
        assert_eq!(axes_of(build_report_cfg(&active(raw), &cfg))[0], linear_x);

        // Channel switch: CH7 (index 6) > profile_th selects profile 1;
        // the manual `profile` value is ignored while a switch channel is set.
        cfg.profile_ch = 6;
        cfg.profile_th = 1500;
        cfg.profile = 1;
        raw[6] = 1500;
        let ch = active(raw);
        assert_eq!(active_profile(&ch, &cfg), 0, "at threshold -> profile 0");
        assert_eq!(axes_of(build_report_cfg(&ch, &cfg))[0], linear_x);
        raw[6] = 1501;
        let ch = active(raw);
        assert_eq!(active_profile(&ch, &cfg), 1, "above threshold -> profile 1");
        assert_eq!(axes_of(build_report_cfg(&ch, &cfg))[0], cubic_x);
        // Stateful path follows the active profile too (smoothing off -> instant).
        let mut sm = Smoother::new();
        let r = build_report_smoothed(&ch, &cfg, &mut sm, 0.001);
        assert_eq!(axes_of(r)[0], cubic_x);
        // Status reports the profile settings and the active profile.
        let s = status_json(&ch, &Metrics::default(), &cfg, false);
        assert!(
            s.contains("\"profile\":1,\"profile_ch\":6,\"profile_th\":1500,\"profile_active\":1"),
            "{s}"
        );
        assert!(
            s.contains("\"expo0\":[0,0,0,0,0,0],\"expo1\":[100,0,0,0,0,0]"),
            "{s}"
        );
    }

    #[test]
    fn smoothing_off_is_instant_and_tracks_state() {
        let mut sm = Smoother::new();
        let mut raw = [CRSF_CENTER; 16];
        raw[0] = 1811;
        let r = build_report_smoothed(&active(raw), &DEFAULT_CONFIG, &mut sm, 0.001);
        let axes: [i16; 6] = core::array::from_fn(|i| i16::from_le_bytes([r[i * 2], r[i * 2 + 1]]));
        assert_eq!(axes[0], 32767);
        // Enabling smoothing afterwards must start from the current target,
        // not from the zero-initialised filter state.
        let mut cfg = DEFAULT_CONFIG;
        cfg.smoothing = true;
        let r = build_report_smoothed(&active(raw), &cfg, &mut sm, 0.001);
        let axes: [i16; 6] = core::array::from_fn(|i| i16::from_le_bytes([r[i * 2], r[i * 2 + 1]]));
        assert_eq!(axes[0], 32767);
    }

    #[test]
    fn smoothing_pt1_step_response() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.smoothing = true;
        cfg.cutoff_hz = 50.0;
        let mut sm = Smoother::new();
        let mut raw = [CRSF_CENTER; 16];
        raw[0] = 1811;
        let ch = active(raw);
        let rc = 1.0f32 / (2.0 * core::f32::consts::PI * 50.0);
        let alpha = 0.001f32 / (rc + 0.001f32);
        let mut expected = 0.0f32;
        let mut prev = 0i16;
        let mut mid = 0i16;
        for tick in 1..=100 {
            let r = build_report_smoothed(&ch, &cfg, &mut sm, 0.001);
            let x = i16::from_le_bytes([r[0], r[1]]);
            expected += alpha * (32767.0 - expected);
            assert_eq!(x, expected as i16, "tick {tick}");
            assert!(x >= prev, "PT1 must be monotonic for a step");
            prev = x;
            if tick == 1 {
                mid = x;
            }
        }
        assert!(
            mid > 0 && mid < 32767,
            "first tick must be intermediate: {mid}"
        );
        // Like the upstream f32 filter + (int16_t) cast, the last f32 step near
        // full scale is below half an ULP, so it can settle at 32766.
        assert!(prev >= 32766, "converges to target, got {prev}");
    }

    #[test]
    fn smoothing_lower_cutoff_is_slower() {
        let mut raw = [CRSF_CENTER; 16];
        raw[0] = 1811;
        let ch = active(raw);
        let mut fast_cfg = DEFAULT_CONFIG;
        fast_cfg.smoothing = true;
        fast_cfg.cutoff_hz = 50.0;
        let mut slow_cfg = fast_cfg;
        slow_cfg.cutoff_hz = 5.0;
        let mut fast = Smoother::new();
        let mut slow = Smoother::new();
        let f = build_report_smoothed(&ch, &fast_cfg, &mut fast, 0.001);
        let s = build_report_smoothed(&ch, &slow_cfg, &mut slow, 0.001);
        let fx = i16::from_le_bytes([f[0], f[1]]);
        let sx = i16::from_le_bytes([s[0], s[1]]);
        assert!(0 < sx && sx < fx && fx < 32767, "slow={sx}, fast={fx}");
    }

    #[test]
    fn failsafe_resets_smoother_to_failsafe_axes() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.smoothing = true;
        cfg.cutoff_hz = 10.0;
        let mut sm = Smoother::new();
        let mut raw = [CRSF_CENTER; 16];
        raw[0] = 1811;
        let _ = build_report_smoothed(&active(raw), &cfg, &mut sm, 0.001);
        let _ = build_report_smoothed(&active(raw), &cfg, &mut sm, 0.001);
        assert!(sm.last[0] > 0.0);
        let stale = Channels {
            ch: raw,
            last_age_ms: Some(FAILSAFE_MS + 1),
            packets: 1,
        };
        let r = build_report_smoothed(&stale, &cfg, &mut sm, 0.001);
        let axes: [i16; 6] = core::array::from_fn(|i| i16::from_le_bytes([r[i * 2], r[i * 2 + 1]]));
        assert_eq!(axes, FAILSAFE_AXES);
        assert_eq!(sm.last, [0.0, 0.0, -32767.0, 0.0, 0.0, 0.0]);
        // Recovery must ramp up from the failsafe report, not the stale value.
        let r = build_report_smoothed(&active(raw), &cfg, &mut sm, 0.001);
        let x = i16::from_le_bytes([r[0], r[1]]);
        assert!(
            x > 0 && x < 2000,
            "recovery tick should start near 0, got {x}"
        );
    }

    #[test]
    fn failsafe_timeout_is_configurable() {
        let mut raw = [CRSF_CENTER; 16];
        raw[0] = 1811;
        raw[2] = 1811;
        let mut ch = active(raw);
        ch.last_age_ms = Some(700);
        let mut cfg = DEFAULT_CONFIG; // default timeout 500 ms
        assert!(!ch.is_active());
        assert_eq!(axes_of(build_report_cfg(&ch, &cfg)), FAILSAFE_AXES);
        cfg.failsafe_ms = 1000;
        assert!(ch.is_active_with(cfg.failsafe_ms as u64));
        let a = axes_of(build_report_cfg(&ch, &cfg));
        assert_eq!(a[0], 32767);
        assert_eq!(a[2], 32767);

        // Strictly beyond the configured timeout -> failsafe (stateful path).
        ch.last_age_ms = Some(1001);
        let mut sm = Smoother::new();
        let a = axes_of(build_report_smoothed(&ch, &cfg, &mut sm, 0.001));
        assert_eq!(a, FAILSAFE_AXES);
        // At exactly the timeout the link is still active.
        ch.last_age_ms = Some(1000);
        assert!(ch.is_active_with(1000));

        // status JSON: inactive age is timeout + 1, and the setting is reported.
        ch.last_age_ms = Some(2000);
        let s = status_json(&ch, &Metrics::default(), &cfg, false);
        assert!(s.contains("\"link_active\":false"), "{s}");
        assert!(s.contains("\"last_packet_age_ms\":1001"), "{s}");
        assert!(s.contains("\"failsafe_ms\":1000"), "{s}");
    }

    #[test]
    fn failsafe_hold_keeps_last_output_until_recovery() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.failsafe_hold = true;
        cfg.smoothing = true;
        cfg.cutoff_hz = 10.0;
        let mut raw = [CRSF_CENTER; 16];
        raw[0] = 1811;
        raw[6] = 1800; // CH7 -> buttons 0 and 10 pressed
        let ch = active(raw);
        let mut sm = Smoother::new();
        // Before any active frame, hold falls back to the safe failsafe output.
        let idle = Channels::new();
        let r = build_report_smoothed(&idle, &cfg, &mut sm, 0.001);
        assert_eq!(axes_of(r), FAILSAFE_AXES);
        assert_eq!(buttons_of(r), 0);

        // Run active frames so smoothing builds up a non-zero state.
        for _ in 0..50 {
            let _ = build_report_smoothed(&ch, &cfg, &mut sm, 0.001);
        }
        let last_active = build_report_smoothed(&ch, &cfg, &mut sm, 0.001);
        let last_axes = axes_of(last_active);
        assert!(last_axes[0] > 0 && last_axes[0] < 32767);
        assert_eq!(buttons_of(last_active) & 0x401, 0x401);

        // During failsafe the last output (axes + buttons) is held bit-exact.
        let stale = Channels {
            ch: raw,
            last_age_ms: Some(FAILSAFE_MS + 1),
            packets: 1,
        };
        let held = build_report_smoothed(&stale, &cfg, &mut sm, 0.001);
        assert_eq!(held, last_active);
        // A stale input change does not leak through while holding.
        let mut other = stale;
        other.ch[0] = CRSF_MIN;
        assert_eq!(build_report_smoothed(&other, &cfg, &mut sm, 0.001), held);

        // Recovery continues from the held filter state (no jump to safe axes).
        let resumed = build_report_smoothed(&ch, &cfg, &mut sm, 0.001);
        let resumed_axes = axes_of(resumed);
        assert!(resumed_axes[0] >= last_axes[0]);
        assert!(resumed_axes[0] > 0);

        // Hold off while still stale returns the safe report and resets state.
        cfg.failsafe_hold = false;
        let safe = build_report_smoothed(&stale, &cfg, &mut sm, 0.001);
        assert_eq!(axes_of(safe), FAILSAFE_AXES);
        assert_eq!(buttons_of(safe), 0);
        // Re-enabling hold before any new active frame stays safe (no stale data).
        cfg.failsafe_hold = true;
        let safe2 = build_report_smoothed(&stale, &cfg, &mut sm, 0.001);
        assert_eq!(axes_of(safe2), FAILSAFE_AXES);
        assert_eq!(buttons_of(safe2), 0);
    }

    #[test]
    fn failsafe_hold_and_smoothing_toggle_work_with_integer_state() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.failsafe_hold = true;
        let mut raw = [CRSF_CENTER; 16];
        raw[0] = 1811;
        raw[6] = 1800; // CH7 -> buttons 0 and 10
        let ch = active(raw);
        let mut sm = Smoother::new();
        // Smoothing off: tracked as integers only, no f32 state written.
        let r = build_report_smoothed(&ch, &cfg, &mut sm, 0.001);
        assert_eq!(axes_of(r)[0], 32767);
        assert_eq!(buttons_of(r) & 0x401, 0x401);
        assert!(
            sm.last == [0.0; 6],
            "f32 filter state must stay untouched while smoothing is off"
        );
        // Hold with smoothing off keeps the last integer axes and buttons.
        let stale = Channels {
            ch: raw,
            last_age_ms: Some(FAILSAFE_MS + 1),
            packets: 1,
        };
        let held = build_report_smoothed(&stale, &cfg, &mut sm, 0.001);
        assert_eq!(held, r);
        // Enabling smoothing while held still emits the held report (the f32
        // state is seeded only when the link returns).
        cfg.smoothing = true;
        assert_eq!(build_report_smoothed(&stale, &cfg, &mut sm, 0.001), r);
        // Resume with the same stick position: seeded from the held axes, so
        // the first smoothed report equals the target instead of ramping from 0.
        let resumed = build_report_smoothed(&ch, &cfg, &mut sm, 0.001);
        assert_eq!(axes_of(resumed)[0], 32767);
        assert_eq!(buttons_of(resumed) & 0x401, 0x401);
        // Disabling smoothing switches back to integer tracking; re-enabling
        // starts from the new integer position, even if the target changed.
        cfg.smoothing = false;
        let mut moved = raw;
        moved[0] = 172; // target -32767
        let off = build_report_smoothed(&active(moved), &cfg, &mut sm, 0.001);
        assert_eq!(axes_of(off)[0], -32767);
        cfg.smoothing = true;
        let on = build_report_smoothed(&active(moved), &cfg, &mut sm, 0.001);
        assert_eq!(
            axes_of(on)[0],
            -32767,
            "filter restarts from the current target"
        );
    }

    #[test]
    fn smoothing_recomputes_cached_rc_when_cutoff_changes() {
        let mut raw = [CRSF_CENTER; 16];
        raw[0] = 1811;
        let ch = active(raw);
        let mut fast_cfg = DEFAULT_CONFIG;
        fast_cfg.smoothing = true;
        fast_cfg.cutoff_hz = 50.0;
        let mut slow_cfg = fast_cfg;
        slow_cfg.cutoff_hz = 5.0;
        let seed = |rc_cutoff: f32, rc: f32| {
            let mut s = Smoother::new();
            s.last = [12345.5, -20000.0, 0.0, 4096.0, -1.0, 32766.0];
            s.f32_valid = true;
            s.rc_cutoff = rc_cutoff;
            s.rc = rc;
            s
        };
        // Pre-warmed cache for 50 Hz vs. a fresh smoother that must compute it.
        let rc50 = 1.0 / (2.0 * core::f32::consts::PI * 50.0);
        let mut cached = seed(50.0, rc50);
        let mut uncached = seed(0.0, 0.0);
        assert_eq!(
            build_report_smoothed(&ch, &fast_cfg, &mut cached, 0.001),
            build_report_smoothed(&ch, &fast_cfg, &mut uncached, 0.001)
        );
        // Same pre-warmed 50 Hz cache, but the next tick uses 5 Hz: the cached
        // rc must be invalidated and recomputed to match a fresh computation.
        let mut cached = seed(50.0, rc50);
        let mut uncached = seed(0.0, 0.0);
        assert_eq!(
            build_report_smoothed(&ch, &slow_cfg, &mut cached, 0.001),
            build_report_smoothed(&ch, &slow_cfg, &mut uncached, 0.001)
        );
    }

    #[test]
    fn cached_targets_builder_matches_wrapper() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.smoothing = true;
        cfg.cutoff_hz = 25.0;
        let mut raw = [CRSF_CENTER; 16];
        raw[0] = 1600;
        raw[6] = 1700;
        let ch = active(raw);
        let mut a = Smoother::new();
        let mut b = Smoother::new();
        let targets = axis_targets(&ch, &cfg);
        for tick in 1..=50 {
            let ra = build_report_smoothed_cached(&ch, &cfg, &targets, &mut a, 0.001);
            let rb = build_report_smoothed(&ch, &cfg, &mut b, 0.001);
            assert_eq!(ra, rb, "tick {tick}");
        }
        // Cached targets are honored without recomputing the mapping/expo math.
        let other = [32767i16, 0, 0, 0, 0, 0];
        cfg.smoothing = false;
        cfg.expo[0][1] = 50;
        let mut sm = Smoother::new();
        let r = build_report_smoothed_cached(&ch, &cfg, &other, &mut sm, 0.001);
        assert_eq!(axes_of(r)[0], 32767);
        assert_eq!(axes_of(r)[1], 0);
        // Failsafe ignores the cached targets.
        let stale = Channels {
            ch: raw,
            last_age_ms: Some(FAILSAFE_MS + 1),
            packets: 1,
        };
        let safe = build_report_smoothed_cached(&stale, &cfg, &other, &mut sm, 0.001);
        assert_eq!(axes_of(safe), FAILSAFE_AXES);
    }

    #[test]
    fn button_hysteresis_suppresses_chatter_around_threshold() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.button_hysteresis = 20;
        let mut raw = [CRSF_CENTER; 16];
        raw[6] = 1500; // CH7 at threshold: not pressed from released state
        assert_eq!(buttons_mask_hysteresis(&active(raw), &cfg, 0) & 0x401, 0);
        // Released state: needs raw > th + h = 1520 to press.
        raw[6] = 1520;
        assert_eq!(buttons_mask_hysteresis(&active(raw), &cfg, 0) & 0x401, 0);
        raw[6] = 1521;
        let pressed = buttons_mask_hysteresis(&active(raw), &cfg, 0);
        assert_eq!(pressed & 0x401, 0x401);
        // Pressed state: stays pressed while raw > th - h = 1480.
        for v in [1520u16, 1500, 1481] {
            raw[6] = v;
            assert_eq!(
                buttons_mask_hysteresis(&active(raw), &cfg, pressed) & 0x401,
                0x401,
                "raw {v}"
            );
        }
        // Releases at raw <= 1480.
        raw[6] = 1480;
        assert_eq!(
            buttons_mask_hysteresis(&active(raw), &cfg, pressed) & 0x401,
            0
        );
        // With h = 0 the rule is the upstream single threshold raw > th.
        cfg.button_hysteresis = 0;
        raw[6] = 1500;
        assert_eq!(
            buttons_mask_hysteresis(&active(raw), &cfg, 0xFFFF) & 0x401,
            0
        );
        raw[6] = 1501;
        assert_eq!(
            buttons_mask_hysteresis(&active(raw), &cfg, 0) & 0x401,
            0x401
        );
    }

    #[test]
    fn stateful_report_applies_hysteresis_and_carries_state() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.button_hysteresis = 20;
        let mut raw = [CRSF_CENTER; 16];
        let mut sm = Smoother::new();
        raw[6] = 1525; // > th + h: presses from released state
        let r = build_report_smoothed(&active(raw), &cfg, &mut sm, 0.001);
        assert_eq!(buttons_of(r) & 0x401, 0x401);
        raw[6] = 1505; // inside the band: stays pressed
        let r = build_report_smoothed(&active(raw), &cfg, &mut sm, 0.001);
        assert_eq!(buttons_of(r) & 0x401, 0x401);
        raw[6] = 1480; // <= th - h: releases
        let r = build_report_smoothed(&active(raw), &cfg, &mut sm, 0.001);
        assert_eq!(buttons_of(r) & 0x401, 0);
        raw[6] = 1505; // inside the band from released state: stays released
        let r = build_report_smoothed(&active(raw), &cfg, &mut sm, 0.001);
        assert_eq!(buttons_of(r) & 0x401, 0);

        // Failsafe resets the hysteresis state: after a pressed frame and a
        // failsafe tick, a resumed in-band value stays released.
        raw[6] = 1700;
        let r = build_report_smoothed(&active(raw), &cfg, &mut sm, 0.001);
        assert_eq!(buttons_of(r) & 0x401, 0x401);
        let stale = Channels {
            ch: raw,
            last_age_ms: Some(FAILSAFE_MS + 1),
            packets: 1,
        };
        let safe = build_report_smoothed(&stale, &cfg, &mut sm, 0.001);
        assert_eq!(buttons_of(safe), 0);
        raw[6] = 1505;
        let r = build_report_smoothed(&active(raw), &cfg, &mut sm, 0.001);
        assert_eq!(buttons_of(r) & 0x401, 0);
    }

    #[test]
    fn passthrough_baud_parsing() {
        assert_eq!(parse_passthrough_baud("serialpassthrough"), Ok(420_000));
        assert_eq!(parse_passthrough_baud("serialpassthrough 0"), Ok(420_000));
        // Single token = baud (upstream ignored it, our CLI documents it).
        assert_eq!(
            parse_passthrough_baud("serialpassthrough 115200"),
            Ok(115200)
        );
        // Betaflight CLI style: last token is the baud.
        assert_eq!(
            parse_passthrough_baud("serialpassthrough 0 420000"),
            Ok(420_000)
        );
        assert_eq!(
            parse_passthrough_baud("serialpassthrough 1 230400"),
            Ok(230_400)
        );
        assert_eq!(
            parse_passthrough_baud("serialpassthrough 50"),
            Err("bad baud")
        );
        assert_eq!(
            parse_passthrough_baud("serialpassthrough nope"),
            Err("bad baud")
        );
        assert_eq!(
            parse_passthrough_baud("serialpassthrough 0 nope"),
            Err("bad baud")
        );
        assert_eq!(
            parse_passthrough_baud("serialpassthrough 0 99999999"),
            Err("bad baud")
        );
    }

    #[test]
    fn status_led_patterns_match_upstream() {
        let green = scale_led(LedColor { r: 0, g: 255, b: 0 }, LED_BRIGHTNESS);
        let cyan = scale_led(
            LedColor {
                r: 0,
                g: 255,
                b: 255,
            },
            LED_BRIGHTNESS,
        );
        let red = scale_led(LedColor { r: 255, g: 0, b: 0 }, LED_BRIGHTNESS);
        let orange = scale_led(
            LedColor {
                r: 255,
                g: 100,
                b: 0,
            },
            LED_BRIGHTNESS,
        );
        assert_eq!((green.g, red.r, orange.r, orange.g), (39, 39, 39, 15));

        // Active link: solid green, or cyan when smoothing is enabled.
        assert_eq!(status_led_color(false, true, false, 0), green);
        assert_eq!(status_led_color(false, true, true, 12345), cyan);

        // Failsafe: red blink, 500 ms off / 500 ms on.
        assert_eq!(status_led_color(false, false, false, 0), LedColor::OFF);
        assert_eq!(status_led_color(false, false, false, 499), LedColor::OFF);
        assert_eq!(status_led_color(false, false, false, 500), red);
        assert_eq!(status_led_color(false, false, false, 999), red);
        assert_eq!(status_led_color(false, false, false, 1000), LedColor::OFF);

        // Passthrough: orange blink, 150 ms off / 150 ms on; wins over link state.
        assert_eq!(status_led_color(true, false, false, 0), LedColor::OFF);
        assert_eq!(status_led_color(true, false, false, 149), LedColor::OFF);
        assert_eq!(status_led_color(true, true, true, 150), orange);
        assert_eq!(status_led_color(true, false, false, 299), orange);
        assert_eq!(status_led_color(true, false, false, 300), LedColor::OFF);
        assert_eq!(status_led_color(true, false, false, 450), orange);
    }

    #[test]
    fn config_drives_mapping() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.axes[0].max = 1500;
        cfg.axes[0].invert = true;
        cfg.deadband = 10;
        cfg.buttons[0] = ButtonCfg { ch: 9, th: 1600 };
        let mut raw = [CRSF_CENTER; 16];
        raw[0] = 1811; // clamps to 1500 -> +32767 -> inverted
        raw[9] = 1700; // button 0, and CH10 is not an axis
        let r = build_report_cfg(&active(raw), &cfg);
        let axes: [i16; 6] = core::array::from_fn(|i| i16::from_le_bytes([r[i * 2], r[i * 2 + 1]]));
        assert_eq!(axes[0], -32767);
        let buttons = u32::from_le_bytes([r[12], r[13], r[14], r[15]]);
        assert_eq!(buttons & 1, 1, "button 0 must follow CH10");
    }

    #[test]
    fn status_inactive_reports_upstream_age_and_zero_quality() {
        let ch = Channels::new();
        let m = Metrics {
            packet_rate_hz: 150,
            ..Default::default()
        };
        let s = status_json(&ch, &m, &DEFAULT_CONFIG, false);
        assert!(s.contains("\"link_active\":false"));
        assert!(s.contains("\"last_packet_age_ms\":501"), "{s}");
        assert!(s.contains("\"link_quality_pct\":0"), "{s}");
        let mut stale = active([CRSF_CENTER; 16]);
        stale.last_age_ms = Some(900);
        let s = status_json(&stale, &m, &DEFAULT_CONFIG, false);
        assert!(s.contains("\"last_packet_age_ms\":501"), "{s}");
    }

    #[test]
    fn link_quality_matches_upstream_formulas() {
        // No RF stats: rate/2.5 capped at 100, minus age * 0.12.
        assert_eq!(link_quality_pct(150, 5, true, 0, None), 59);
        assert_eq!(link_quality_pct(250, 1, true, 0, None), 99);
        assert_eq!(link_quality_pct(500, 0, true, 0, None), 100);
        assert_eq!(link_quality_pct(150, 500, true, 0, None), 0);
        assert_eq!(link_quality_pct(150, 1, false, 100, Some(1)), 0);
        // Fresh RF stats: LQ minus age * 0.02 (valid for < 2000 ms).
        assert_eq!(link_quality_pct(150, 5, true, 90, Some(100)), 88);
        assert_eq!(link_quality_pct(150, 5, true, 100, Some(0)), 100);
        assert_eq!(link_quality_pct(150, 5, true, 10, Some(1000)), 0);
        // At/after 2 s RF stats are invalid and the rate formula takes over.
        assert_eq!(link_quality_pct(150, 5, true, 100, Some(2000)), 59);
        assert_eq!(link_quality_pct(150, 5, true, 100, Some(5000)), 59);
    }

    #[test]
    fn status_reports_rf_stats_and_quality() {
        let mut ch = active([CRSF_CENTER; 16]);
        ch.last_age_ms = Some(4);
        let m = Metrics {
            packet_rate_hz: 150,
            rf: RfStats {
                rssi: 72,
                lq: 90,
                snr: -6,
                age_ms: Some(100),
            },
            ..Default::default()
        };
        let s = status_json(&ch, &m, &DEFAULT_CONFIG, false);
        assert!(s.contains("\"rf_stats_valid\":true"), "{s}");
        assert!(s.contains("\"rf_lq_pct\":90"), "{s}");
        assert!(s.contains("\"rf_uplink_rssi_dbm\":-72"), "{s}");
        assert!(s.contains("\"rf_uplink_snr_db\":-6"), "{s}");
        assert!(s.contains("\"rf_stats_age_ms\":100"), "{s}");
        assert!(s.contains("\"link_quality_pct\":88"), "{s}");
        // Stale RF stats: invalid, age printed as 0, link quality falls back.
        let m = Metrics {
            packet_rate_hz: 150,
            rf: RfStats {
                rssi: 72,
                lq: 90,
                snr: -6,
                age_ms: Some(2500),
            },
            ..Default::default()
        };
        let s = status_json(&ch, &m, &DEFAULT_CONFIG, false);
        assert!(s.contains("\"rf_stats_valid\":false"), "{s}");
        assert!(s.contains("\"rf_stats_age_ms\":0"), "{s}");
        assert!(s.contains("\"link_quality_pct\":59"), "{s}");
    }

    #[test]
    fn parse_map_json_accepts_companion_payload() {
        let mut base = DEFAULT_CONFIG;
        base.deadband = 9;
        base.smoothing = true;
        base.cutoff_hz = 17.5;
        let mut json: heapless::String<1024> = heapless::String::new();
        let _ = json.push('{');
        for i in 0..6 {
            let _ = write!(
                json,
                "\"a{i}\":{}, \"min{i}\":{}, \"max{i}\":{}, \"inv{i}\":{},",
                (i + 1) % 16,
                200 + i * 10,
                1700 + i * 10,
                if i % 2 == 0 { 1 } else { 0 }
            );
        }
        for i in 0..16 {
            let _ = write!(
                json,
                "\"b{i}\":{},\"t{i}\":{},",
                (i * 3) % 16,
                1000 + i * 10
            );
        }
        let _ = json.push_str("\"unknown\":123}");
        let cfg = parse_map_json(&json, &base).expect("valid map");
        for (i, a) in cfg.axes.iter().enumerate() {
            assert_eq!(a.ch, (i + 1) % 16);
            assert_eq!(a.min, 200 + i as u16 * 10);
            assert_eq!(a.max, 1700 + i as u16 * 10);
            assert_eq!(a.invert, i % 2 == 0);
        }
        for (i, b) in cfg.buttons.iter().enumerate() {
            assert_eq!(b.ch, (i * 3) % 16);
            assert_eq!(b.th, 1000 + i as u16 * 10);
        }
        assert_eq!(cfg.deadband, 9);
        assert!(cfg.smoothing);
        assert_eq!(cfg.cutoff_hz, 17.5);
    }

    #[test]
    fn parse_map_json_defaults_optional_fields() {
        let mut base = DEFAULT_CONFIG;
        // Previous calibration/mapping must not leak into omitted fields.
        base.axes[0].min = 300;
        base.axes[0].max = 1400;
        base.axes[0].invert = true;
        base.buttons[0].th = 1800;
        let json = "{\"a0\":2,\"a1\":3,\"a2\":4,\"a3\":5,\"a4\":6,\"a5\":7,\"b0\":0,\"b1\":1,\"b2\":2,\"b3\":3,\"b4\":4,\"b5\":5,\"b6\":6,\"b7\":7,\"b8\":8,\"b9\":9,\"b10\":10,\"b11\":11,\"b12\":12,\"b13\":13,\"b14\":14,\"b15\":15}";
        let cfg = parse_map_json(json, &base).expect("minimal map");
        assert_eq!(cfg.axes[0].ch, 2);
        assert_eq!(cfg.axes[0].min, CRSF_MIN);
        assert_eq!(cfg.axes[0].max, CRSF_MAX);
        assert!(!cfg.axes[0].invert);
        assert_eq!(cfg.buttons[0].ch, 0);
        assert_eq!(cfg.buttons[0].th, BUTTON_TH);
    }

    #[test]
    fn parse_map_json_rejects_bad_payloads() {
        let full = "{\"a0\":0,\"a1\":1,\"a2\":2,\"a3\":3,\"a4\":4,\"a5\":5,\"b0\":6,\"b1\":7,\"b2\":8,\"b3\":9,\"b4\":10,\"b5\":11,\"b6\":12,\"b7\":13,\"b8\":14,\"b9\":15,\"b10\":6,\"b11\":7,\"b12\":8,\"b13\":9,\"b14\":10,\"b15\":11}";
        assert!(parse_map_json(full, &DEFAULT_CONFIG).is_ok());
        assert!(parse_map_json("notjson", &DEFAULT_CONFIG).is_err());
        assert!(parse_map_json("", &DEFAULT_CONFIG).is_err());
        assert!(parse_map_json("{}", &DEFAULT_CONFIG).is_err());
        // Missing required b15.
        let mut missing: heapless::String<640> = heapless::String::new();
        let cut = full.rfind(",\"b15\":11").expect("b15 in fixture");
        let _ = missing.push_str(&full[..cut]);
        let _ = missing.push('}');
        assert!(parse_map_json(&missing, &DEFAULT_CONFIG).is_err());
        // Trailing garbage.
        let mut trailing: heapless::String<640> = heapless::String::new();
        let _ = trailing.push_str(full);
        let _ = trailing.push_str(" x");
        assert!(parse_map_json(&trailing, &DEFAULT_CONFIG).is_err());
        // Append an overriding field at the end of the object.
        let with_tail = |tail: &str| -> heapless::String<700> {
            let mut s: heapless::String<700> = heapless::String::new();
            let _ = s.push_str(&full[..full.len() - 1]);
            let _ = s.push(',');
            let _ = s.push_str(tail);
            let _ = s.push('}');
            s
        };
        // Out-of-range channel / threshold.
        assert!(parse_map_json(&with_tail("\"a0\":16"), &DEFAULT_CONFIG).is_err());
        assert!(parse_map_json(&with_tail("\"b0\":-1"), &DEFAULT_CONFIG).is_err());
        assert!(parse_map_json(&with_tail("\"t0\":899"), &DEFAULT_CONFIG).is_err());
        assert!(parse_map_json(&with_tail("\"t0\":1901"), &DEFAULT_CONFIG).is_err());
        // Fork calibration limits: 0..=2047 and min < max.
        assert!(parse_map_json(&with_tail("\"max0\":2048"), &DEFAULT_CONFIG).is_err());
        assert!(parse_map_json(&with_tail("\"min0\":-1"), &DEFAULT_CONFIG).is_err());
        assert!(parse_map_json(&with_tail("\"min0\":1811"), &DEFAULT_CONFIG).is_err());
        // Non-integer values (booleans/strings) are rejected.
        assert!(parse_map_json(&with_tail("\"inv0\":true"), &DEFAULT_CONFIG).is_err());
    }

    #[test]
    fn reset_mapping_matches_upstream_apply_default_mapping() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.axes[0].ch = 9;
        cfg.axes[0].min = 300;
        cfg.axes[0].max = 1400;
        cfg.axes[0].invert = true;
        cfg.buttons[0] = ButtonCfg { ch: 2, th: 1200 };
        cfg.deadband = 11;
        cfg.smoothing = true;
        cfg.cutoff_hz = 12.5;
        reset_mapping(&mut cfg);
        for (i, a) in cfg.axes.iter().enumerate() {
            assert_eq!(a.ch, i);
        }
        assert_eq!(cfg.axes[0].min, 300);
        assert_eq!(cfg.axes[0].max, 1400);
        assert!(cfg.axes[0].invert);
        for (i, b) in cfg.buttons.iter().enumerate() {
            assert_eq!(b.ch, 6 + (i % 10));
            assert_eq!(b.th, BUTTON_TH);
        }
        assert_eq!(cfg.deadband, 11);
        assert!(cfg.smoothing);
        assert_eq!(cfg.cutoff_hz, 12.5);
    }

    // ---- CRSF frame parser ----

    fn pack_crsf_channels(ch: &[u16; 16]) -> [u8; 22] {
        let mut out = [0u8; 22];
        for (i, &val) in ch.iter().enumerate() {
            let val = (val & 0x07FF) as u32;
            let bit = i * 11;
            for b in 0..11 {
                if val & (1 << b) != 0 {
                    let pos = bit + b;
                    out[pos / 8] |= 1 << (pos % 8);
                }
            }
        }
        out
    }

    fn build_crsf_frame(addr: u8, typ: u8, payload: &[u8]) -> heapless::Vec<u8, 64> {
        let mut f: heapless::Vec<u8, 64> = heapless::Vec::new();
        f.push(addr).unwrap();
        f.push((payload.len() + 2) as u8).unwrap();
        f.push(typ).unwrap();
        f.extend_from_slice(payload).unwrap();
        let crc = crc8_dvb_s2(&f[2..]);
        f.push(crc).unwrap();
        f
    }

    fn rc_test_frame(ch: &[u16; 16]) -> heapless::Vec<u8, 64> {
        build_crsf_frame(0xC8, CRSF_TYPE_RC_CHANNELS_PACKED, &pack_crsf_channels(ch))
    }

    fn ls_test_frame(rssi: u8, lq: u8, snr: i8) -> heapless::Vec<u8, 64> {
        build_crsf_frame(
            0xC8,
            CRSF_TYPE_LINK_STATISTICS,
            &[rssi, 0, lq, snr as u8, 0, 0, 0, 0, 0, 0],
        )
    }

    #[test]
    fn crsf_crc_matches_known_vectors() {
        let mut rc_zero = [0u8; 23];
        rc_zero[0] = CRSF_TYPE_RC_CHANNELS_PACKED;
        assert_eq!(crc8_dvb_s2(&rc_zero), 239);
        // Vector from the crsf crate's LinkStatistics serialisation test.
        let ls = [0xC8, 12, 0x14, 16, 19, 99, 151, 1, 2, 3, 8, 88, 148, 252];
        assert_eq!(crc8_dvb_s2(&ls[2..ls.len() - 1]), 252);
        let mut p = CrsfParser::new();
        p.push_bytes(&ls);
        assert_eq!(
            p.next_frame(),
            Some(Ok(CrsfFrame::LinkStatistics {
                rssi: 16,
                lq: 99,
                snr: -105
            }))
        );
        assert_eq!(p.next_frame(), None);
    }

    #[test]
    fn crsf_parser_decodes_packed_channels() {
        let mut ch = [0u16; 16];
        for (i, slot) in ch.iter_mut().enumerate() {
            *slot = ((i * 137 + 11) & 0x7FF) as u16;
        }
        ch[0] = 172;
        ch[1] = 992;
        ch[2] = 1811;
        ch[3] = 2047;
        let frame = rc_test_frame(&ch);
        assert_eq!(frame.len(), 26);
        assert_eq!(frame[0], 0xC8);
        assert_eq!(frame[1], 24);
        assert_eq!(frame[2], CRSF_TYPE_RC_CHANNELS_PACKED);
        let mut p = CrsfParser::new();
        p.push_bytes(&frame);
        assert_eq!(p.next_frame(), Some(Ok(CrsfFrame::RcChannels(ch))));
        assert_eq!(p.next_frame(), None);
        assert_eq!(p.buffered(), 0);
    }

    #[test]
    fn crsf_parser_keeps_frames_after_the_first_in_one_chunk() {
        // Regression for crsf 2.0.1 `next_raw_packet`, which popped 64 bytes
        // per packet: RC + LinkStatistics arriving together lost the stats.
        let ch: [u16; 16] = [992; 16];
        let mut chunk: heapless::Vec<u8, 128> = heapless::Vec::new();
        chunk.extend_from_slice(&rc_test_frame(&ch)).unwrap();
        chunk.extend_from_slice(&ls_test_frame(72, 90, -6)).unwrap();
        chunk.extend_from_slice(&rc_test_frame(&ch)).unwrap();
        assert_eq!(chunk.len(), 26 + 14 + 26);
        let mut p = CrsfParser::new();
        p.push_bytes(&chunk);
        assert_eq!(p.next_frame(), Some(Ok(CrsfFrame::RcChannels(ch))));
        assert_eq!(
            p.next_frame(),
            Some(Ok(CrsfFrame::LinkStatistics {
                rssi: 72,
                lq: 90,
                snr: -6
            }))
        );
        assert_eq!(p.next_frame(), Some(Ok(CrsfFrame::RcChannels(ch))));
        assert_eq!(p.next_frame(), None);
        assert_eq!(p.buffered(), 0);

        // Same result when the stream is split into arbitrary small chunks.
        let mut p = CrsfParser::new();
        let mut got: heapless::Vec<CrsfFrame, 4> = heapless::Vec::new();
        for &b in chunk.iter() {
            p.push_bytes(&[b]);
            while let Some(res) = p.next_frame() {
                got.push(res.expect("valid frame")).unwrap();
            }
        }
        assert_eq!(got.len(), 3);
        assert_eq!(
            got[1],
            CrsfFrame::LinkStatistics {
                rssi: 72,
                lq: 90,
                snr: -6
            }
        );
    }

    #[test]
    fn crsf_parser_resyncs_after_noise_and_bad_crc() {
        let ch: [u16; 16] = [1500; 16];
        let good = rc_test_frame(&ch);

        // Partial frame: nothing until the remaining bytes arrive.
        let mut p = CrsfParser::new();
        p.push_bytes(&good[..10]);
        assert_eq!(p.next_frame(), None);
        assert_eq!(p.buffered(), 10);
        p.push_bytes(&good[10..]);
        assert_eq!(p.next_frame(), Some(Ok(CrsfFrame::RcChannels(ch))));
        assert_eq!(p.buffered(), 0);

        // Noise prefix from the harness' "noisy_good" mode (contains a fake
        // sync byte 0xC8 with an invalid length byte 0xFF), then the frame.
        let mut noisy: heapless::Vec<u8, 128> = heapless::Vec::new();
        noisy
            .extend_from_slice(&[0x00, 0xFF, 0xC8, 0xFF, 0x12])
            .unwrap();
        noisy.extend_from_slice(&good).unwrap();
        let mut p = CrsfParser::new();
        p.push_bytes(&noisy);
        assert_eq!(p.next_frame(), Some(Err(())));
        assert_eq!(p.next_frame(), Some(Ok(CrsfFrame::RcChannels(ch))));
        assert_eq!(p.next_frame(), None);

        // A complete frame with a corrupt CRC is rejected byte-wise and the
        // following valid frame still parses (the bad frame's leftover bytes
        // may produce further Err reports while resyncing).
        let mut bad = ls_test_frame(10, 20, 3);
        bad[3] = 0x11; // break CRC
        let mut chunk: heapless::Vec<u8, 128> = heapless::Vec::new();
        chunk.extend_from_slice(&bad).unwrap();
        chunk.extend_from_slice(&good).unwrap();
        let mut p = CrsfParser::new();
        p.push_bytes(&chunk);
        let mut errors = 0;
        let mut parsed = 0;
        loop {
            match p.next_frame() {
                None => break,
                Some(Err(())) => errors += 1,
                Some(Ok(frame)) => {
                    parsed += 1;
                    assert_eq!(frame, CrsfFrame::RcChannels(ch));
                }
            }
        }
        assert!(errors >= 1, "corrupt CRC must be reported");
        assert_eq!(
            parsed, 1,
            "the valid frame after the corrupt one must parse"
        );
        assert_eq!(p.buffered(), 0);
    }

    #[test]
    fn crsf_parser_skips_unknown_types_and_bad_lengths() {
        let ch: [u16; 16] = [1234; 16];
        let mut p = CrsfParser::new();
        // Invalid length bytes: too short (0, 1) and too long (63).
        for bad_len in [0u8, 1, 63] {
            p.push_bytes(&[0xC8, bad_len, 0x16, 0, 0]);
            assert_eq!(p.next_frame(), Some(Err(())));
            p.consume(p.buffered());
        }
        // Unknown but well-formed frame type is skipped as Other, and the
        // following RC frame still parses.
        let other = build_crsf_frame(0xC8, 0x29, &[1, 2, 3, 4]);
        let mut chunk: heapless::Vec<u8, 128> = heapless::Vec::new();
        chunk.extend_from_slice(&other).unwrap();
        chunk.extend_from_slice(&rc_test_frame(&ch)).unwrap();
        p.push_bytes(&chunk);
        assert_eq!(p.next_frame(), Some(Ok(CrsfFrame::Other(0x29))));
        assert_eq!(p.next_frame(), Some(Ok(CrsfFrame::RcChannels(ch))));
        assert_eq!(p.next_frame(), None);
        // Known type with an unexpected payload size is ignored as Other.
        let short_rc = build_crsf_frame(0xC8, CRSF_TYPE_RC_CHANNELS_PACKED, &[0; 10]);
        p.push_bytes(&short_rc);
        assert_eq!(
            p.next_frame(),
            Some(Ok(CrsfFrame::Other(CRSF_TYPE_RC_CHANNELS_PACKED)))
        );
    }

    // ---- append-only config log ----

    const SECTOR_BYTES: usize = CONFIG_SLOTS_PER_SECTOR * CONFIG_SLOT_SIZE;

    /// Two-sector NOR-flash model for the config log: erased = 0xFF,
    /// programming only clears bits (AND), erasing resets a whole sector.
    struct ConfigFlashSim {
        sectors: [[u8; SECTOR_BYTES]; 2],
        erases: u32,
    }

    impl ConfigFlashSim {
        fn new() -> Self {
            Self {
                sectors: [[0xFF; SECTOR_BYTES]; 2],
                erases: 0,
            }
        }

        fn slot(&self, sector: usize, slot: usize) -> &[u8] {
            let start = slot * CONFIG_SLOT_SIZE;
            &self.sectors[sector][start..start + CONFIG_SLOT_SIZE]
        }

        fn plan(&self) -> ConfigLogPlan {
            let mut planner = ConfigLogPlanner::new();
            for (sector, data) in self.sectors.iter().enumerate() {
                for slot in 0..CONFIG_SLOTS_PER_SECTOR {
                    let start = slot * CONFIG_SLOT_SIZE;
                    planner.observe(sector as u8, slot, &data[start..start + CONFIG_SLOT_SIZE]);
                }
            }
            planner.finish()
        }

        fn erase(&mut self, sector: usize) {
            self.sectors[sector] = [0xFF; SECTOR_BYTES];
            self.erases += 1;
        }

        fn program(&mut self, sector: usize, slot: usize, data: &[u8]) {
            assert!(data.len() <= CONFIG_SLOT_SIZE);
            let start = slot * CONFIG_SLOT_SIZE;
            for (i, &b) in data.iter().enumerate() {
                self.sectors[sector][start + i] &= b;
            }
        }

        /// Mirrors firmware `save_config`: plan, erase if needed, program.
        fn save(&mut self, cfg: &Config, seq_hint: u32) -> u32 {
            let plan = self.plan();
            let base = if plan.has_record { plan.seq } else { seq_hint };
            let new_seq = base.wrapping_add(1);
            let sector = plan.write_sector as usize;
            if plan.erase_before_write {
                self.erase(sector);
            }
            self.program(sector, plan.write_slot, &encode_config(cfg, new_seq));
            new_seq
        }
    }

    #[test]
    fn config_log_fresh_flash_plans_sector_a_slot_0() {
        let sim = ConfigFlashSim::new();
        let plan = sim.plan();
        assert!(!plan.has_record);
        assert_eq!(plan.seq, 0);
        assert_eq!(plan.config, DEFAULT_CONFIG);
        assert_eq!(
            (plan.write_sector, plan.write_slot, plan.erase_before_write),
            (0, 0, false)
        );
    }

    #[test]
    fn config_log_appends_without_erase_until_both_sectors_are_full() {
        let mut sim = ConfigFlashSim::new();
        let mut cfg = DEFAULT_CONFIG;
        cfg.deadband = 7;
        let mut seq = 0;
        // 32 saves fill sector A (slots 0..31) with page programs only.
        for i in 0..CONFIG_SLOTS_PER_SECTOR {
            seq = sim.save(&cfg, seq);
            assert_eq!(seq, i as u32 + 1);
            let plan = sim.plan();
            assert!(plan.has_record);
            assert_eq!(plan.seq, seq);
            assert_eq!(plan.config, cfg);
            if i + 1 < CONFIG_SLOTS_PER_SECTOR {
                assert_eq!(
                    (plan.write_sector, plan.write_slot, plan.erase_before_write),
                    (0, i + 1, false)
                );
            }
        }
        assert_eq!(sim.erases, 0);
        // Sector A is full: switch to sector B slot 0, still erased -> no erase.
        let plan = sim.plan();
        assert_eq!(
            (plan.write_sector, plan.write_slot, plan.erase_before_write),
            (1, 0, false)
        );
        seq = sim.save(&cfg, seq);
        assert_eq!(seq, 33);
        assert_eq!(sim.erases, 0);
        // Fill B slots 1..31 (saves 34..64): no erase either.
        for _ in 0..CONFIG_SLOTS_PER_SECTOR - 1 {
            seq = sim.save(&cfg, seq);
        }
        assert_eq!(seq, 64);
        assert_eq!(sim.erases, 0);
        assert_eq!(sim.plan().seq, 64);
        assert_eq!(sim.plan().config, cfg);
        // Both sectors full -> save 65 erases the older sector (A) and writes A slot 0.
        let plan = sim.plan();
        assert_eq!(
            (plan.write_sector, plan.write_slot, plan.erase_before_write),
            (0, 0, true)
        );
        cfg.deadband = 9;
        seq = sim.save(&cfg, seq);
        assert_eq!(seq, 65);
        assert_eq!(sim.erases, 1);
        let plan = sim.plan();
        assert_eq!(plan.seq, 65);
        assert_eq!(plan.config, cfg);
        assert_eq!(
            (plan.write_sector, plan.write_slot, plan.erase_before_write),
            (0, 1, false)
        );
        // Sector B still holds seq 64 as the previous good record.
        let mut best_b = 0;
        for slot in 0..CONFIG_SLOTS_PER_SECTOR {
            if let Some((_, s)) = decode_config(sim.slot(1, slot)) {
                best_b = best_b.max(s);
            }
        }
        assert_eq!(best_b, 64);
    }

    #[test]
    fn config_log_reads_legacy_single_record_sectors() {
        // Old firmware erased a sector and wrote one record at offset 0 (slot 0).
        let mut sim = ConfigFlashSim::new();
        let mut older = DEFAULT_CONFIG;
        older.deadband = 6;
        older.smoothing = true;
        older.cutoff_hz = 25.0;
        sim.program(0, 0, &encode_config(&older, 50));
        let mut newest = older;
        newest.axes[0].max = 1500;
        newest.buttons[0] = ButtonCfg { ch: 12, th: 1700 };
        sim.program(1, 0, &encode_config(&newest, 51));

        let plan = sim.plan();
        assert!(plan.has_record);
        assert_eq!(plan.seq, 51);
        assert_eq!(plan.config, newest);
        assert_eq!(
            (plan.write_sector, plan.write_slot, plan.erase_before_write),
            (1, 1, false)
        );

        // Appending slot 1 shares the 256-byte flash page with slot 0; NOR
        // programming only clears bits in slot 1, the old record stays valid.
        let seq = sim.save(&newest, plan.seq);
        assert_eq!(seq, 52);
        assert_eq!(sim.erases, 0);
        assert_eq!(decode_config(sim.slot(1, 0)), Some((newest, 51)));
        assert_eq!(sim.plan().seq, 52);
        assert_eq!(sim.plan().config, newest);
        assert_eq!((sim.plan().write_sector, sim.plan().write_slot), (1, 2));
    }

    #[test]
    fn config_log_migrates_legacy_v1_record() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.axes[0].max = 1500;
        cfg.deadband = 10;
        let v2 = encode_config(&cfg, 77);
        let mut v1 = [0u8; CONFIG_V1_BYTES];
        v1[..90].copy_from_slice(&v2[..90]);
        v1[4..6].copy_from_slice(&1u16.to_le_bytes());
        let crc = crc32(&v1[..90]);
        v1[90..94].copy_from_slice(&crc.to_le_bytes());

        let mut sim = ConfigFlashSim::new();
        sim.program(0, 0, &v1);
        let plan = sim.plan();
        assert!(plan.has_record);
        assert_eq!(plan.seq, 77);
        assert_eq!(plan.config.axes[0].max, 1500);
        assert_eq!(plan.config.deadband, 10);
        assert!(!plan.config.smoothing);
        assert_eq!(plan.config.cutoff_hz, 50.0);
        assert_eq!(
            (plan.write_sector, plan.write_slot, plan.erase_before_write),
            (0, 1, false)
        );

        // The next save writes a v2 record after the migrated one.
        let seq = sim.save(&plan.config, plan.seq);
        assert_eq!(seq, 78);
        assert_eq!(decode_config(sim.slot(0, 1)), Some((plan.config, 78)));
        assert_eq!(decode_config(sim.slot(0, 0)).map(|(_, s)| s), Some(77));
    }

    #[test]
    fn config_log_torn_or_corrupt_newest_record_falls_back_to_previous() {
        let mut sim = ConfigFlashSim::new();
        let mut cfg = DEFAULT_CONFIG;
        cfg.deadband = 5;
        let seq = sim.save(&cfg, 0); // seq 1 -> A slot 0
        assert_eq!(seq, 1);

        // Power loss mid-program of the next record: only 60 bytes made it
        // into slot 1 and the CRC bytes never arrived.
        let plan = sim.plan();
        assert_eq!((plan.write_sector, plan.write_slot), (0, 1));
        let next = encode_config(&cfg, 2);
        sim.program(0, plan.write_slot, &next[..60]);
        let plan = sim.plan();
        assert!(plan.has_record);
        assert_eq!(plan.seq, 1);
        assert_eq!(plan.config, cfg);
        // The torn slot is skipped (never overwritten in place), no erase.
        assert_eq!(
            (plan.write_sector, plan.write_slot, plan.erase_before_write),
            (0, 2, false)
        );

        // The next save goes after the torn slot and becomes the newest.
        let mut cfg2 = cfg;
        cfg2.deadband = 12;
        let seq = sim.save(&cfg2, plan.seq);
        assert_eq!(seq, 2);
        assert_eq!(sim.plan().seq, 2);
        assert_eq!(sim.plan().config, cfg2);
        assert_eq!((sim.plan().write_sector, sim.plan().write_slot), (0, 3));

        // Corruption in the newest valid slot (slot 2) destroys its magic, so
        // the scanner falls back to slot 0 (seq 1) but still appends after the
        // last non-erased slot (slot 3).
        sim.sectors[0][2 * CONFIG_SLOT_SIZE] = 0x00;
        assert_eq!(decode_config(sim.slot(0, 2)), None);
        let plan = sim.plan();
        assert_eq!(plan.seq, 1);
        assert_eq!(plan.config, cfg);
        assert_eq!(
            (plan.write_sector, plan.write_slot, plan.erase_before_write),
            (0, 3, false)
        );
    }

    #[test]
    fn config_log_without_valid_records_skips_garbage_and_erases_when_full() {
        // Torn first-ever write in slot 0: no record yet, append to slot 1.
        let mut sim = ConfigFlashSim::new();
        sim.program(0, 0, &[0x12, 0x34, 0x56, 0x78, 0, 0, 0, 0]);
        let plan = sim.plan();
        assert!(!plan.has_record);
        assert_eq!(plan.config, DEFAULT_CONFIG);
        assert_eq!(plan.seq, 0);
        assert_eq!(
            (plan.write_sector, plan.write_slot, plan.erase_before_write),
            (0, 1, false)
        );
        let mut cfg = DEFAULT_CONFIG;
        cfg.deadband = 3;
        let seq = sim.save(&cfg, 0);
        assert_eq!(seq, 1);
        assert_eq!(sim.erases, 0);
        assert_eq!(sim.plan().seq, 1);
        assert_eq!(sim.plan().config, cfg);

        // All 64 slots filled with garbage (no valid CRC anywhere): the next
        // write erases sector A and starts at slot 0.
        let mut sim = ConfigFlashSim::new();
        for sector in 0..2 {
            for slot in 0..CONFIG_SLOTS_PER_SECTOR {
                sim.program(sector, slot, &[0xAA; CONFIG_SLOT_SIZE]);
            }
        }
        let plan = sim.plan();
        assert!(!plan.has_record);
        assert_eq!(plan.config, DEFAULT_CONFIG);
        assert_eq!(
            (plan.write_sector, plan.write_slot, plan.erase_before_write),
            (0, 0, true)
        );
        let seq = sim.save(&cfg, 0);
        assert_eq!(seq, 1);
        assert_eq!(sim.erases, 1);
        assert_eq!(sim.plan().seq, 1);
        assert_eq!(sim.plan().config, cfg);
        assert_eq!((sim.plan().write_sector, sim.plan().write_slot), (0, 1));
    }

    // ---- deterministic fuzz-style robustness tests ----

    /// Tiny xorshift64 PRNG so the robustness tests are deterministic and
    /// dependency-free.
    struct XorShift64(u64);

    impl XorShift64 {
        fn new(seed: u64) -> Self {
            Self(seed.max(1))
        }

        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn byte(&mut self) -> u8 {
            (self.next_u64() >> 32) as u8
        }

        fn below(&mut self, n: u32) -> u32 {
            ((self.next_u64() >> 32) as u32) % n
        }

        fn bytes(&mut self, len: usize) -> heapless::Vec<u8, 256> {
            let mut out: heapless::Vec<u8, 256> = heapless::Vec::new();
            for _ in 0..len.min(256) {
                let _ = out.push(self.byte());
            }
            out
        }
    }

    #[test]
    fn crsf_parser_survives_random_streams_and_decodes_valid_frames() {
        let mut rng = XorShift64::new(0x1234_5678_9ABC_DEF0);
        for round in 0..50u16 {
            let mut parser = CrsfParser::new();
            let ch: [u16; 16] =
                core::array::from_fn(|i| ((i * 131 + round as usize * 7) & 0x7FF) as u16);
            let rssi = 60 + (round % 40) as u8;
            let rc = rc_test_frame(&ch);
            let ls = ls_test_frame(rssi, 95, -7);
            let expected = [
                CrsfFrame::RcChannels(ch),
                CrsfFrame::LinkStatistics {
                    rssi,
                    lq: 95,
                    snr: -7,
                },
            ];

            // Build a noisy byte stream around the two valid frames.
            let mut stream: heapless::Vec<u8, 256> = heapless::Vec::new();
            for _ in 0..rng.below(20) {
                let _ = stream.push(rng.byte());
            }
            stream.extend_from_slice(&rc).unwrap();
            for _ in 0..rng.below(20) {
                let _ = stream.push(rng.byte());
            }
            stream.extend_from_slice(&ls).unwrap();
            for _ in 0..rng.below(20) {
                let _ = stream.push(rng.byte());
            }

            // Feed in random chunk sizes and collect every frame yielded.
            let mut decoded: heapless::Vec<CrsfFrame, 8> = heapless::Vec::new();
            let mut pos = 0usize;
            let mut calls = 0usize;
            while pos < stream.len() {
                let end = (pos + 1 + rng.below(48) as usize).min(stream.len());
                parser.push_bytes(&stream[pos..end]);
                pos = end;
                while let Some(res) = parser.next_frame() {
                    calls += 1;
                    assert!(
                        calls <= 8 * (stream.len() + 8),
                        "parser did not make progress"
                    );
                    if let Ok(frame) = res {
                        if matches!(
                            frame,
                            CrsfFrame::RcChannels(_) | CrsfFrame::LinkStatistics { .. }
                        ) {
                            decoded.push(frame).unwrap();
                        }
                    }
                    assert!(parser.buffered() <= 128);
                }
            }
            // Both injected frames must be decoded in order (random garbage may
            // very rarely decode as an extra frame, which is fine).
            let mut want = 0usize;
            for frame in decoded.iter() {
                if want < expected.len() && *frame == expected[want] {
                    want += 1;
                }
            }
            assert_eq!(want, expected.len(), "round {round}: injected frames lost");
        }
    }

    #[test]
    fn crsf_parser_survives_pure_random_garbage() {
        let mut rng = XorShift64::new(0xDEAD_BEEF_CAFE_F00D);
        for _ in 0..200 {
            let mut parser = CrsfParser::new();
            let len = 1 + rng.below(200) as usize;
            let chunk = rng.bytes(len);
            let mut pos = 0usize;
            let mut calls = 0usize;
            while pos < chunk.len() {
                let end = (pos + 1 + rng.below(32) as usize).min(chunk.len());
                parser.push_bytes(&chunk[pos..end]);
                pos = end;
                while parser.next_frame().is_some() {
                    calls += 1;
                    // Every returned result consumes at least one buffered byte.
                    assert!(calls <= 2 * chunk.len() + 8);
                    assert!(parser.buffered() <= 128);
                }
            }
        }
    }

    #[test]
    fn parse_map_json_survives_random_inputs() {
        let mut rng = XorShift64::new(0x0BAD_5EED_1234_5678);
        let alphabet = b"{}[]\",:0123456789-abtminvxABC \\n";
        for _ in 0..2000 {
            let mut s: heapless::String<200> = heapless::String::new();
            for _ in 0..rng.below(160) {
                let c = alphabet[rng.below(alphabet.len() as u32) as usize] as char;
                let _ = s.push(c);
            }
            if let Ok(cfg) = parse_map_json(&s, &DEFAULT_CONFIG) {
                let encoded = encode_config(&cfg, 7);
                let (back, seq) = decode_config(&encoded).expect("parsed map must encode/decode");
                assert_eq!(seq, 7);
                assert_eq!(back, cfg);
                for a in cfg.axes.iter() {
                    assert!(a.ch < 16 && a.min < a.max && a.max <= 2047);
                }
                for b in cfg.buttons.iter() {
                    assert!(b.ch < 16 && (900..=1900).contains(&b.th));
                }
            }
        }
    }

    #[test]
    fn parse_map_json_structured_fuzz_accepts_valid_and_rejects_override() {
        let mut rng = XorShift64::new(0xFEED_FACE_0DDB_A11F);
        let mut accept = 0usize;
        let mut reject = 0usize;
        for round in 0..300u32 {
            let mut json: heapless::String<1024> = heapless::String::new();
            let _ = json.push('{');
            for i in 0..6 {
                let ch = rng.below(16);
                let mn = rng.below(1800);
                let mx = mn + 1 + rng.below(2047 - mn); // mn < mx <= 2047
                let inv = rng.below(2);
                let _ = write!(
                    json,
                    "\"a{i}\":{ch},\"min{i}\":{mn},\"max{i}\":{mx},\"inv{i}\":{inv},"
                );
            }
            for i in 0..16 {
                let ch = rng.below(16);
                let th = 900 + rng.below(1001); // 900..=1900
                let _ = write!(json, "\"b{i}\":{ch},\"t{i}\":{th},");
            }
            let _ = json.push_str("\"extra\":123");
            // Even rounds override a0 with an out-of-range channel after a
            // fully valid map; the later field must reject the whole map.
            let bad = round % 2 == 0;
            if bad {
                let _ = json.push_str(",\"a0\":16");
            }
            let _ = json.push('}');

            let res = parse_map_json(&json, &DEFAULT_CONFIG);
            if bad {
                assert!(res.is_err(), "round {round}: invalid override accepted");
                reject += 1;
            } else {
                let cfg = res.unwrap_or_else(|_| panic!("round {round}: valid map rejected"));
                for a in cfg.axes.iter() {
                    assert!(a.ch < 16 && a.min < a.max && a.max <= 2047);
                }
                for b in cfg.buttons.iter() {
                    assert!(b.ch < 16 && (900..=1900).contains(&b.th));
                }
                let enc = encode_config(&cfg, 99);
                assert_eq!(decode_config(&enc), Some((cfg, 99)));
                accept += 1;
            }
        }
        assert_eq!((accept, reject), (150, 150));
    }

    #[test]
    fn config_codec_rejects_random_slots_and_bit_flips() {
        let mut rng = XorShift64::new(0x5EED_0F1A_2B3C_4D5E);
        // Random 128-byte slots: never panic; erased flag is exact.
        for _ in 0..500 {
            let mut slot = [0xFFu8; CONFIG_SLOT_SIZE];
            let junk = rng.bytes(CONFIG_SLOT_SIZE);
            for (dst, src) in slot.iter_mut().zip(junk.iter()) {
                *dst = *src;
            }
            let info = scan_config_slot(&slot);
            assert_eq!(info.erased, slot.iter().all(|&b| b == 0xFF));
            if let Some((cfg, seq)) = info.record {
                let enc = encode_config(&cfg, seq);
                assert_eq!(decode_config(&enc), Some((cfg, seq)));
            }
        }

        // Flipping random bits of a valid record must never yield another
        // config with a passing CRC (any accepted record would have to be
        // self-consistent; with fixed seeds the expected count is zero).
        let mut valid_cfg = DEFAULT_CONFIG;
        valid_cfg.axes[2] = AxisCfg {
            ch: 7,
            min: 300,
            max: 1500,
            invert: true,
        };
        valid_cfg.buttons[4] = ButtonCfg { ch: 11, th: 1750 };
        valid_cfg.deadband = 8;
        valid_cfg.smoothing = true;
        valid_cfg.cutoff_hz = 12.5;
        let base = encode_config(&valid_cfg, 4242);
        let mut accepted = 0usize;
        for _ in 0..2000 {
            let mut rec = base;
            let mut flips = [(0usize, 0u32); 4];
            for (nf, _) in (0..1 + rng.below(4)).enumerate() {
                // Flip a distinct bit each time so the same bit is never
                // toggled twice back to the valid record.
                let mut idx;
                let mut bit;
                loop {
                    idx = rng.below(CONFIG_BYTES as u32) as usize;
                    bit = rng.below(8);
                    if !flips[..nf].contains(&(idx, bit)) {
                        break;
                    }
                }
                rec[idx] ^= 1 << bit;
                flips[nf] = (idx, bit);
            }
            if let Some((cfg, seq)) = decode_config(&rec) {
                accepted += 1;
                let enc = encode_config(&cfg, seq);
                assert_eq!(decode_config(&enc), Some((cfg, seq)));
                assert_eq!((cfg, seq), (valid_cfg, 4242));
            }
        }
        assert_eq!(accepted, 0, "a bit-flipped record passed validation");
    }

    #[test]
    fn parse_passthrough_baud_survives_random_lines() {
        let mut rng = XorShift64::new(0x00C0_FFEE_1357_9BDF);
        for _ in 0..1000 {
            let mut line: heapless::String<48> = heapless::String::new();
            let _ = line.push_str("serialpassthrough ");
            let toks = rng.below(4);
            for t in 0..toks {
                if t > 0 {
                    let _ = line.push(' ');
                }
                if rng.below(3) == 0 {
                    let v = rng.below(5_000_000);
                    let _ = write!(line, "{v}");
                } else {
                    for _ in 0..1 + rng.below(6) {
                        let c = b"0123456789xX+-. "[rng.below(15) as usize] as char;
                        let _ = line.push(c);
                    }
                }
            }
            if let Ok(baud) = parse_passthrough_baud(&line) {
                assert!(
                    (1200..=4_000_000).contains(&baud),
                    "line={line} baud={baud}"
                );
            }
        }
    }
}
