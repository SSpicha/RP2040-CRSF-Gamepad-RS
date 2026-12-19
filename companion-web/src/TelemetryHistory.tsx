import React from "react";
import type { HistoryPoint } from "./protocol";
import { sparklinePoints } from "./protocol";

interface TelemetryHistoryProps {
  history: HistoryPoint[];
}

interface ChartProps {
  label: string;
  values: number[];
  format: (v: number) => string;
  className: string;
}

const Chart: React.FC<ChartProps> = ({ label, values, format, className }) => {
  const ready = values.length >= 2;
  const finite = values.filter((v) => Number.isFinite(v));
  const latest = finite.length > 0 ? finite[finite.length - 1] : null;
  const min = finite.length > 0 ? Math.min(...finite) : null;
  const max = finite.length > 0 ? Math.max(...finite) : null;
  return (
    <div className="sparkCard">
      <div className="sparkHead">
        <span className="sparkLabel">{label}</span>
        <span className="sparkValue">{latest === null ? "—" : format(latest)}</span>
      </div>
      {ready ? (
        <svg
          className="sparkSvg"
          viewBox="0 0 200 36"
          preserveAspectRatio="none"
          role="img"
          aria-label={`${label} history`}
        >
          <polyline className={`sparkline ${className}`} points={sparklinePoints(values)} />
        </svg>
      ) : (
        <div className="sparkEmpty">collecting…</div>
      )}
      <div className="sparkMeta">
        <span>{min === null ? "min —" : `min ${format(min)}`}</span>
        <span>{max === null ? "max —" : `max ${format(max)}`}</span>
      </div>
    </div>
  );
};

/** Sparkline history for link quality, RF LQ, RSSI and HID jitter. */
export const TelemetryHistory: React.FC<TelemetryHistoryProps> = ({ history }) => {
  if (history.length === 0) {
    return <p className="placeholder">Waiting for telemetry samples…</p>;
  }
  return (
    <div className="telemetryHistory">
      <h3 className="subhead">History (last {history.length} samples)</h3>
      <div className="sparkGrid">
        <Chart
          label="Link quality"
          values={history.map((p) => p.lq)}
          format={(v) => `${Math.round(v)}%`}
          className="lq"
        />
        <Chart
          label="RF LQ"
          values={history.map((p) => p.rfLq)}
          format={(v) => `${Math.round(v)}%`}
          className="rflq"
        />
        <Chart
          label="RF RSSI"
          values={history.map((p) => p.rssi)}
          format={(v) => `${Math.round(v)} dBm`}
          className="rssi"
        />
        <Chart
          label="HID jitter max"
          values={history.map((p) => p.jitterUs / 1000)}
          format={(v) => `${v.toFixed(2)} ms`}
          className="jitter"
        />
      </div>
    </div>
  );
};
