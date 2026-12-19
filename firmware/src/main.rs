//! CRSF -> USB HID gamepad — independent Rust fork (embassy / RP2040).
//!
//! This is a separate fork, not a new upstream version:
//!   * composite USB: CDC-ACM CLI + HID gamepad (6x16-bit axes, 32 buttons)
//!   * CRSF parsing via the `crsf` crate, single writer, no mutex/timeout dance
//!   * timer-driven 1 kHz HID cadence, measured jitter, protocol-correct failsafe
//!   * config (axes/buttons/deadband/PT1 smoothing) persisted in the last two flash sectors
//!   * CLI compatible with the companion app: status/channels/map/config/save
//!   * `serialpassthrough` raw bridge for ELRS/Betaflight configurator workflows
//!   * status LEDs: WS2812 on GP16 (upstream colors/brightness) + GP25 link LED
//!
//! Pure logic lives in `crsf-core` and is unit-tested on the host.

#![no_std]
#![no_main]

use core::cell::Cell;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crsf_core::{
    build_report_smoothed, config_json, cutoff_tenths, decode_config, encode_config, map_json,
    parse_passthrough_baud, status_json, status_led_color, Channels, Config, LedColor, Metrics,
    Smoother, CUTOFF_MAX_HZ, CUTOFF_MIN_HZ, DEFAULT_CONFIG, PROTO,
};
use defmt::{info, trace, warn};
use embassy_executor::Spawner;
use embassy_futures::select::{select, select3, Either, Either3};
use embassy_rp::bind_interrupts;
use embassy_rp::dma::InterruptHandler as DmaInterruptHandler;
use embassy_rp::flash::{Blocking, Flash, ERASE_SIZE};
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH0, FLASH, PIO0, UART0, USB};
use embassy_rp::pio::{InterruptHandler as PioInterruptHandler, Pio};
use embassy_rp::pio_programs::ws2812::{Grb, PioWs2812, PioWs2812Program};
use embassy_rp::uart::{self, BufferedInterruptHandler, BufferedUart};
use embassy_rp::usb::{Driver, InterruptHandler as UsbInterruptHandler};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use embassy_usb::class::cdc_acm::{CdcAcmClass, State as CdcState};
use embassy_usb::class::hid::{
    Config as HidConfig, HidBootProtocol, HidSubclass, HidWriter, State as HidState,
};
use embassy_usb::{Builder, Config as UsbConfig, UsbDevice};
use static_cell::StaticCell;
use smart_leds::RGB8;
use {defmt_rtt as _, panic_probe as _};

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => UsbInterruptHandler<USB>;
    UART0_IRQ => BufferedInterruptHandler<UART0>;
    PIO0_IRQ_0 => PioInterruptHandler<PIO0>;
    DMA_IRQ_0 => DmaInterruptHandler<DMA_CH0>;
});

const CRSF_BAUD: u32 = 420_000;
const FLASH_SIZE: usize = 2 * 1024 * 1024;
/// Last two 4 KiB sectors of the 2 MiB flash are reserved for config.
const CFG_SECTOR_A: u32 = 0x1F_E000;
const CFG_SECTOR_B: u32 = 0x1F_F000;

/// Passthrough: reboot back to gamepad mode after this long without any byte
/// (only once at least one byte has been exchanged), same watchdog as upstream.
const PT_IDLE_REBOOT_MS: u64 = 5000;

type CfgFlash = Flash<'static, FLASH, Blocking, FLASH_SIZE>;

