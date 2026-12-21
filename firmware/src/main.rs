//! CRSF -> USB HID gamepad — independent Rust fork (embassy / RP2040).
//!
//! This is a separate fork, not a new upstream version:
//!   * composite USB: CDC-ACM CLI + HID gamepad (6x16-bit axes, 32 buttons)
//!   * CRSF framing in `crsf-core` (RcChannelsPacked + LinkStatistics), single
//!     writer, no mutex/timeout dance; replaces the `crsf` 2.0.1 crate, whose
//!     parser popped 64 bytes per packet and dropped frames/stats after packet 1
//!   * timer-driven 1 kHz HID tick decoupled from USB IN writes (a sender task
//!     always transmits the newest report), measured jitter, protocol-correct failsafe
//!   * config (axes/buttons/deadband/PT1 smoothing) persisted in the last two flash sectors
//!   * CLI: fork-native JSON setters (`app set ...` + `app save`) and
//!     upstream-compatible commands (ack + auto-save): `app set map`, two/three
//!     argument `app set axis/button`, `app set defaults`, `app sub telemetry`,
//!     `app unsub`, `exit`, `get ...`, upstream-style extended `status`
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
    axis_targets, build_report_smoothed_cached, config_json, cutoff_tenths, decode_config,
    encode_config, map_json, parse_map_json, parse_passthrough_baud, reset_mapping, status_json,
    status_led_color, Channels, Config, ConfigLogPlan, ConfigLogPlanner, CrsfFrame, CrsfParser,
    LedColor, Metrics, RfStats, Smoother, BUTTON_HYSTERESIS_MAX, CONFIG_SLOTS_PER_SECTOR,
    CONFIG_SLOT_SIZE, CUTOFF_MAX_HZ, CUTOFF_MIN_HZ, DEFAULT_CONFIG, EXPO_MAX, FAILSAFE_MS_MAX,
    FAILSAFE_MS_MIN, PROFILE_CH_OFF, PROFILE_COUNT, PROTO,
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
use smart_leds::RGB8;
use static_cell::StaticCell;
use {defmt_rtt as _, panic_probe as _};

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => UsbInterruptHandler<USB>;
    UART0_IRQ => BufferedInterruptHandler<UART0>;
    PIO0_IRQ_0 => PioInterruptHandler<PIO0>;
    DMA_IRQ_0 => DmaInterruptHandler<DMA_CH0>;
});

const CRSF_BAUD: u32 = 420_000;
const FLASH_SIZE: usize = 2 * 1024 * 1024;
/// Last two 4 KiB sectors of the 2 MiB flash are reserved for the config log.
const CFG_SECTOR_A: u32 = 0x1F_E000;
const CFG_SECTOR_B: u32 = 0x1F_F000;
const _: () = assert!(ERASE_SIZE == CONFIG_SLOTS_PER_SECTOR * CONFIG_SLOT_SIZE);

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
static CONFIG: Mutex<CriticalSectionRawMutex, Cell<Config>> = Mutex::new(Cell::new(DEFAULT_CONFIG));
/// Bumped by every `set_config`; the 1 kHz HID tick caches the config and only
/// re-reads (under `CONFIG`'s critical section) when this epoch changes.
static CONFIG_EPOCH: AtomicU32 = AtomicU32::new(0);
static CONFIG_SEQ: AtomicU32 = AtomicU32::new(0);

static HID_HZ: AtomicU32 = AtomicU32::new(0);
static HID_JITTER_MAX_US: AtomicU32 = AtomicU32::new(0);
static HID_MISSED_TICKS: AtomicU32 = AtomicU32::new(0);
/// Latest HID report produced by the 1 kHz tick, consumed by the USB sender.
/// Only the newest report matters: if the host stops polling the IN endpoint,
/// intermediate reports are overwritten instead of stalling the tick.
static HID_REPORT: Signal<CriticalSectionRawMutex, [u8; 16]> = Signal::new();
/// HID reports successfully handed to the USB endpoint (sender task only).
static HID_REPORTS_SENT: AtomicU32 = AtomicU32::new(0);

// Upstream-compatible runtime metrics (atomically published by the tasks).
static PACKET_RATE_HZ: AtomicU32 = AtomicU32::new(0);
static LOOP0_HZ: AtomicU32 = AtomicU32::new(0);
static LOOP1_HZ: AtomicU32 = AtomicU32::new(0);
/// UART read iterations with data; sampled once per second by `hid_task`.
static LOOP1_COUNT: AtomicU32 = AtomicU32::new(0);
static PROCESS_AVG_US: AtomicU32 = AtomicU32::new(0);
static PROCESS_P95_US: AtomicU32 = AtomicU32::new(0);
static PROCESS_MAX_US: AtomicU32 = AtomicU32::new(0);
static TRANSPORT_OVERFLOW: AtomicU32 = AtomicU32::new(0);
static TRANSPORT_MAX_BUFFERED: AtomicU32 = AtomicU32::new(0);

