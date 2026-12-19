import React from "react";
import type { AxisMapping } from "./types";
import {
  AXIS_COUNT,
  AXIS_NAMES,
  AXIS_ROLES,
  CALIBRATION_MIN_SPAN,
  applyCalibrationToAxes,
  calibrationSpan,
  type Calibration,
} from "./protocol";

interface CalibrationWizardProps {
  channels: number[];
  axes: AxisMapping[];
  calibration: Calibration | null;
  onStart: () => void;
  onCancel: () => void;
  onApply: () => void;
}

/**
 * Captures the live raw channel extremes per axis while the user moves every
 * stick/slider/switch through its range. `Use captured values` writes the
 * captured min/max into the mapping editor (Apply mapping still has to be
 * pressed to persist it on the device).
 */
export const CalibrationWizard: React.FC<CalibrationWizardProps> = ({
  channels,
  axes,
  calibration,
  onStart,
  onCancel,
  onApply,
}) => {
  const active = calibration !== null;
  const preview = calibration ? applyCalibrationToAxes(axes, calibration) : null;
  const ready = preview?.applied.length ?? 0;

  return (
    <div className="wizard">
      <div className="wizardHead">
        <div>
          <h3>Calibration wizard</h3>
          <p className="hint">
            Captures the live raw extremes of the 6 mapped axis channels. Start, move every axis
            (sticks, sliders, switches) through its full mechanical range, then click{" "}
            <strong>Use captured values</strong>: axes that moved at least {CALIBRATION_MIN_SPAN}{" "}
            counts get the captured min/max; the rest keep their current calibration. Click{" "}
            <strong>Apply mapping</strong> afterwards to save to the device.
          </p>
        </div>
        <div className="actions">
          {!active ? (
            <button type="button" className="primary" onClick={onStart}>
              Start calibration
            </button>
          ) : (
            <>
              <button type="button" onClick={onCancel}>
                Cancel
              </button>
              <button
                type="button"
                className="primary"
                onClick={onApply}
                disabled={ready === 0}
                title={
                  ready === 0
                    ? "Move at least one axis through a wider range first"
                    : "Write the captured min/max into the editor"
                }
              >
                Use captured values
              </button>
            </>
          )}
        </div>
      </div>

      {calibration && (
        <>
          <div className="calMeta">
            <span>Samples: {calibration.samples}</span>
            <span>
              Ready axes: {ready} / {AXIS_COUNT}
            </span>
            {preview && preview.skipped.length > 0 && (
              <span>Unchanged: {preview.skipped.map((i) => AXIS_NAMES[i]).join(", ")}</span>
            )}
          </div>
          <div className="calTable">
            <div className="calHeader">
              <span>Axis</span>
              <span>Channel</span>
              <span>Live raw</span>
              <span>Captured min</span>
              <span>Captured max</span>
              <span>Span</span>
            </div>
            {Array.from({ length: AXIS_COUNT }, (_, i) => {
              const a = axes[i] ?? { ch: i, min: 0, max: 2047, invert: false };
              const live = channels[a.ch];
              const hasSamples = calibration.samples > 0;
              const span = calibrationSpan(calibration, i);
              return (
                <div className="calRow" key={i}>
                  <span className="axisName" title={AXIS_ROLES[i]}>
                    {AXIS_NAMES[i]}
                    <small>{AXIS_ROLES[i]}</small>
                  </span>
                  <span className="mono">CH{a.ch + 1}</span>
                  <span className="mono">{typeof live === "number" ? live : "—"}</span>
                  <span className="mono">{hasSamples ? calibration.min[i] : "—"}</span>
                  <span className="mono">{hasSamples ? calibration.max[i] : "—"}</span>
                  <span className={`mono ${span >= CALIBRATION_MIN_SPAN ? "okSpan" : ""}`}>
                    {hasSamples ? span : "—"}
                  </span>
                </div>
              );
            })}
          </div>
        </>
      )}
    </div>
  );
};