/// HID report descriptor: 6 axes x 16 bit, 32 buttons, no report ID.
/// Wire format = 6 * i16 LE + u32 LE = 16 bytes.
const REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x05, // Usage (Game Pad)
    0xA1, 0x01, // Collection (Application)
    0x05, 0x01, //   Usage Page (Generic Desktop)
    0x09, 0x30, //   Usage (X)
    0x09, 0x31, //   Usage (Y)
    0x09, 0x32, //   Usage (Z)
    0x09, 0x33, //   Usage (Rx)
    0x09, 0x34, //   Usage (Ry)
    0x09, 0x35, //   Usage (Rz)
    0x16, 0x01, 0x80, //   Logical Minimum (-32767)
    0x26, 0xFF, 0x7F, //   Logical Maximum (32767)
    0x95, 0x06, //   Report Count (6)
    0x75, 0x10, //   Report Size (16)
    0x81, 0x02, //   Input (Data, Var, Abs)
    0x05, 0x09, //   Usage Page (Button)
    0x19, 0x01, //   Usage Minimum (1)
    0x29, 0x20, //   Usage Maximum (32)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x01, //   Logical Maximum (1)
    0x95, 0x20, //   Report Count (32)
    0x75, 0x01, //   Report Size (1)
    0x81, 0x02, //   Input (Data, Var, Abs)
    0xC0, // End Collection
];

// ---------------------------------------------------------------------------
// Shared state: one writer (crsf task), many readers. Single critical section,
// no async mutex, no data race.
// ---------------------------------------------------------------------------

static CHANNELS: Mutex<CriticalSectionRawMutex, Cell<Channels>> =
    Mutex::new(Cell::new(Channels::new()));
static CONFIG: Mutex<CriticalSectionRawMutex, Cell<Config>> =
    Mutex::new(Cell::new(DEFAULT_CONFIG));
static CONFIG_SEQ: AtomicU32 = AtomicU32::new(0);

static HID_HZ: AtomicU32 = AtomicU32::new(0);
static HID_JITTER_MAX_US: AtomicU32 = AtomicU32::new(0);
static HID_MISSED_TICKS: AtomicU32 = AtomicU32::new(0);

fn metrics() -> Metrics {
    Metrics {
        hid_hz: HID_HZ.load(Ordering::Relaxed),
        jitter_max_us: HID_JITTER_MAX_US.load(Ordering::Relaxed),
        missed_ticks: HID_MISSED_TICKS.load(Ordering::Relaxed),
    }
}

fn config() -> Config {
    CONFIG.lock(|cell| cell.get())
}

fn set_config(cfg: Config) {
    CONFIG.lock(|cell| cell.set(cfg));
}

// ---------------------------------------------------------------------------
// Config persistence: two alternating sectors, CRC-protected record
// ---------------------------------------------------------------------------

#[repr(align(4))]
struct AlignedBuf([u8; 128]);

fn read_slot(flash: &mut CfgFlash, sector: u32) -> Option<(Config, u32)> {
    let mut buf = AlignedBuf([0u8; 128]);
    flash.blocking_read(sector, &mut buf.0).ok()?;
    decode_config(&buf.0)
}

