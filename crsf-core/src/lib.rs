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
pub const FAILSAFE_MS: u64 = 500;
pub const BUTTON_TH: u16 = 1500;
pub const PASSTHROUGH_DEFAULT_BAUD: u32 = 420_000;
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
    LedColor { r: s(color.r), g: s(color.g), b: s(color.b) }
}

/// Status color for the WS2812 on GP16, matching the upstream C++ patterns:
/// - passthrough: orange (255,100,0), blinking every 150 ms;
/// - gamepad failsafe: red (255,0,0), blinking every 500 ms;
/// - active link: cyan (0,255,255) when smoothing is on, else green (0,255,0).
///
/// All colors are scaled by `LED_BRIGHTNESS`; `now_ms` is the uptime in ms.
pub fn status_led_color(
    passthrough: bool,
    active: bool,
    smoothing: bool,
    now_ms: u32,
) -> LedColor {
    let raw = if passthrough {
        if (now_ms / 150) % 2 != 0 {
            LedColor { r: 255, g: 100, b: 0 }
        } else {
            LedColor::OFF
        }
    } else if !active {
        if (now_ms / 500) % 2 != 0 {
            LedColor { r: 255, g: 0, b: 0 }
        } else {
            LedColor::OFF
        }
    } else if smoothing {
        LedColor { r: 0, g: 255, b: 255 }
    } else {
        LedColor { r: 0, g: 255, b: 0 }
    };
    scale_led(raw, LED_BRIGHTNESS)
}

/// Protocol/version string reported by the fork (not the upstream 4.x line).
pub const PROTO: &str = "0.2.0-fork";

pub const CONFIG_MAGIC: u32 = 0x4352_5346; // "CRSF"
pub const CONFIG_VERSION: u16 = 1;
pub const CONFIG_BYTES: usize = 94;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub axes: [AxisCfg; 6],
    pub buttons: [ButtonCfg; 16],
    pub deadband: u16,
}

/// AETR default mapping, identical to the C++ `applyDefaultMapping()`.
pub const AXES: [AxisCfg; 6] = [
    AxisCfg { ch: 0, min: CRSF_MIN, max: CRSF_MAX, invert: false }, // Roll     -> X
    AxisCfg { ch: 1, min: CRSF_MIN, max: CRSF_MAX, invert: false }, // Pitch    -> Y
    AxisCfg { ch: 2, min: CRSF_MIN, max: CRSF_MAX, invert: false }, // Throttle -> Z
    AxisCfg { ch: 3, min: CRSF_MIN, max: CRSF_MAX, invert: false }, // Yaw      -> Rx
    AxisCfg { ch: 4, min: CRSF_MIN, max: CRSF_MAX, invert: false }, // AUX1     -> Ry
    AxisCfg { ch: 5, min: CRSF_MIN, max: CRSF_MAX, invert: false }, // AUX2     -> Rz
];

/// Buttons 1..16 <- CH7..CH16, then CH7..CH12 again (as in the C++ defaults).
pub const DEFAULT_BUTTONS: [ButtonCfg; 16] = [
    ButtonCfg { ch: 6, th: BUTTON_TH },
    ButtonCfg { ch: 7, th: BUTTON_TH },
    ButtonCfg { ch: 8, th: BUTTON_TH },
    ButtonCfg { ch: 9, th: BUTTON_TH },
    ButtonCfg { ch: 10, th: BUTTON_TH },
    ButtonCfg { ch: 11, th: BUTTON_TH },
    ButtonCfg { ch: 12, th: BUTTON_TH },
    ButtonCfg { ch: 13, th: BUTTON_TH },
    ButtonCfg { ch: 14, th: BUTTON_TH },
    ButtonCfg { ch: 15, th: BUTTON_TH },
    ButtonCfg { ch: 6, th: BUTTON_TH },
    ButtonCfg { ch: 7, th: BUTTON_TH },
    ButtonCfg { ch: 8, th: BUTTON_TH },
    ButtonCfg { ch: 9, th: BUTTON_TH },
    ButtonCfg { ch: 10, th: BUTTON_TH },
    ButtonCfg { ch: 11, th: BUTTON_TH },
];

