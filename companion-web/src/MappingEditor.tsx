import React, { useRef } from "react";
import type { AxisMapping, ButtonMapping } from "./types";
import {
  AXIS_COUNT,
  AXIS_LIMIT_MAX,
  AXIS_LIMIT_MIN,
  AXIS_NAMES,
  AXIS_ROLES,
  BUTTON_COUNT,
  BUTTON_TH_MAX,
  BUTTON_TH_MIN,
  CRSF_CHANNEL_MAX,
  CRSF_CHANNEL_MIN,
  MAPPING_PRESETS,
  serializeMapFile,
} from "./protocol";

interface MappingEditorProps {
  axes: AxisMapping[];
  buttons: ButtonMapping[];
  channels: number[];
  errors: string[];
  canSend: boolean;
  busy: boolean;
  isFork: boolean;
  protoLabel: string | null;
  onAxesChange: (axes: AxisMapping[]) => void;
  onButtonsChange: (buttons: ButtonMapping[]) => void;
  onApply: () => void;
  onReload: () => void;
  onDefaults: () => void;
  /** Apply an axis channel preset in the editor (calibration and buttons kept). */
  onPreset: (presetId: string) => void;
  /** Import an exported/`app get map` JSON file into the editor. */
  onImportText: (text: string) => void;
}

/**
 * Axis + button mapping editor. `Apply mapping` sends one compact
 * `app set map <json>` command (the device validates, applies live and
 * auto-saves); inputs are validated locally with the same rules.
 */