fn load_config(flash: &mut CfgFlash) -> (Config, u32) {
    match (read_slot(flash, CFG_SECTOR_A), read_slot(flash, CFG_SECTOR_B)) {
        (Some(a), Some(b)) => {
            if a.1 >= b.1 {
                a
            } else {
                b
            }
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => (DEFAULT_CONFIG, 0),
    }
}

fn save_config(flash: &mut CfgFlash, cfg: &Config, seq: u32) -> Result<u32, ()> {
    let new_seq = seq.wrapping_add(1);
    // Alternate sectors so a failed save never destroys the last good record.
    let target = if new_seq & 1 == 1 { CFG_SECTOR_A } else { CFG_SECTOR_B };
    flash
        .blocking_erase(target, target + ERASE_SIZE as u32)
        .map_err(|_| ())?;
    let bytes = encode_config(cfg, new_seq);
    flash.blocking_write(target, &bytes).map_err(|_| ())?;

    // Read back and verify before reporting success.
    let mut back = AlignedBuf([0u8; 128]);
    flash.blocking_read(target, &mut back.0).map_err(|_| ())?;
    match decode_config(&back.0) {
        Some((read_back, read_seq)) if read_seq == new_seq && read_back == *cfg => Ok(new_seq),
        _ => Err(()),
    }
}

// ---------------------------------------------------------------------------
// CRSF / UART: gamepad mode parses CRSF; passthrough mode pumps raw bytes
// ---------------------------------------------------------------------------

/// One CDC/USB-FS-sized chunk travelling through the passthrough channels.
#[derive(Clone, Copy)]
struct Chunk {
    len: u8,
    data: [u8; 64],
}

impl Chunk {
    fn new(bytes: &[u8]) -> Self {
        let mut data = [0u8; 64];
        let len = bytes.len().min(data.len());
        data[..len].copy_from_slice(&bytes[..len]);
        Self { len: len as u8, data }
    }

    fn bytes(&self) -> &[u8] {
        &self.data[..self.len as usize]
    }
}

/// CDC -> UART byte chunks (filled by the CLI task, drained by `uart_task`).
static TO_UART: Channel<CriticalSectionRawMutex, Chunk, 8> = Channel::new();
/// UART -> CDC byte chunks (filled by `uart_task`, drained by the CLI task).
static TO_CDC: Channel<CriticalSectionRawMutex, Chunk, 8> = Channel::new();
/// `cli_task` -> `uart_task`: switch the UART to raw passthrough at this baud.
static ENTER_PT: Signal<CriticalSectionRawMutex, u32> = Signal::new();
/// Set once passthrough is entered; reset only by the MCU reboot that exits it.
static PT_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Reboot without waiting for USB to settle; the device comes back in gamepad mode.
async fn reboot_to_gamepad() -> ! {
    Timer::after_millis(20).await;
    cortex_m::peripheral::SCB::sys_reset();
}

/// Raw bidirectional bridge between CDC and UART (ELRS/Betaflight configurator
/// style serial passthrough). Runs until idle timeout / host disconnect, then
/// reboots back into gamepad mode. Never returns.
async fn run_passthrough(uart: &mut BufferedUart, baud: u32) -> ! {
    use embedded_io_async::{Read as _, ReadReady as _, Write as _};

    info!("passthrough: uart at {} baud", baud);
    uart.set_baudrate(baud);

    // Drop bytes still buffered from the CRSF stream before the switch.
    let mut drain = [0u8; 64];
    loop {
        match uart.read_ready() {
            Ok(true) => {
                if !matches!(uart.read(&mut drain).await, Ok(n) if n > 0) {
                    break;
                }
            }
            _ => break,
        }
    }

    enum Event {
        Uart(Result<usize, uart::Error>),
        Cdc(Chunk),
        Idle,
    }

    let mut rx_buf = [0u8; 64];
    let mut last_data: Option<Instant> = None;
    loop {
        let ev = match last_data {
            Some(t) => {
                let deadline = t + Duration::from_millis(PT_IDLE_REBOOT_MS);
                match select3(
                    uart.read(&mut rx_buf),
                    TO_UART.receive(),
                    Timer::at(deadline),
                )
                .await
                {
                    Either3::First(r) => Event::Uart(r),
                    Either3::Second(c) => Event::Cdc(c),
                    Either3::Third(()) => Event::Idle,
                }
            }
            None => match select(uart.read(&mut rx_buf), TO_UART.receive()).await {
                Either::First(r) => Event::Uart(r),
                Either::Second(c) => Event::Cdc(c),
            },
        };

        match ev {
            Event::Uart(Ok(0)) => {}
            Event::Uart(Ok(n)) => {
                last_data = Some(Instant::now());
                TO_CDC.send(Chunk::new(&rx_buf[..n])).await;
            }
            Event::Uart(Err(_)) => {
                // Framing/break/overrun: ignore; the next read starts clean.
                Timer::after_millis(1).await;
            }
            Event::Cdc(chunk) => {
                last_data = Some(Instant::now());
                if uart.write_all(chunk.bytes()).await.is_err() {
                    warn!("passthrough: uart tx error");
                }
            }
            Event::Idle => {
                info!(
                    "passthrough: idle for {} ms, rebooting to gamepad",
                    PT_IDLE_REBOOT_MS
                );
                reboot_to_gamepad().await;
            }
        }
    }
}

#[embassy_executor::task]
async fn uart_task(mut uart: BufferedUart) -> ! {
    let mut parser = crsf::PacketParser::<256>::new();
    let mut buf = [0u8; 64];
    let mut frames: u32 = 0;

    loop {
        let ev = select(
            embedded_io_async::Read::read(&mut uart, &mut buf),
            ENTER_PT.wait(),
        )
        .await;
        let n = match ev {
            Either::First(Ok(0)) => {
                Timer::after_millis(1).await;
                continue;
            }
            Either::First(Ok(n)) => n,
            Either::First(Err(_)) => {
                warn!("uart error");
                Timer::after_millis(10).await;
                continue;
            }
            Either::Second(baud) => run_passthrough(&mut uart, baud).await,
        };

        parser.push_bytes(&buf[..n]);
        while let Some(res) = parser.next_packet() {
            match res {
                Ok((_dest, crsf::Packet::RcChannels(rc))) => {
                    frames = frames.wrapping_add(1);
                    let now_ms = (Instant::now().as_millis() & 0xFFFF_FFFF) as u32;
                    LAST_PACKET_MS.store(now_ms, Ordering::Relaxed);
                    CHANNELS.lock(|cell| {
                        let mut snap = cell.get();
                        snap.ch = rc.0;
                        snap.packets = snap.packets.wrapping_add(1);
                        cell.set(snap);
                    });
                    if frames % 1000 == 0 {
                        info!("crsf: {} frames, ch0={}", frames, rc.0[0]);
                    }
                }
                Ok(_) => {}
                Err(_) => trace!("crsf parse error"),
            }
        }
    }
}

// Time is sampled in the HID task; store receive timestamp in ms.
static LAST_PACKET_MS: AtomicU32 = AtomicU32::new(0xFFFF_FFFF);

/// One consistent snapshot for both HID and CLI: channels + current link age.
fn snapshot() -> Channels {
    let mut snap = CHANNELS.lock(|cell| cell.get());
    let rx_ms = LAST_PACKET_MS.load(Ordering::Relaxed);
    if rx_ms == 0xFFFF_FFFF {
        snap.last_age_ms = None;
    } else {
        let now_ms = (Instant::now().as_millis() & 0xFFFF_FFFF) as u32;
        snap.last_age_ms = Some(now_ms.wrapping_sub(rx_ms) as u64);
    }
    snap
}

// ---------------------------------------------------------------------------
// HID: 1 kHz timer-driven reports + failsafe + jitter metrics
// ---------------------------------------------------------------------------

#[embassy_executor::task]
async fn hid_task(mut hid: HidWriter<'static, Driver<'static, USB>, 16>) -> ! {
    let mut next = Instant::now();
    let mut last = Instant::now();
    let mut window_start = Instant::now();
    let mut window_count: u32 = 0;
    let mut window_jitter: u32 = 0;
    let mut window_missed: u32 = 0;
    let mut smoother = Smoother::new();

    loop {
        next += Duration::from_millis(1);
        Timer::at(next).await;

        let now = Instant::now();
        let dt_us = (now - last).as_micros() as u32;
        let dt_s = dt_us as f32 / 1_000_000.0;
        last = now;
        if dt_us > 1500 {
            window_missed += 1;
        }
        window_jitter = window_jitter.max(dt_us);

        let snap = snapshot();
        let cfg = config();
        let report = build_report_smoothed(&snap, &cfg, &mut smoother, dt_s);

        if hid.write(&report).await.is_ok() {
            window_count += 1;
        }

        if now - window_start >= Duration::from_secs(1) {
            HID_HZ.store(window_count, Ordering::Relaxed);
            HID_JITTER_MAX_US.store(window_jitter, Ordering::Relaxed);
            HID_MISSED_TICKS.store(window_missed, Ordering::Relaxed);
            info!(
                "hid: {} Hz, max jitter {} us, missed {}",
                window_count, window_jitter, window_missed
            );
            window_count = 0;
            window_jitter = 0;
            window_missed = 0;
            window_start = now;
        }
    }
}

// ---------------------------------------------------------------------------
// Status LEDs: WS2812 on GP16 (upstream colors) + plain LED on GP25
// ---------------------------------------------------------------------------

/// Polls status at 100 Hz and writes the WS2812 only when the dimmed color
/// changes. Blink phases come from uptime, so timing does not accumulate drift.
/// Colors: passthrough orange 150 ms blink, failsafe red 500 ms blink, active
/// link green, or cyan while PT1 smoothing is enabled; brightness 40, GRB.
#[embassy_executor::task]
async fn led_task(
    mut ws2812: PioWs2812<'static, PIO0, 0, 1, Grb>,
    mut led25: Output<'static>,
) -> ! {
    let mut last: Option<LedColor> = None;
    loop {
        let now_ms = (Instant::now().as_millis() & 0xFFFF_FFFF) as u32;
        let active = snapshot().is_active();
        let color = status_led_color(
            PT_ACTIVE.load(Ordering::Relaxed),
            active,
            config().smoothing,
            now_ms,
        );
        if last != Some(color) {
            let px = [RGB8 { r: color.r, g: color.g, b: color.b }];
            ws2812.write(&px).await;
            last = Some(color);
        }
        // Keep the on-board Pico LED as a simple link indicator.
        if active {
            led25.set_high();
        } else {
            led25.set_low();
        }
        Timer::after_millis(10).await;
    }
}

// ---------------------------------------------------------------------------
// CLI over CDC-ACM: same text/JSON commands the companion app sends
// ---------------------------------------------------------------------------

/// CDC is packet-oriented on this stack: `write_packet` accepts at most one
/// 64-byte USB FS packet per call, so a reply must be split into chunks.
async fn reply(cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>, s: &str) {
    for chunk in s.as_bytes().chunks(64) {
        if cdc.write_packet(chunk).await.is_err() {
            break;
        }
    }
}

async fn reply_error(cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>, msg: &str) {
    let mut s: heapless::String<192> = heapless::String::new();
    let _ = write!(s, "{{\"type\":\"error\",\"msg\":\"{}\"}}\n", msg);
    reply(cdc, s.as_str()).await;
}

/// Raw byte bridge once passthrough has been requested: CDC -> `TO_UART`,
/// `TO_CDC` -> CDC. Reboots back to gamepad mode on host disconnect, DTR drop
/// or USB error. Never returns (the UART task owns the idle watchdog).
async fn passthrough_bridge(cdc: CdcAcmClass<'static, Driver<'static, USB>>) -> ! {
    let (mut sender, mut receiver, control) = cdc.split_with_control();
    let mut buf = [0u8; 64];
    let mut saw_data = false;
    let mut dtr_seen = control.dtr();
    info!("passthrough: CDC bridge active (dtr={})", dtr_seen);

    loop {
        let ev = select3(
            receiver.read_packet(&mut buf),
            TO_CDC.receive(),
            control.control_changed(),
        )
        .await;
        match ev {
            Either3::First(Ok(n)) => {
                if n > 0 {
                    saw_data = true;
                    TO_UART.send(Chunk::new(&buf[..n])).await;
                }
            }
            Either3::First(Err(_)) => {
                info!("passthrough: CDC read error, rebooting to gamepad");
                reboot_to_gamepad().await;
            }
            Either3::Second(chunk) => {
                if sender.write_packet(chunk.bytes()).await.is_err() {
                    info!("passthrough: CDC write error, rebooting to gamepad");
                    reboot_to_gamepad().await;
                }
            }
            Either3::Third(()) => {
                let dtr = control.dtr();
                if dtr_seen && !dtr && saw_data {
                    info!("passthrough: host dropped DTR, rebooting to gamepad");
                    reboot_to_gamepad().await;
                }
                if dtr {
                    dtr_seen = true;
                }
            }
        }
    }
}

fn parse_cutoff(value: &str) -> Result<f32, &'static str> {
    let v: f32 = value.parse().map_err(|_| "bad cutoff")?;
    if !v.is_finite() || !(CUTOFF_MIN_HZ..=CUTOFF_MAX_HZ).contains(&v) {
        return Err("bad cutoff");
    }
    Ok(v)
}