/// Latest CRSF LinkStatistics (0x14) snapshot; `LAST_RF_MS` is the receive time.
static RF_RSSI: AtomicU32 = AtomicU32::new(0);
static RF_LQ: AtomicU32 = AtomicU32::new(0);
static RF_SNR: AtomicU32 = AtomicU32::new(0);
static LAST_RF_MS: AtomicU32 = AtomicU32::new(0xFFFF_FFFF);

extern "C" {
    /// Linker symbol: end of `.bss`, start of free RAM below the stack.
    static __ebss: u32;
}

/// Free RAM between `.bss` and the current main stack pointer. The fork has no
/// heap, so this is the closest equivalent of upstream's `getFreeHeap()`.
fn mem_free() -> u32 {
    let sp = cortex_m::register::msp::read();
    let bss_end = core::ptr::addr_of!(__ebss) as u32;
    sp.saturating_sub(bss_end)
}

fn metrics() -> Metrics {
    let now_ms = (Instant::now().as_millis() & 0xFFFF_FFFF) as u32;
    let rf_ms = LAST_RF_MS.load(Ordering::Acquire);
    let rf_age_ms = if rf_ms == 0xFFFF_FFFF {
        None
    } else {
        Some(now_ms.wrapping_sub(rf_ms) as u64)
    };
    Metrics {
        hid_hz: HID_HZ.load(Ordering::Relaxed),
        jitter_max_us: HID_JITTER_MAX_US.load(Ordering::Relaxed),
        missed_ticks: HID_MISSED_TICKS.load(Ordering::Relaxed),
        uptime_ms: now_ms,
        passthrough: PT_ACTIVE.load(Ordering::Relaxed),
        packet_rate_hz: PACKET_RATE_HZ.load(Ordering::Relaxed),
        rf: RfStats {
            rssi: RF_RSSI.load(Ordering::Relaxed) as u8,
            lq: RF_LQ.load(Ordering::Relaxed) as u8,
            snr: RF_SNR.load(Ordering::Relaxed) as u8 as i8,
            age_ms: rf_age_ms,
        },
        loop0_hz: LOOP0_HZ.load(Ordering::Relaxed),
        loop1_hz: LOOP1_HZ.load(Ordering::Relaxed),
        process_avg_us: PROCESS_AVG_US.load(Ordering::Relaxed),
        process_p95_us: PROCESS_P95_US.load(Ordering::Relaxed),
        process_max_us: PROCESS_MAX_US.load(Ordering::Relaxed),
        transport_overflow: TRANSPORT_OVERFLOW.load(Ordering::Relaxed),
        transport_max_buffered: TRANSPORT_MAX_BUFFERED.load(Ordering::Relaxed),
        mem_free: mem_free(),
    }
}

fn config() -> Config {
    CONFIG.lock(|cell| cell.get())
}

fn set_config(cfg: Config) {
    CONFIG.lock(|cell| cell.set(cfg));
    CONFIG_EPOCH.store(
        CONFIG_EPOCH.load(Ordering::Relaxed).wrapping_add(1),
        Ordering::Release,
    );
}

// ---------------------------------------------------------------------------
// Config persistence: append-only log in two 4 KiB sectors
// ---------------------------------------------------------------------------
//
// Each sector is a log of CONFIG_SLOTS_PER_SECTOR slots (CONFIG_SLOT_SIZE
// bytes) holding CRC32-protected records. A save normally only programs the
// next erased slot (page program, ~1 ms instead of a ~20 ms sector erase), so
// the 1 kHz HID tick barely notices it; the other sector is erased only when
// the active sector is full (once per 32 saves) while the newest record stays
// intact in the active sector. Records written by the previous single-record
// layout at offset 0 of a sector, and legacy v1 records, are still read. The
// planner lives in `crsf_core::ConfigLogPlanner` and is unit-tested on host.

#[repr(align(4))]
struct AlignedBuf([u8; CONFIG_SLOT_SIZE]);

