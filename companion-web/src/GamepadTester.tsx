import React, { useEffect, useState } from "react";

interface PadLike {
  index: number;
  id: string;
  connected: boolean;
  axes: readonly number[];
  buttons: readonly { pressed: boolean; value: number }[];
}

interface PadInfo {
  index: number;
  id: string;
  axes: number[];
  buttons: boolean[];
}

type GamepadNavigator = Navigator & { getGamepads?: () => Array<PadLike | null> };

function getRawPads(): Array<PadLike | null> {
  const nav = navigator as GamepadNavigator;
  if (typeof nav.getGamepads !== "function") return [];
  try {
    return Array.from(nav.getGamepads());
  } catch {
    return [];
  }
}

function readPads(): PadInfo[] {
  const out: PadInfo[] = [];
  for (const pad of getRawPads()) {
    if (!pad || !pad.connected) continue;
    out.push({
      index: pad.index,
      id: pad.id || `Gamepad ${pad.index}`,
      axes: Array.from(pad.axes, (v) => (Number.isFinite(v) ? v : 0)),
      buttons: Array.from(pad.buttons, (b) => b.pressed || b.value > 0.5),
    });
  }
  return out;
}

/**
 * End-to-end HID check inside the browser: the Gamepad API reports the
 * controller that Windows built from the Pico's HID reports. Chromium only
 * lists a gamepad after it has received input from it, so the panel asks the
 * user to press a button / move a stick once.
 */
export const GamepadTester: React.FC = () => {
  const supported =
    typeof navigator !== "undefined" &&
    typeof (navigator as GamepadNavigator).getGamepads === "function";
  const [pads, setPads] = useState<PadInfo[]>([]);
  const [selected, setSelected] = useState<number | null>(null);

  useEffect(() => {
    if (!supported) return;
    const update = () => setPads(readPads());
    update();
    const id = window.setInterval(update, 100);
    window.addEventListener("gamepadconnected", update);
    window.addEventListener("gamepaddisconnected", update);
    return () => {
      window.clearInterval(id);
      window.removeEventListener("gamepadconnected", update);
      window.removeEventListener("gamepaddisconnected", update);
    };
  }, [supported]);

  if (!supported) {
    return (
      <p className="hint">Gamepad API is not available in this browser (use desktop Chrome or Edge).</p>
    );
  }

  const pad = pads.find((p) => p.index === selected) ?? pads[0] ?? null;

  return (
    <div className="padTest">
      <p className="hint">
        Shows what the browser Gamepad API reports for controllers visible to Windows — the HID output of
        the Pico seen end to end. Chrome/Edge only lists a gamepad after receiving input from it: press a
        button or move a stick once while this page is open, then compare the values with the live preview
        above.
      </p>
      {pads.length === 0 ? (
        <p className="placeholder">
          No gamepad reported yet — press a button on the Pico&apos;s controller (or plug it in) and keep this
          page open.
        </p>
      ) : (
        <>
          <div className="padHead">
            <label className="fieldRow">
              <span>Gamepad</span>
              <select
                value={pad?.index ?? 0}
                onChange={(e) => setSelected(Number(e.target.value))}
              >
                {pads.map((p) => (
                  <option key={p.index} value={p.index}>
                    #{p.index} — {p.id}
                  </option>
                ))}
              </select>
            </label>
            <span className="hint">Detected: {pads.length} gamepad(s)</span>
          </div>
          {pad && (
            <>
              <div className="padAxes">
                {pad.axes.map((value, i) => {
                  const pct = Math.max(0, Math.min(100, ((value + 1) / 2) * 100));
                  return (
                    <div className="padAxisRow" key={i}>
                      <span className="mono">Axis {i}</span>
                      <div className="padBar">
                        <div className="padBarCenter" />
                        <div className="padBarFill" style={{ width: `${pct}%` }} />
                      </div>
                      <span className="mono">{value.toFixed(3)}</span>
                    </div>
                  );
                })}
              </div>
              <div className="padButtonsWrap">
                <span className="hint">Buttons ({pad.buttons.length}):</span>
                <div className="padButtons">
                  {pad.buttons.slice(0, 32).map((pressed, i) => (
                    <span
                      key={i}
                      className={`padBtn ${pressed ? "on" : ""}`}
                      title={`Button index ${i} (HID button ${i + 1})`}
                    >
                      {i + 1}
                    </span>
                  ))}
                </div>
              </div>
            </>
          )}
        </>
      )}
    </div>
  );
};