fn parse_switch(value: &str) -> Result<bool, &'static str> {
    match value {
        "1" | "on" | "true" => Ok(true),
        "0" | "off" | "false" => Ok(false),
        _ => Err("bad smoothing"),
    }
}

fn apply_set(line: &str) -> Result<(), &'static str> {
    let mut it = line.split_whitespace();
    let _ = it.next(); // "app"
    let _ = it.next(); // "set"
    let mut cfg = config();
    match (it.next(), it.next()) {
        (Some("axis"), Some(idx)) => {
            let i: usize = idx.parse().map_err(|_| "bad axis index")?;
            if i >= 6 {
                return Err("bad axis index");
            }
            let field = it.next().ok_or("missing axis field")?;
            let value: i32 = it.next().ok_or("missing value")?.parse().map_err(|_| "bad value")?;
            match field {
                "ch" => {
                    if !(0..16).contains(&value) {
                        return Err("bad channel");
                    }
                    cfg.axes[i].ch = value as usize;
                }
                "min" => {
                    if !(0..=2047).contains(&value) {
                        return Err("bad min");
                    }
                    cfg.axes[i].min = value as u16;
                }
                "max" => {
                    if !(0..=2047).contains(&value) {
                        return Err("bad max");
                    }
                    cfg.axes[i].max = value as u16;
                }
                "invert" => cfg.axes[i].invert = value != 0,
                _ => return Err("bad axis field"),
            }
            if cfg.axes[i].min >= cfg.axes[i].max {
                return Err("min must be < max");
            }
        }
        (Some("button"), Some(idx)) => {
            let i: usize = idx.parse().map_err(|_| "bad button index")?;
            if i >= 16 {
                return Err("bad button index");
            }
            let field = it.next().ok_or("missing button field")?;
            let value: i32 = it.next().ok_or("missing value")?.parse().map_err(|_| "bad value")?;
            match field {
                "ch" => {
                    if !(0..16).contains(&value) {
                        return Err("bad channel");
                    }
                    cfg.buttons[i].ch = value as usize;
                }
                "th" => {
                    if !(0..=2047).contains(&value) {
                        return Err("bad threshold");
                    }
                    cfg.buttons[i].th = value as u16;
                }
                _ => return Err("bad button field"),
            }
        }
        (Some("deadband"), Some(value)) => {
            let v: u16 = value.parse().map_err(|_| "bad value")?;
            if v > 1000 {
                return Err("bad deadband");
            }
            cfg.deadband = v;
        }
        (Some("smoothing"), Some(value)) => {
            cfg.smoothing = parse_switch(value)?;
        }
        (Some("cutoff"), Some(value)) => {
            cfg.cutoff_hz = parse_cutoff(value)?;
        }
        _ => return Err("bad set command"),
    }
    set_config(cfg);
    Ok(())
}

