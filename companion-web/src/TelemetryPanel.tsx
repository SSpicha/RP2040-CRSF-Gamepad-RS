import React from "react";
import type { DeviceStatus } from "./types";
import { formatUptime, latencyTone, qualityTone, type Tone } from "./protocol";

interface TelemetryPanelProps {
  status: DeviceStatus | null;
  isFork: boolean;
}

interface MetricProps {
  label: string;
  value: React.ReactNode;
  tone?: Tone;
  title?: string;
  hint?: string;
}

const Metric: React.FC<MetricProps> = ({ label, value, tone = "neutral", title, hint }) => (
  <div className={`metricCard ${tone}`} title={title}>
    <div className="metricLabel">{label}</div>
    <div className="metricValue">{value}</div>
    {hint && <div className="metricHint">{hint}</div>}
  </div>
);

/** Telemetry cards for the 24 upstream status fields + the fork's extra metrics. */
export const TelemetryPanel: React.FC<TelemetryPanelProps> = ({ status, isFork }) => {
  if (!status) {
    return (
      <p className="placeholder">
        No telemetry yet. Connect to the device (telemetry streams on connect) or start demo mode.
      </p>
    );
  }

  const linkUp = !!status.link_active;
  const rfValid = !!status.rf_stats_valid;
  const packetAge = status.last_packet_age_ms ?? 0;
  const hidHz = status.hid_hz;
  const jitterUs = status.hid_jitter_max_us;
  const missed = status.hid_missed_ticks;
  const forkExtras = hidHz !== undefined || jitterUs !== undefined || missed !== undefined;

  return (
    <div className="telemetry">
      <h3 className="subhead">Link &amp; RF</h3>
      <div className="metricsGrid">
        <Metric
          label="Link quality"
          value={`${status.link_quality_pct ?? 0}%`}
          tone={linkUp ? qualityTone(status.link_quality_pct ?? 0, 80, 60) : "danger"}
          title="Upstream formula: RF LQ − age·0.02 when LinkStatistics are fresh, otherwise packet rate/2.5 − age·0.12"
        />
        <Metric
          label="RF LQ"
          value={`${status.rf_lq_pct ?? 0}%`}
          tone={rfValid ? qualityTone(status.rf_lq_pct ?? 0, 80, 60) : "muted"}
          hint={rfValid ? "LinkStatistics uplink LQ" : "no fresh LinkStatistics"}
        />
        <Metric
          label="RF RSSI"
          value={`${status.rf_uplink_rssi_dbm ?? 0} dBm`}
          tone={rfValid ? "neutral" : "muted"}
          hint="uplink RSSI 1"
        />
        <Metric
          label="RF SNR"
          value={`${status.rf_uplink_snr_db ?? 0} dB`}
          tone={rfValid ? "neutral" : "muted"}
          hint="uplink SNR"
        />
        <Metric
          label="Link"
          value={linkUp ? "UP" : "DOWN"}
          tone={linkUp ? "ok" : "danger"}
          hint={linkUp ? `last packet ${packetAge} ms ago` : "failsafe (no frames for 500 ms)"}
        />
        <Metric
          label="Packet rate"
          value={`${status.packet_rate_hz ?? 0} Hz`}
          hint="RC frames per second"
        />
        <Metric
          label="Last packet age"
          value={`${packetAge} ms`}
          tone={linkUp ? latencyTone(packetAge, 20, 60) : "danger"}
          hint={linkUp ? "age of the newest RC frame" : "reported as 501 while inactive"}
        />
        <Metric
          label="RF stats"
          value={rfValid ? "valid" : "none"}
          tone={rfValid ? "ok" : "muted"}
          hint={rfValid ? `age ${status.rf_stats_age_ms ?? 0} ms` : "LinkStatistics older than 2 s"}
        />
      </div>

      <h3 className="subhead">Runtime</h3>
      <div className="metricsGrid">
        <Metric label="Uptime" value={formatUptime(status.uptime_ms)} hint="since last reset" />
        <Metric
          label="Process avg / p95 / max"
          value={`${status.process_avg_us ?? 0} / ${status.process_p95_us ?? 0} / ${status.process_max_us ?? 0} µs`}
          title="Fork: snapshot + PT1 + HID report build; upstream: axis/button processing"
        />
        <Metric
          label="Loops 0 / 1"
          value={`${status.loop0_hz ?? 0} / ${status.loop1_hz ?? 0} Hz`}
          hint={isFork ? "HID tick / UART reads with data" : "core 0 loop / core 1 loop"}
        />
        <Metric
          label="Transport"
          value={`overflow ${status.transport_overflow ?? 0}`}
          tone={(status.transport_overflow ?? 0) === 0 ? "ok" : "warn"}
          hint={`max buffered ${status.transport_max_buffered ?? 0} B`}
        />
        <Metric
          label="Free memory"
          value={`${((status.mem_free ?? 0) / 1024).toFixed(1)} KiB`}
          hint={`${status.mem_free ?? 0} bytes${isFork ? " below stack (no heap)" : ""}`}
        />
        {forkExtras && (
          <>
            <Metric
              label="HID rate"
              value={hidHz !== undefined ? `${hidHz} Hz` : "—"}
              tone={hidHz !== undefined && hidHz >= 950 && hidHz <= 1050 ? "ok" : "warn"}
              hint="1 kHz timer-driven reports"
            />
            <Metric
              label="HID jitter max"
              value={jitterUs !== undefined ? `${(jitterUs / 1000).toFixed(2)} ms` : "—"}
              tone={jitterUs !== undefined ? latencyTone(jitterUs, 1500, 3000) : "muted"}
              hint={jitterUs !== undefined ? `${jitterUs} µs over last 1 s window` : undefined}
            />
            <Metric
              label="HID missed ticks"
              value={missed !== undefined ? `${missed}` : "—"}
              tone={missed === 0 ? "ok" : missed !== undefined ? "warn" : "muted"}
              hint="ticks > 1.5 ms late"
            />
            <Metric
              label="CRSF packets"
              value={status.packets !== undefined ? `${status.packets}` : "—"}
              hint="RC frames since boot"
            />
          </>
        )}
      </div>
    </div>
  );
};