/// Scan all slots of both config sectors and plan the next append.
fn scan_config_log(flash: &mut CfgFlash) -> ConfigLogPlan {
    let mut planner = ConfigLogPlanner::new();
    for (sector, base) in [CFG_SECTOR_A, CFG_SECTOR_B].into_iter().enumerate() {
        for slot in 0..CONFIG_SLOTS_PER_SECTOR {
            let mut buf = AlignedBuf([0u8; CONFIG_SLOT_SIZE]);
            let offset = base + (slot * CONFIG_SLOT_SIZE) as u32;
            if flash.blocking_read(offset, &mut buf.0).is_err() {
                continue;
            }
            planner.observe(sector as u8, slot, &buf.0);
        }
    }
    planner.finish()
}

fn load_config(flash: &mut CfgFlash) -> (Config, u32) {
    let plan = scan_config_log(flash);
    if plan.has_record {
        (plan.config, plan.seq)
    } else {
        (DEFAULT_CONFIG, 0)
    }
}

fn save_config(flash: &mut CfgFlash, cfg: &Config, seq: u32) -> Result<u32, ()> {
    // Scan fresh on every save so the append position always matches flash.
    let plan = scan_config_log(flash);
    let base_seq = if plan.has_record { plan.seq } else { seq };
    let new_seq = base_seq.wrapping_add(1);
    let target = match plan.write_sector {
        0 => CFG_SECTOR_A,
        _ => CFG_SECTOR_B,
    };
    if plan.erase_before_write {
        flash
            .blocking_erase(target, target + ERASE_SIZE as u32)
            .map_err(|_| ())?;
    }
    let bytes = encode_config(cfg, new_seq);
    let offset = target + (plan.write_slot * CONFIG_SLOT_SIZE) as u32;
    flash.blocking_write(offset, &bytes).map_err(|_| ())?;

    // Read back and verify before reporting success.
    let mut back = AlignedBuf([0u8; CONFIG_SLOT_SIZE]);
    flash.blocking_read(offset, &mut back.0).map_err(|_| ())?;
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
        Self {
            len: len as u8,
            data,
        }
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
    while let Ok(true) = uart.read_ready() {
        if !matches!(uart.read(&mut drain).await, Ok(n) if n > 0) {
            break;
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
    // In-fork CRSF framer (crsf-core): parses every frame in a UART read and
    // keeps LinkStatistics; the crsf 2.0.1 crate dropped bytes after packet 1.
    let mut parser = CrsfParser::new();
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
                TRANSPORT_OVERFLOW.store(
                    TRANSPORT_OVERFLOW.load(Ordering::Relaxed).wrapping_add(1),
                    Ordering::Relaxed,
                );
                Timer::after_millis(10).await;
                continue;
            }
            Either::Second(baud) => run_passthrough(&mut uart, baud).await,
        };

        // Upstream counts core1 loop iterations that drained UART data.
        LOOP1_COUNT.store(
            LOOP1_COUNT.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Relaxed,
        );
        let cur_max = TRANSPORT_MAX_BUFFERED.load(Ordering::Relaxed);
        if (n as u32) > cur_max {
            TRANSPORT_MAX_BUFFERED.store(n as u32, Ordering::Relaxed);
        }

        parser.push_bytes(&buf[..n]);
        while let Some(res) = parser.next_frame() {
            match res {
                Ok(CrsfFrame::RcChannels(ch)) => {
                    frames = frames.wrapping_add(1);
                    let now_ms = (Instant::now().as_millis() & 0xFFFF_FFFF) as u32;
                    LAST_PACKET_MS.store(now_ms, Ordering::Relaxed);
                    CHANNELS.lock(|cell| {
                        let mut snap = cell.get();
                        snap.ch = ch;
                        snap.packets = snap.packets.wrapping_add(1);
                        cell.set(snap);
                    });
                    if frames.is_multiple_of(1000) {
                        info!("crsf: {} frames, ch0={}", frames, ch[0]);
                    }
                }
                Ok(CrsfFrame::LinkStatistics { rssi, lq, snr }) => {
                    // Publish data before the timestamp (Release/Acquire pair in metrics()).
                    RF_RSSI.store(rssi as u32, Ordering::Relaxed);
                    RF_LQ.store(lq as u32, Ordering::Relaxed);
                    RF_SNR.store(snr as u8 as u32, Ordering::Relaxed);
                    let now_ms = (Instant::now().as_millis() & 0xFFFF_FFFF) as u32;
                    LAST_RF_MS.store(now_ms, Ordering::Release);
                }
                Ok(CrsfFrame::Other(_)) => {}
                Err(()) => trace!("crsf parse error"),
            }
        }
    }
}

// Time is sampled in the HID task; store receive timestamp in ms.
static LAST_PACKET_MS: AtomicU32 = AtomicU32::new(0xFFFF_FFFF);