async fn handle_line(
    cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>,
    line: &str,
    flash: &mut CfgFlash,
) {
    match line {
        "app ping" => reply(cdc, "{\"type\":\"pong\"}\n").await,
        "app get proto" => {
            let mut s: heapless::String<96> = heapless::String::new();
            let _ = write!(s, "{{\"type\":\"proto\",\"version\":\"{}\"}}\n", PROTO);
            reply(cdc, s.as_str()).await
        }
        "app get status" | "app get telemetry" | "status" => {
            let snap = snapshot();
            let cfg = config();
            let s = status_json(&snap, &metrics(), &cfg, false);
            reply(cdc, s.as_str()).await
        }
        "app get channels" => {
            let snap = snapshot();
            let cfg = config();
            let s = status_json(&snap, &metrics(), &cfg, true);
            reply(cdc, s.as_str()).await
        }
        "app get map" => {
            let s = map_json(&config());
            reply(cdc, s.as_str()).await
        }
        "app get config" => {
            let s = config_json(&config(), CONFIG_SEQ.load(Ordering::Relaxed));
            reply(cdc, s.as_str()).await
        }
        "app save" => {
            let cfg = config();
            let seq = CONFIG_SEQ.load(Ordering::Relaxed);
            match save_config(flash, &cfg, seq) {
                Ok(new_seq) => {
                    CONFIG_SEQ.store(new_seq, Ordering::Relaxed);
                    let mut s: heapless::String<96> = heapless::String::new();
                    let _ = write!(s, "{{\"type\":\"ok\",\"saved\":true,\"seq\":{}}}\n", new_seq);
                    reply(cdc, s.as_str()).await
                }
                Err(_) => reply_error(cdc, "flash_write_failed").await,
            }
        }
        "app reset" => {
            set_config(DEFAULT_CONFIG);
            reply(cdc, "{\"type\":\"ok\",\"reset\":true}\n").await
        }
        "app reboot" | "reboot" => {
            reply(cdc, "{\"type\":\"ok\",\"rebooting\":true}\n").await;
            Timer::after_millis(50).await;
            cortex_m::peripheral::SCB::sys_reset();
        }
        "dfu" | "bootloader" => {
            reply(cdc, "{\"type\":\"ok\",\"msg\":\"rebooting_to_bootloader\"}\n").await;
            Timer::after_millis(50).await;
            embassy_rp::rom_data::reset_to_usb_boot(0, 0);
        }
        "version" => reply(cdc, "Betaflight / RP2040-CRSF-RS (fork) 0.2.0\r\n").await,
        "set smoothing on" => {
            let mut cfg = config();
            cfg.smoothing = true;
            set_config(cfg);
            reply(cdc, "Smoothing: ON\r\n").await
        }
        "set smoothing off" => {
            let mut cfg = config();
            cfg.smoothing = false;
            set_config(cfg);
            reply(cdc, "Smoothing: OFF\r\n").await
        }
        _ if line.starts_with("set smoothing ") => reply_error(cdc, "bad smoothing").await,
        _ if line.starts_with("set cutoff ") => {
            let value = line["set cutoff ".len()..].trim();
            match parse_cutoff(value) {
                Ok(cutoff) => {
                    let mut cfg = config();
                    cfg.cutoff_hz = cutoff;
                    set_config(cfg);
                    let mut s: heapless::String<64> = heapless::String::new();
                    let tenths = cutoff_tenths(cutoff);
                    let _ = write!(s, "Cutoff: {}.{} Hz\r\n", tenths / 10, tenths % 10);
                    reply(cdc, s.as_str()).await
                }
                Err(msg) => reply_error(cdc, msg).await,
            }
        }
        "exit" => reply(cdc, "{\"type\":\"error\",\"msg\":\"not_in_fork\"}\n").await,
        _ if line.starts_with("app set ") => match apply_set(line) {
            Ok(()) => reply(cdc, "{\"type\":\"ok\"}\n").await,
            Err(msg) => reply_error(cdc, msg).await,
        },
        "" => {}
        other => {
            let mut s: heapless::String<192> = heapless::String::new();
            let _ = write!(
                s,
                "{{\"type\":\"error\",\"msg\":\"unknown\",\"cmd\":\"{}\"}}\n",
                other
            );
            reply(cdc, s.as_str()).await
        }
    }
}