export const MappingEditor: React.FC<MappingEditorProps> = ({
  axes,
  buttons,
  channels,
  errors,
  canSend,
  busy,
  isFork,
  protoLabel,
  onAxesChange,
  onButtonsChange,
  onApply,
  onReload,
  onDefaults,
  onPreset,
  onImportText,
}) => {
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const updateAxis = (i: number, patch: Partial<AxisMapping>) => {
    const next = axes.map((a, idx) => (idx === i ? { ...a, ...patch } : { ...a }));
    onAxesChange(next);
  };

  const updateButton = (i: number, patch: Partial<ButtonMapping>) => {
    const next = buttons.map((b, idx) => (idx === i ? { ...b, ...patch } : { ...b }));
    onButtonsChange(next);
  };

  const exportMap = () => {
    const text = serializeMapFile(axes, buttons);
    const blob = new Blob([text], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = "crsf-gamepad-map.json";
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
  };

  const importMapFile = (event: React.ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = ""; // allow picking the same file again
    if (!file) return;
    void file
      .text()
      .then((text) => onImportText(text))
      .catch(() => onImportText(""));
  };

  return (
    <div className="mapping">
      <div className="presetRow">
        <span className="presetLabel">Axis presets:</span>
        {MAPPING_PRESETS.map((preset) => (
          <button
            key={preset.id}
            type="button"
            onClick={() => onPreset(preset.id)}
            title={`${preset.description} Updates the editor only; click Apply mapping to save.`}
          >
            {preset.name}
          </button>
        ))}
        <span className="hint">
          Presets set the 6 axis channels in the editor (calibration and buttons are kept); click{" "}
          <strong>Apply mapping</strong> to save.
        </span>
      </div>
      <div className="mappingCols">
        <div>
          <h3>Axes</h3>
          <p className="hint">
            Channel index: 0 = CH1 … 15 = CH16. Calibration limits {AXIS_LIMIT_MIN}–{AXIS_LIMIT_MAX}, min
            must be less than max.
          </p>
          <div className="axisHeader">
            <span>Axis</span>
            <span>CH</span>
            <span>Min</span>
            <span>Max</span>
            <span title="Capture current channel value as Min">Min</span>
            <span title="Capture current channel value as Max">Max</span>
            <span>Inv</span>
          </div>
          {Array.from({ length: AXIS_COUNT }, (_, i) => {
            const mapping = axes[i] ?? {
              ch: i,
              min: CRSF_CHANNEL_MIN,
              max: CRSF_CHANNEL_MAX,
              invert: false,
            };
            const currentMin = mapping.min ?? CRSF_CHANNEL_MIN;
            const currentMax = mapping.max ?? CRSF_CHANNEL_MAX;
            const captured = channels[mapping.ch] ?? CRSF_CHANNEL_MIN;
            return (
              <div className="axisRow" key={i}>
                <span className="axisName" title={AXIS_ROLES[i]}>
                  {AXIS_NAMES[i]}
                  <small>{AXIS_ROLES[i]}</small>
                </span>
                <input
                  type="number"
                  min={0}
                  max={15}
                  step={1}
                  value={mapping.ch}
                  onChange={(e) => updateAxis(i, { ch: Number(e.target.value) })}
                  aria-label={`${AXIS_NAMES[i]} channel`}
                />
                <input
                  type="number"
                  min={AXIS_LIMIT_MIN}
                  max={AXIS_LIMIT_MAX}
                  step={1}
                  value={currentMin}
                  onChange={(e) => updateAxis(i, { min: Number(e.target.value) })}
                  aria-label={`${AXIS_NAMES[i]} min`}
                />
                <input
                  type="number"
                  min={AXIS_LIMIT_MIN}
                  max={AXIS_LIMIT_MAX}
                  step={1}
                  value={currentMax}
                  onChange={(e) => updateAxis(i, { max: Number(e.target.value) })}
                  aria-label={`${AXIS_NAMES[i]} max`}
                />
                <button
                  type="button"
                  className="btnMin"
                  onClick={() => updateAxis(i, { min: captured })}
                  title={`Capture Min from CH${mapping.ch + 1} (current raw: ${captured})`}
                >
                  M
                </button>
                <button
                  type="button"
                  className="btnMax"
                  onClick={() => updateAxis(i, { max: captured })}
                  title={`Capture Max from CH${mapping.ch + 1} (current raw: ${captured})`}
                >
                  X
                </button>
                <input
                  type="checkbox"
                  checked={!!mapping.invert}
                  onChange={(e) => updateAxis(i, { invert: e.target.checked })}
                  aria-label={`${AXIS_NAMES[i]} invert`}
                />
              </div>
            );
          })}
        </div>
        <div>
          <h3>Buttons</h3>
          <p className="hint">
            {BUTTON_COUNT} buttons, channel 0–15, threshold {BUTTON_TH_MIN}–{BUTTON_TH_MAX} (pressed when
            raw channel &gt; threshold).
          </p>
          <div className="buttonsTable">
            <div className="buttonHeader">
              <span>Btn</span>
              <span>CH</span>
              <span>Thr</span>
            </div>
            {Array.from({ length: BUTTON_COUNT }, (_, i) => {
              const b = buttons[i] ?? { idx: i, ch: 6 + (i % 10), th: 1500 };
              return (
                <div className="buttonRow" key={i}>
                  <span>B{i + 1}</span>
                  <input
                    type="number"
                    min={0}
                    max={15}
                    step={1}
                    value={b.ch}
                    onChange={(e) => updateButton(i, { ch: Number(e.target.value) })}
                    aria-label={`B${i + 1} channel`}
                  />
                  <input
                    type="number"
                    min={BUTTON_TH_MIN}
                    max={BUTTON_TH_MAX}
                    step={10}
                    value={b.th}
                    onChange={(e) => updateButton(i, { th: Number(e.target.value) })}
                    aria-label={`B${i + 1} threshold`}
                  />
                </div>
              );
            })}
          </div>
        </div>
      </div>

      {errors.length > 0 && (
        <ul className="errors" role="alert">
          {errors.map((err, i) => (
            <li key={i}>{err}</li>
          ))}
        </ul>
      )}

      {canSend && !isFork && (
        <p className="hint warn">
          Connected firmware reports protocol {protoLabel ?? "?"}. Upstream C++ truncates CLI lines at 256
          bytes, so the bulk mapping payload is rejected with <code>bad_map_json</code>; use fork firmware
          0.2.0-fork or newer for <code>app set map</code>.
        </p>
      )}

      <div className="actions">
        <button type="button" className="primary" onClick={onApply} disabled={!canSend || busy}>
          Apply mapping
        </button>
        <button type="button" onClick={onReload} disabled={!canSend || busy}>
          Reload from device
        </button>
        <button type="button" onClick={onDefaults} disabled={!canSend || busy}>
          Reset axes/buttons to defaults
        </button>
        <button
          type="button"
          onClick={exportMap}
          title="Download the current editor mapping as crsf-gamepad-map.json"
        >
          Export JSON
        </button>
        <button
          type="button"
          onClick={() => fileInputRef.current?.click()}
          title="Load a map JSON file (export format or the app get map reply) into the editor"
        >
          Import JSON
        </button>
        <input
          ref={fileInputRef}
          type="file"
          accept="application/json,.json"
          onChange={importMapFile}
          style={{ display: "none" }}
          aria-label="Import map JSON file"
        />
      </div>
      <p className="hint">
        Apply sends one <code>app set map</code> command; the device validates the map, applies it live and
        saves it immediately (auto-save). Calibration is stored in raw CRSF counts (172..1811 default).
        Export/Import work on the editor state only; click <strong>Apply mapping</strong> to write it to the
        device.
      </p>
    </div>
  );
};