/// One consistent snapshot for both HID and CLI: channels + current link age.
/// `now_ms` is the caller's already-sampled timestamp, so the 1 kHz tick does
/// not pay for an extra `Instant::now()` inside its measured processing path.
fn snapshot_at(now_ms: u32) -> Channels {
    let mut snap = CHANNELS.lock(|cell| cell.get());
    let rx_ms = LAST_PACKET_MS.load(Ordering::Relaxed);
    if rx_ms == 0xFFFF_FFFF {
        snap.last_age_ms = None;
    } else {
        snap.last_age_ms = Some(now_ms.wrapping_sub(rx_ms) as u64);
    }
    snap
}

fn snapshot() -> Channels {
    snapshot_at((Instant::now().as_millis() & 0xFFFF_FFFF) as u32)
}

// ---------------------------------------------------------------------------
// HID: 1 kHz timer-driven reports + failsafe + jitter metrics
// ---------------------------------------------------------------------------
//
// The 1 kHz tick (`hid_tick_task`) and the USB IN writes (`hid_sender_task`)
// are separate tasks. Writing a HID report on embassy-usb awaits the host
// polling the IN endpoint; if that lived in the tick loop, a slow host poll
// (boot, USB suspend, busy host) would delay the timer and show up as tick
// jitter. Now the tick only signals the newest report and keeps its 1 ms
// cadence; if the host is not polling, the sender waits while newer reports
// overwrite stale ones, so the host always receives the latest state.

#[embassy_executor::task]
async fn hid_sender_task(mut hid: HidWriter<'static, Driver<'static, USB>, 16>) -> ! {
    loop {
        let report = HID_REPORT.wait().await;
        if hid.write(&report).await.is_ok() {
            // Only this task increments the counter (single-threaded executor,
            // no await between load and store), so plain load/store is enough.
            let sent = HID_REPORTS_SENT.load(Ordering::Relaxed);
            HID_REPORTS_SENT.store(sent.wrapping_add(1), Ordering::Relaxed);
        }
    }
}