#[embassy_executor::task]
async fn cli_task(
    mut cdc: CdcAcmClass<'static, Driver<'static, USB>>,
    mut flash: CfgFlash,
) -> ! {
    let mut line: heapless::String<256> = heapless::String::new();
    let mut buf = [0u8; 64];

    loop {
        cdc.wait_connection().await;
        info!("cdc: host connected");
        let n = match cdc.read_packet(&mut buf).await {
            Ok(n) => n,
            Err(_) => {
                Timer::after_millis(10).await;
                continue;
            }
        };
        for &b in &buf[..n] {
            match b {
                b'\r' | b'\n' => {
                    if !line.is_empty() {
                        if line.starts_with("serialpassthrough") {
                            match parse_passthrough_baud(line.as_str()) {
                                Ok(baud) => {
                                    // Same text as the C++ upstream so ELRS
                                    // Configurator's Betaflight passthrough flow works.
                                    reply(&mut cdc, "Entering Passthrough mode...\r\n").await;
                                    PT_ACTIVE.store(true, Ordering::Relaxed);
                                    ENTER_PT.signal(baud);
                                    passthrough_bridge(cdc).await;
                                }
                                Err(msg) => reply_error(&mut cdc, msg).await,
                            }
                        } else {
                            handle_line(&mut cdc, line.as_str(), &mut flash).await;
                        }
                        line.clear();
                    }
                }
                b if line.len() < line.capacity() => {
                    let _ = line.push(b as char);
                }
                _ => {}
            }
        }
    }
}