pub const DEFAULT_CONFIG: Config =
    Config { axes: AXES, buttons: DEFAULT_BUTTONS, deadband: DEADBAND as u16 };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channels {
    pub ch: [u16; 16],
    /// Milliseconds since the last RC frame, `None` if never received.
    pub last_age_ms: Option<u64>,
    pub packets: u32,
}

impl Channels {
    pub const fn new() -> Self {
        Self { ch: [CRSF_CENTER; 16], last_age_ms: None, packets: 0 }
    }

    /// Failsafe condition: no frame for more than `FAILSAFE_MS`.
    pub fn is_active(&self) -> bool {
        match self.last_age_ms {
            Some(age) => age <= FAILSAFE_MS,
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

/// 16-byte HID report: 6 x i16 LE axes + u32 LE buttons.
pub fn build_report_cfg(ch: &Channels, cfg: &Config) -> [u8; 16] {
    let axes: [i16; 6] = if ch.is_active() {
        [
            map_axis_cfg(ch.ch[cfg.axes[0].ch], &cfg.axes[0], cfg.deadband),
            map_axis_cfg(ch.ch[cfg.axes[1].ch], &cfg.axes[1], cfg.deadband),
            map_axis_cfg(ch.ch[cfg.axes[2].ch], &cfg.axes[2], cfg.deadband),
            map_axis_cfg(ch.ch[cfg.axes[3].ch], &cfg.axes[3], cfg.deadband),
            map_axis_cfg(ch.ch[cfg.axes[4].ch], &cfg.axes[4], cfg.deadband),
            map_axis_cfg(ch.ch[cfg.axes[5].ch], &cfg.axes[5], cfg.deadband),
        ]
    } else {
        // Failsafe: sticks centered, throttle at minimum, no buttons.
        [0, 0, -32767, 0, 0, 0]
    };

    let mut buttons: u32 = 0;
    if ch.is_active() {
        for (i, b) in cfg.buttons.iter().enumerate() {
            if ch.ch[b.ch] > b.th {
                buttons |= 1 << i;
            }
        }
    }

    let mut report = [0u8; 16];
    for (i, a) in axes.iter().enumerate() {
        report[i * 2..i * 2 + 2].copy_from_slice(&a.to_le_bytes());
    }
    report[12..16].copy_from_slice(&buttons.to_le_bytes());
    report
}

/// Default-mapping wrapper (kept for tests and simple callers).
pub fn build_report(ch: &Channels) -> [u8; 16] {
    build_report_cfg(ch, &DEFAULT_CONFIG)
}

pub struct Metrics {
    pub hid_hz: u32,
    pub jitter_max_us: u32,
    pub missed_ticks: u32,
}

pub fn status_json(
    channels: &Channels,
    metrics: &Metrics,
    include_channels: bool,
) -> heapless::String<640> {
    let mut s: heapless::String<640> = heapless::String::new();
    let _ = write!(
        s,
        "{{\"type\":\"status\",\"proto\":\"{}\",\"link_active\":{},\"last_packet_age_ms\":{},\"packets\":{},\"hid_hz\":{},\"hid_jitter_max_us\":{},\"hid_missed_ticks\":{}",
        PROTO,
        channels.is_active(),
        channels.last_age_ms.unwrap_or(999_999),
        channels.packets,
        metrics.hid_hz,
        metrics.jitter_max_us,
        metrics.missed_ticks
    );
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

fn push_axes_json(s: &mut heapless::String<1024>, cfg: &Config) {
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

fn push_buttons_json(s: &mut heapless::String<1024>, cfg: &Config) {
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

pub fn config_json(cfg: &Config, seq: u32) -> heapless::String<1024> {
    let mut s: heapless::String<1024> = heapless::String::new();
    let _ = write!(s, "{{\"type\":\"config\",\"version\":{},\"seq\":{},\"deadband\":{},", CONFIG_VERSION, seq, cfg.deadband);
    push_axes_json(&mut s, cfg);
    let _ = s.push(',');
    push_buttons_json(&mut s, cfg);
    let _ = s.push('}');
    s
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
        (Some(tok), None) if tok == "0" => PASSTHROUGH_DEFAULT_BAUD,
        (Some(tok), None) => tok.parse::<u32>().map_err(|_| "bad baud")?,
        (Some(_), Some(tok)) => tok.parse::<u32>().map_err(|_| "bad baud")?,
    };
    if baud < 1200 || baud > 4_000_000 {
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
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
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
    let crc = crc32(&out[..p]);
    out[p..p + 4].copy_from_slice(&crc.to_le_bytes());
    out
}

/// Parse and validate a record. Returns `(config, seq)`.
pub fn decode_config(data: &[u8]) -> Option<(Config, u32)> {
    if data.len() < CONFIG_BYTES {
        return None;
    }
    let magic = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    if magic != CONFIG_MAGIC {
        return None;
    }
    let version = u16::from_le_bytes([data[4], data[5]]);
    if version != CONFIG_VERSION {
        return None;
    }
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
        *a = AxisCfg { ch, min, max, invert: ch_byte & 0x80 != 0 };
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

    let expected = u32::from_le_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]);
    if crc32(&data[..p]) != expected {
        return None;
    }
    Some((cfg, seq))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(ch: [u16; 16]) -> Channels {
        Channels { ch, last_age_ms: Some(10), packets: 1 }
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
        let m = Metrics { hid_hz: 1000, jitter_max_us: 120, missed_ticks: 0 };
        let s = status_json(&ch, &m, false);
        assert!(s.contains("\"type\":\"status\""));
        assert!(s.contains("\"link_active\":true"));
        assert!(s.contains("\"packets\":42"));
        assert!(!s.contains("channels"));
        let s = status_json(&ch, &m, true);
        assert!(s.contains("\"channels\":[1000"));
        assert!(s.ends_with("]}"));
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
        let s = config_json(&DEFAULT_CONFIG, 7);
        assert!(s.starts_with("{\"type\":\"config\""));
        assert!(s.contains("\"seq\":7"));
        assert!(s.contains("\"idx\":15"));
        assert!(s.ends_with("}]}"));
    }

    #[test]
    fn config_roundtrip() {
        let mut cfg = DEFAULT_CONFIG;
        cfg.axes[0].max = 1500;
        cfg.axes[0].invert = true;
        cfg.axes[5].ch = 9;
        cfg.buttons[0] = ButtonCfg { ch: 9, th: 1600 };
        cfg.deadband = 10;
        let bytes = encode_config(&cfg, 1234);
        let (back, seq) = decode_config(&bytes).expect("decode");
        assert_eq!(seq, 1234);
        assert_eq!(back, cfg);
    }

    #[test]
    fn config_rejects_corruption() {
        let bytes = encode_config(&DEFAULT_CONFIG, 1);
        for i in 0..CONFIG_BYTES {
            let mut bad = bytes;
            bad[i] ^= 0x01;
            assert!(decode_config(&bad).is_none(), "byte {i} corruption accepted");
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
    fn passthrough_baud_parsing() {
        assert_eq!(parse_passthrough_baud("serialpassthrough"), Ok(420_000));
        assert_eq!(parse_passthrough_baud("serialpassthrough 0"), Ok(420_000));
        // Single token = baud (upstream ignored it, our CLI documents it).
        assert_eq!(parse_passthrough_baud("serialpassthrough 115200"), Ok(115200));
        // Betaflight CLI style: last token is the baud.
        assert_eq!(parse_passthrough_baud("serialpassthrough 0 420000"), Ok(420_000));
        assert_eq!(parse_passthrough_baud("serialpassthrough 1 230400"), Ok(230_400));
        assert_eq!(parse_passthrough_baud("serialpassthrough 50"), Err("bad baud"));
        assert_eq!(parse_passthrough_baud("serialpassthrough nope"), Err("bad baud"));
        assert_eq!(parse_passthrough_baud("serialpassthrough 0 nope"), Err("bad baud"));
        assert_eq!(parse_passthrough_baud("serialpassthrough 0 99999999"), Err("bad baud"));
    }

    #[test]
    fn status_led_patterns_match_upstream() {
        let green = scale_led(LedColor { r: 0, g: 255, b: 0 }, LED_BRIGHTNESS);
        let cyan = scale_led(LedColor { r: 0, g: 255, b: 255 }, LED_BRIGHTNESS);
        let red = scale_led(LedColor { r: 255, g: 0, b: 0 }, LED_BRIGHTNESS);
        let orange = scale_led(LedColor { r: 255, g: 100, b: 0 }, LED_BRIGHTNESS);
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
}