#[embassy_executor::task]
async fn hid_tick_task() -> ! {
    let mut next = Instant::now();
    let mut last = Instant::now();
    let mut window_start = Instant::now();
    let mut window_loops: u32 = 0;
    let mut window_jitter: u32 = 0;
    let mut window_missed: u32 = 0;
    let mut last_packets: u32 = 0;
    let mut process_samples = [0u32; 64];
    let mut process_idx: usize = 0;
    let mut process_count: usize = 0;
    let mut smoother = Smoother::new();
    let mut cfg = config();
    let mut cfg_epoch = CONFIG_EPOCH.load(Ordering::Acquire);
    // Axis mapping/expo only changes when a new CRSF frame arrives
    // (`snap.packets`) or the configuration changes (`cfg_epoch`), so cache the
    // 6 targets across the 1 kHz ticks; PT1 and hysteresis still run per tick.
    let mut targets = [0i16; 6];
    let mut targets_packets = u32::MAX;
    let mut targets_epoch = u32::MAX;

    loop {
        next += Duration::from_millis(1);
        Timer::at(next).await;

        let now = Instant::now();
        window_loops += 1;
        let dt_us = (now - last).as_micros() as u32;
        last = now;
        if dt_us > 1500 {
            window_missed += 1;
        }
        window_jitter = window_jitter.max(dt_us);

        // Refresh the cached config only after set_config bumped the epoch.
        let epoch = CONFIG_EPOCH.load(Ordering::Acquire);
        if epoch != cfg_epoch {
            cfg = config();
            cfg_epoch = epoch;
        }
        // The PT1 dt is only needed with smoothing enabled; skip the f32
        // conversion/division on the default integer-only path.
        let dt_s = if cfg.smoothing {
            dt_us as f32 / 1_000_000.0
        } else {
            0.0
        };

        // Upstream `process_*_us` measures the axis/button processing time per
        // sample; here it is snapshot + PT1 + HID report construction. The USB
        // write happens in `hid_sender_task`.
        let t0 = Instant::now();
        let snap = snapshot_at((now.as_millis() & 0xFFFF_FFFF) as u32);
        if snap.packets != targets_packets || cfg_epoch != targets_epoch {
            targets = axis_targets(&snap, &cfg);
            targets_packets = snap.packets;
            targets_epoch = cfg_epoch;
        }
        let report = build_report_smoothed_cached(&snap, &cfg, &targets, &mut smoother, dt_s);
        let proc_us = (Instant::now() - t0).as_micros() as u32;
        process_samples[process_idx] = proc_us;
        process_idx = (process_idx + 1) % process_samples.len();
        if process_count < process_samples.len() {
            process_count += 1;
        }
        HID_REPORT.signal(report);

        if now - window_start >= Duration::from_secs(1) {
            // Reports actually handed to USB during the window (load+store
            // without an await is atomic here: only the sender increments).
            let sent = HID_REPORTS_SENT.load(Ordering::Relaxed);
            HID_REPORTS_SENT.store(0, Ordering::Relaxed);
            HID_HZ.store(sent, Ordering::Relaxed);
            HID_JITTER_MAX_US.store(window_jitter, Ordering::Relaxed);
            HID_MISSED_TICKS.store(window_missed, Ordering::Relaxed);

            // Upstream-compatible runtime stats, refreshed once per second.
            PACKET_RATE_HZ.store(snap.packets.wrapping_sub(last_packets), Ordering::Relaxed);
            last_packets = snap.packets;
            LOOP0_HZ.store(window_loops, Ordering::Relaxed);
            LOOP1_HZ.store(LOOP1_COUNT.load(Ordering::Relaxed), Ordering::Relaxed);
            LOOP1_COUNT.store(0, Ordering::Relaxed);
            if process_count > 0 {
                let mut sorted = [0u32; 64];
                let mut sum: u32 = 0;
                let mut maxv: u32 = 0;
                for i in 0..process_count {
                    let v = process_samples[i];
                    sorted[i] = v;
                    sum = sum.wrapping_add(v);
                    if v > maxv {
                        maxv = v;
                    }
                }
                // Insertion sort of at most 64 small integers, once per second.
                for i in 1..process_count {
                    let v = sorted[i];
                    let mut j = i;
                    while j > 0 && sorted[j - 1] > v {
                        sorted[j] = sorted[j - 1];
                        j -= 1;
                    }
                    sorted[j] = v;
                }
                let p95_idx = (process_count - 1) * 95 / 100;
                PROCESS_AVG_US.store(sum / process_count as u32, Ordering::Relaxed);
                PROCESS_P95_US.store(sorted[p95_idx], Ordering::Relaxed);
                PROCESS_MAX_US.store(maxv, Ordering::Relaxed);
            }

            info!(
                "hid: {} Hz, max jitter {} us, missed {}",
                sent, window_jitter, window_missed
            );
            window_loops = 0;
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
        let cfg = config();
        let active = snapshot().is_active_with(cfg.failsafe_ms as u64);
        let color = status_led_color(
            PT_ACTIVE.load(Ordering::Relaxed),
            active,
            cfg.smoothing,
            now_ms,
        );
        if last != Some(color) {
            let px = [RGB8 {
                r: color.r,
                g: color.g,
                b: color.b,
            }];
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

/// Newline-terminated JSON reply; the companion app / Web Serial splits
/// incoming messages on `\n` (upstream uses `Serial.println`).
async fn reply_json(cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>, s: &str) {
    reply(cdc, s).await;
    reply(cdc, "\n").await;
}

async fn reply_error(cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>, msg: &str) {
    let mut s: heapless::String<192> = heapless::String::new();
    let _ = writeln!(s, "{{\"type\":\"error\",\"msg\":\"{}\"}}", msg);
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

fn parse_bool(value: &str, err: &'static str) -> Result<bool, &'static str> {
    match value {
        "1" | "on" | "true" => Ok(true),
        "0" | "off" | "false" => Ok(false),
        _ => Err(err),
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
            let value: i32 = it
                .next()
                .ok_or("missing value")?
                .parse()
                .map_err(|_| "bad value")?;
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
            let value: i32 = it
                .next()
                .ok_or("missing value")?
                .parse()
                .map_err(|_| "bad value")?;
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
        (Some("failsafe"), Some(value)) => {
            let v: i32 = value.parse().map_err(|_| "bad failsafe")?;
            if !(FAILSAFE_MS_MIN as i32..=FAILSAFE_MS_MAX as i32).contains(&v) {
                return Err("bad failsafe");
            }
            cfg.failsafe_ms = v as u16;
        }
        (Some("failsafe_hold"), Some(value)) => {
            cfg.failsafe_hold = parse_bool(value, "bad failsafe_hold")?;
        }
        (Some("hysteresis") | Some("button_hysteresis"), Some(value)) => {
            let v: i32 = value.parse().map_err(|_| "bad hysteresis")?;
            if !(0..=BUTTON_HYSTERESIS_MAX as i32).contains(&v) {
                return Err("bad hysteresis");
            }
            cfg.button_hysteresis = v as u16;
        }
        (Some("profile"), Some(value)) => {
            let v: i32 = value.parse().map_err(|_| "bad profile")?;
            if !(0..PROFILE_COUNT as i32).contains(&v) {
                return Err("bad profile");
            }
            cfg.profile = v as u8;
        }
        (Some("profile_ch"), Some(value)) => {
            let v: i32 = match value {
                "off" | "none" | "manual" => PROFILE_CH_OFF as i32,
                _ => value.parse().map_err(|_| "bad profile_ch")?,
            };
            if !(0..=PROFILE_CH_OFF as i32).contains(&v) {
                return Err("bad profile_ch");
            }
            cfg.profile_ch = v as u8;
        }
        (Some("profile_th"), Some(value)) => {
            let v: i32 = value.parse().map_err(|_| "bad profile_th")?;
            if !(0..=2047).contains(&v) {
                return Err("bad profile_th");
            }
            cfg.profile_th = v as u16;
        }
        (Some("expo"), Some(profile)) => {
            let p: usize = profile.parse().map_err(|_| "bad expo")?;
            let axis: usize = it
                .next()
                .ok_or("bad expo")?
                .parse()
                .map_err(|_| "bad expo")?;
            let v: i32 = it
                .next()
                .ok_or("bad expo")?
                .parse()
                .map_err(|_| "bad expo")?;
            if p >= PROFILE_COUNT || axis >= 6 || !(0..=EXPO_MAX as i32).contains(&v) {
                return Err("bad expo");
            }
            cfg.expo[p][axis] = v as u8;
        }
        _ => return Err("bad set command"),
    }
    set_config(cfg);
    Ok(())
}

/// Telemetry push subscription (`app sub telemetry <ms>` / `app unsub`).
struct TelemetrySub {
    interval_ms: Option<u32>,
    next: Option<Instant>,
}

impl TelemetrySub {
    fn clear(&mut self) {
        self.interval_ms = None;
        self.next = None;
    }
}

/// Apply an upstream-format mutation and persist it immediately (upstream CLI
/// commands auto-save; the fork's native `app set ...` keeps manual `app save`).
/// The mutation is atomic from the caller's point of view: if the flash write
/// fails, the RAM config is rolled back to the previous value and an error is
/// returned instead of leaving an unsaved change active.
async fn apply_and_save(
    cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>,
    flash: &mut CfgFlash,
    cfg: Config,
    ack: &str,
) {
    let previous = config();
    set_config(cfg);
    let seq = CONFIG_SEQ.load(Ordering::Relaxed);
    match save_config(flash, &cfg, seq) {
        Ok(new_seq) => {
            CONFIG_SEQ.store(new_seq, Ordering::Relaxed);
            reply(cdc, ack).await;
        }
        Err(_) => {
            set_config(previous);
            reply_error(cdc, "flash_write_failed").await;
        }
    }
}

fn is_native_axis_field(s: &str) -> bool {
    matches!(s, "ch" | "min" | "max" | "invert")
}

fn is_native_button_field(s: &str) -> bool {
    matches!(s, "ch" | "th")
}

/// Upstream `app set axis <idx> <ch>` (2 args) vs fork-native
/// `app set axis <idx> ch|min|max|invert <value>` (qualified field keyword).
async fn handle_set_axis(
    cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>,
    flash: &mut CfgFlash,
    line: &str,
) {
    let rest = &line["app set axis ".len()..];
    let mut it = rest.split_whitespace();
    let first = it.next();
    let second = it.next();
    if let (Some(idx_s), Some(second)) = (first, second) {
        if is_native_axis_field(second) {
            match apply_set(line) {
                Ok(()) => reply(cdc, "{\"type\":\"ok\"}\n").await,
                Err(msg) => reply_error(cdc, msg).await,
            }
            return;
        }
        // Upstream syntax: app set axis <idx> <ch>; auto-saves and acks.
        match (idx_s.parse::<i32>(), second.parse::<i32>()) {
            (Ok(idx), Ok(ch)) if (0..6).contains(&idx) && (0..16).contains(&ch) => {
                let mut cfg = config();
                cfg.axes[idx as usize].ch = ch as usize;
                apply_and_save(cdc, flash, cfg, "{\"type\":\"ack\",\"set\":\"axis\"}\n").await;
            }
            _ => reply_error(cdc, "invalid_axis_or_channel").await,
        }
    } else {
        reply_error(cdc, "bad_format").await;
    }
}

/// Upstream `app set button <idx> <ch> <th>` (3 args) vs fork-native
/// `app set button <idx> ch|th <value>` (qualified field keyword).
async fn handle_set_button(
    cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>,
    flash: &mut CfgFlash,
    line: &str,
) {
    let rest = &line["app set button ".len()..];
    let mut it = rest.split_whitespace();
    let first = it.next();
    let second = it.next();
    if let (Some(idx_s), Some(second)) = (first, second) {
        if is_native_button_field(second) {
            match apply_set(line) {
                Ok(()) => reply(cdc, "{\"type\":\"ok\"}\n").await,
                Err(msg) => reply_error(cdc, msg).await,
            }
            return;
        }
        let third = it.next();
        match third {
            None => reply_error(cdc, "bad_format").await,
            Some(th_s) => {
                // Upstream threshold range is 900..=1900 (narrower than the
                // fork-native `th` range of 0..=2047).
                match (
                    idx_s.parse::<i32>(),
                    second.parse::<i32>(),
                    th_s.parse::<i32>(),
                ) {
                    (Ok(idx), Ok(ch), Ok(th))
                        if (0..16).contains(&idx)
                            && (0..16).contains(&ch)
                            && (900..=1900).contains(&th) =>
                    {
                        let mut cfg = config();
                        cfg.buttons[idx as usize].ch = ch as usize;
                        cfg.buttons[idx as usize].th = th as u16;
                        apply_and_save(cdc, flash, cfg, "{\"type\":\"ack\",\"set\":\"button\"}\n")
                            .await;
                    }
                    _ => reply_error(cdc, "invalid_button_mapping").await,
                }
            }
        }
    } else {
        reply_error(cdc, "bad_format").await;
    }
}

async fn handle_line(
    cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>,
    line: &str,
    flash: &mut CfgFlash,
    sub: &mut TelemetrySub,
) {
    let line = line.trim();
    match line {
        "app ping" => reply(cdc, "{\"type\":\"pong\"}\n").await,
        "app get proto" => {
            let mut s: heapless::String<96> = heapless::String::new();
            let _ = writeln!(s, "{{\"type\":\"proto\",\"version\":\"{}\"}}", PROTO);
            reply(cdc, s.as_str()).await
        }
        "app get status" | "app get telemetry" | "status" => {
            let snap = snapshot();
            let cfg = config();
            let s = status_json(&snap, &metrics(), &cfg, false);
            reply_json(cdc, s.as_str()).await
        }
        "app get channels" => {
            let snap = snapshot();
            let cfg = config();
            let s = status_json(&snap, &metrics(), &cfg, true);
            reply_json(cdc, s.as_str()).await
        }
        "app get map" => {
            let s = map_json(&config());
            reply_json(cdc, s.as_str()).await
        }
        "app get config" => {
            let s = config_json(&config(), CONFIG_SEQ.load(Ordering::Relaxed));
            reply_json(cdc, s.as_str()).await
        }
        "app save" => {
            let cfg = config();
            let seq = CONFIG_SEQ.load(Ordering::Relaxed);
            match save_config(flash, &cfg, seq) {
                Ok(new_seq) => {
                    CONFIG_SEQ.store(new_seq, Ordering::Relaxed);
                    let mut s: heapless::String<96> = heapless::String::new();
                    let _ = writeln!(s, "{{\"type\":\"ok\",\"saved\":true,\"seq\":{}}}", new_seq);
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
            reply(
                cdc,
                "{\"type\":\"ok\",\"msg\":\"rebooting_to_bootloader\"}\n",
            )
            .await;
            Timer::after_millis(50).await;
            embassy_rp::rom_data::reset_to_usb_boot(0, 0);
        }
        "version" => reply(cdc, "Betaflight / RP2040-CRSF-RS (fork) 0.2.0\r\n").await,
        // Upstream: `exit` is an alias for `reboot` with plain text output.
        "exit" => {
            reply(cdc, "Rebooting...\r\n").await;
            Timer::after_millis(50).await;
            cortex_m::peripheral::SCB::sys_reset();
        }
        // Upstream CLI answers Betaflight-style `get <name>` queries in text.
        _ if line.starts_with("get ") => {
            if line.contains("serialrx_provider") {
                reply(cdc, "serialrx_provider = CRSF\r\n").await
            } else {
                reply(cdc, "OK\r\n").await
            }
        }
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
        // ---- upstream CLI compatibility (ack + immediate auto-save) ----
        _ if line.starts_with("app sub telemetry ") => {
            // Upstream parses with toInt() (garbage -> 0) and clamps 50..2000.
            let raw = line["app sub telemetry ".len()..].trim();
            let parsed: i64 = raw.parse().unwrap_or(0);
            let interval = parsed.clamp(50, 2000) as u32;
            sub.interval_ms = Some(interval);
            sub.next = Some(Instant::now());
            let mut s: heapless::String<96> = heapless::String::new();
            let _ = writeln!(
                s,
                "{{\"type\":\"ack\",\"stream\":\"telemetry\",\"interval_ms\":{}}}",
                interval
            );
            reply(cdc, s.as_str()).await
        }
        "app unsub" => {
            sub.clear();
            reply(cdc, "{\"type\":\"ack\",\"stream\":\"off\"}\n").await
        }
        "app set defaults" => {
            let mut cfg = config();
            reset_mapping(&mut cfg);
            apply_and_save(cdc, flash, cfg, "{\"type\":\"ack\",\"set\":\"defaults\"}\n").await
        }
        _ if line.starts_with("app set map ") => {
            let json = &line["app set map ".len()..];
            match parse_map_json(json, &config()) {
                Ok(cfg) => {
                    apply_and_save(cdc, flash, cfg, "{\"type\":\"ack\",\"set\":\"map\"}\n").await
                }
                Err(_) => reply_error(cdc, "bad_map_json").await,
            }
        }
        _ if line.starts_with("app set axis ") => handle_set_axis(cdc, flash, line).await,
        _ if line.starts_with("app set button ") => handle_set_button(cdc, flash, line).await,
        // ---- fork-native setters: JSON ok + explicit `app save` ----
        _ if line.starts_with("app set ") => match apply_set(line) {
            Ok(()) => reply(cdc, "{\"type\":\"ok\"}\n").await,
            Err(msg) => reply_error(cdc, msg).await,
        },
        "" => {}
        other => {
            let mut s: heapless::String<192> = heapless::String::new();
            let _ = writeln!(
                s,
                "{{\"type\":\"error\",\"msg\":\"unknown\",\"cmd\":\"{}\"}}",
                other
            );
            reply(cdc, s.as_str()).await
        }
    }
}

#[embassy_executor::task]
async fn cli_task(mut cdc: CdcAcmClass<'static, Driver<'static, USB>>, mut flash: CfgFlash) -> ! {
    // Upstream's old 256-byte cap (before v4.2.0) truncated companion
    // `app set map` payloads (~530 bytes); the fork buffer accepts the whole
    // compact map (upstream v4.2.0+ also uses 1024 bytes).
    let mut line: heapless::String<1024> = heapless::String::new();
    let mut buf = [0u8; 64];
    let mut sub = TelemetrySub {
        interval_ms: None,
        next: None,
    };

    loop {
        cdc.wait_connection().await;
        info!("cdc: host connected");
        sub.clear();
        line.clear();
        loop {
            // While telemetry is subscribed, wait for host input and the next
            // push deadline at the same time; otherwise block on host input.
            let pkt = if sub.interval_ms.is_some() {
                let deadline = sub.next.unwrap_or_else(Instant::now);
                match select(cdc.read_packet(&mut buf), Timer::at(deadline)).await {
                    Either::First(res) => Some(res),
                    Either::Second(()) => None,
                }
            } else {
                Some(cdc.read_packet(&mut buf).await)
            };
            let n = match pkt {
                None => {
                    // Push `status` including raw channels, like upstream's
                    // printJsonStatus(true) in gamepad mode.
                    let snap = snapshot();
                    let cfg = config();
                    let s = status_json(&snap, &metrics(), &cfg, true);
                    reply_json(&mut cdc, s.as_str()).await;
                    if let Some(ms) = sub.interval_ms {
                        sub.next = Some(Instant::now() + Duration::from_millis(ms as u64));
                    }
                    continue;
                }
                Some(Ok(n)) => n,
                Some(Err(_)) => {
                    Timer::after_millis(10).await;
                    break;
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
                                handle_line(&mut cdc, line.as_str(), &mut flash, &mut sub).await;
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
    let Pio {
        mut common, sm0, ..
    } = Pio::new(p.PIO0, Irqs);
    let ws2812_program = PioWs2812Program::new(&mut common);
    let ws2812 = PioWs2812::new(&mut common, sm0, p.DMA_CH0, Irqs, p.PIN_16, &ws2812_program);
    let led = Output::new(p.PIN_25, Level::Low);
    spawner.spawn(defmt::unwrap!(led_task(ws2812, led)));
    spawner.spawn(defmt::unwrap!(hid_sender_task(hid)));
    spawner.spawn(defmt::unwrap!(hid_tick_task()));

    loop {
        Timer::after_secs(60).await;
        let snap = CHANNELS.lock(|cell| cell.get());
        info!("alive: {} crsf packets total", snap.packets);
    }
}