// ---------------------------------------------------------------------------
// USB device: CDC + HID composite
// ---------------------------------------------------------------------------

#[embassy_executor::task]
async fn usb_task(mut usb: UsbDevice<'static, Driver<'static, USB>>) -> ! {
    usb.run().await
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    info!("crsf gamepad rs (fork) booting");

    // --- config from flash (last two sectors) ---
    let mut flash = Flash::<_, Blocking, FLASH_SIZE>::new_blocking(p.FLASH);
    let (cfg, seq) = load_config(&mut flash);
    set_config(cfg);
    CONFIG_SEQ.store(seq, Ordering::Relaxed);
    info!(
        "config: seq={} deadband={} smoothing={}",
        seq, cfg.deadband, cfg.smoothing
    );

    // --- USB: composite CDC (CLI) + HID (gamepad) ---
    let driver = Driver::new(p.USB, Irqs);

    let mut usb_cfg = UsbConfig::new(0x1209, 0x0001);
    usb_cfg.manufacturer = Some("RaspELRS");
    usb_cfg.product = Some("CRSF Gamepad RS (fork)");
    usb_cfg.serial_number = Some("FORK0001");
    usb_cfg.max_power = 100;
    usb_cfg.max_packet_size_0 = 64;
    usb_cfg.composite_with_iads = true;

    static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();

    let mut builder = Builder::new(
        driver,
        usb_cfg,
        CONFIG_DESC.init([0; 256]),
        BOS_DESC.init([0; 256]),
        &mut [],
        CONTROL_BUF.init([0; 64]),
    );

    static CDC_STATE: StaticCell<CdcState> = StaticCell::new();
    let cdc = CdcAcmClass::new(&mut builder, CDC_STATE.init(CdcState::new()), 64);

    static HID_STATE: StaticCell<HidState> = StaticCell::new();
    let hid = HidWriter::<_, 16>::new(
        &mut builder,
        HID_STATE.init(HidState::new()),
        HidConfig {
            report_descriptor: REPORT_DESCRIPTOR,
            request_handler: None,
            poll_ms: 1,
            max_packet_size: 64,
            hid_subclass: HidSubclass::No,
            hid_boot_protocol: HidBootProtocol::None,
        },
    );

    let usb = builder.build();
    spawner.spawn(defmt::unwrap!(usb_task(usb)));
    spawner.spawn(defmt::unwrap!(cli_task(cdc, flash)));

    // --- CRSF UART: GP0 = TX, GP1 = RX ---
    let mut uart_cfg = uart::Config::default();
    uart_cfg.baudrate = CRSF_BAUD;
    // TX needs room for full-speed passthrough bursts; RX already holds 1 KiB.
    static TX_BUF: StaticCell<[u8; 256]> = StaticCell::new();
    static RX_BUF: StaticCell<[u8; 1024]> = StaticCell::new();
    let uart = BufferedUart::new(
        p.UART0,
        p.PIN_0,
        p.PIN_1,
        Irqs,
        TX_BUF.init([0; 256]),
        RX_BUF.init([0; 1024]),
        uart_cfg,
    );

    spawner.spawn(defmt::unwrap!(uart_task(uart)));

    // --- status LEDs: WS2812 on GP16 (upstream pin) + plain LED on GP25 ---
    let Pio { mut common, sm0, .. } = Pio::new(p.PIO0, Irqs);
    let ws2812_program = PioWs2812Program::new(&mut common);
    let ws2812 = PioWs2812::new(&mut common, sm0, p.DMA_CH0, Irqs, p.PIN_16, &ws2812_program);
    let led = Output::new(p.PIN_25, Level::Low);
    spawner.spawn(defmt::unwrap!(led_task(ws2812, led)));
    spawner.spawn(defmt::unwrap!(hid_task(hid)));

    loop {
        Timer::after_secs(60).await;
        let snap = CHANNELS.lock(|cell| cell.get());
        info!("alive: {} crsf packets total", snap.packets);
    }
}
