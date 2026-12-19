import React from "react";
import type { AxisMapping } from "./types";
import { CRSF_CHANNEL_CENTER, CRSF_CHANNEL_MAX, CRSF_CHANNEL_MIN } from "./protocol";

interface SvgProps {
  channels: number[];
  /** Axes in firmware order: 0=X(Roll), 1=Y(Pitch), 2=Z(Throttle), 3=RX(Yaw), 4=RY(AUX1), 5=RZ(AUX2). */
  axisMap: AxisMapping[];
  buttons: boolean[];
  /** Firmware deadband in raw CRSF counts (default 4, like the fork default). */
  deadband?: number;
  /** Radio stick layout for the schematic preview: 2 = throttle left, 1 = throttle right. */
  stickMode?: 1 | 2;
}

const btnPositions = [
  // 1-4 Action Buttons (Far Right)
  { x: 260, y: 75, label: "B1" }, // Bottom (A)
  { x: 275, y: 60, label: "B2" }, // Right (B)
  { x: 245, y: 60, label: "B3" }, // Left (X)
  { x: 260, y: 45, label: "B4" }, // Top (Y)

  // 5-8 D-Pad (Far Left)
  { x: 40, y: 75, label: "B5" }, // Down
  { x: 55, y: 60, label: "B6" }, // Right
  { x: 25, y: 60, label: "B7" }, // Left
  { x: 40, y: 45, label: "B8" }, // Up

  // 9-10 Select / Start (Near Center)
  { x: 130, y: 45, label: "B9" },
  { x: 170, y: 45, label: "B10" },

  // 11-12 Bumpers (Top)
  { x: 70, y: 22, label: "B11" },
  { x: 230, y: 22, label: "B12" },

  // 13-14 L3 / R3 (Below Sticks)
  { x: 95, y: 105, label: "B13" },
  { x: 205, y: 105, label: "B14" },

  // 15-16 Extras (Center Column)
  { x: 150, y: 35, label: "B15" },
  { x: 150, y: 55, label: "B16" },
];

const L_STICK_X = 95;
const L_STICK_Y = 70;
const R_STICK_X = 205;
const R_STICK_Y = 70;
const STICK_MAX_MOVE = 18;

/** Mirrors the firmware axis mapping: clamp to [min,max], deadband, scale, invert. */
export function scaledAxis(channels: number[], axisMap: AxisMapping[], idx: number, deadband: number): number {
  const mapping = axisMap[idx];
  if (!mapping) return 0;
  const rawValue = channels[mapping.ch] ?? CRSF_CHANNEL_CENTER;
  const min = mapping.min ?? CRSF_CHANNEL_MIN;
  const max = mapping.max ?? CRSF_CHANNEL_MAX;
  const center = (min + max) / 2;
  const raw = Math.max(min, Math.min(max, rawValue));
  let target = 0;
  if (Math.abs(raw - center) >= deadband) {
    if (raw >= center) {
      const span = max - center;
      target = span > 0 ? ((raw - center) * 32767) / span : 0;
    } else {
      const span = center - min;
      target = span > 0 ? ((raw - center) * 32767) / span : 0;
    }
  }
  const val = Math.max(-1, Math.min(1, target / 32767));
  return mapping.invert ? -val : val;
}

/** 0..1 position of an axis between its calibrated min and max (for AUX bars). */
export function scaledTrigger(channels: number[], axisMap: AxisMapping[], idx: number): number {
  const mapping = axisMap[idx];
  if (!mapping) return 0;
  const raw = channels[mapping.ch] ?? CRSF_CHANNEL_MIN;
  const min = mapping.min ?? CRSF_CHANNEL_MIN;
  const max = mapping.max ?? CRSF_CHANNEL_MAX;
  const span = max - min;
  const val = span > 0 ? (raw - min) / span : 0;
  const clamped = Math.max(0, Math.min(1, val));
  return mapping.invert ? 1 - clamped : clamped;
}

export const GamepadSvg: React.FC<SvgProps> = ({
  channels,
  axisMap,
  buttons,
  deadband = 4,
  stickMode = 2,
}) => {
  const roll = scaledAxis(channels, axisMap, 0, deadband);
  const pitch = scaledAxis(channels, axisMap, 1, deadband);
  const throttle = scaledAxis(channels, axisMap, 2, deadband);
  const yaw = scaledAxis(channels, axisMap, 3, deadband);
  const aux1 = scaledTrigger(channels, axisMap, 4);
  const aux2 = scaledTrigger(channels, axisMap, 5);

  // RC stick layout: Mode 2 = left stick Yaw/Throttle, right stick Roll/Pitch;
  // Mode 1 = left stick Yaw/Pitch, right stick Roll/Throttle.
  const lx = yaw;
  const ly = stickMode === 1 ? pitch : throttle;
  const rx = roll;
  const ry = stickMode === 1 ? throttle : pitch;
  const leftVertical = stickMode === 1 ? "Pitch" : "Throttle";
  const rightVertical = stickMode === 1 ? "Throttle" : "Pitch";

  return (
    <div className="gamepadPreview">
      <svg viewBox="0 0 300 124" className="gamepadSvg" role="img" aria-label="Gamepad live preview">
        {/* Gamepad body outline */}
        <path
          d="M70,20 L230,20 Q280,20 295,60 L285,100 Q270,115 230,110 L70,110 Q30,115 5,100 L5,60 Q20,20 70,20"
          fill="#1a1f26"
          stroke="#3a4454"
          strokeWidth="2.5"
        />

        {/* AUX1 / AUX2 bars (axes RY / RZ) */}
        <rect x="60" y="5" width="40" height="12" rx="3" fill="#0f131a" stroke="#2f3848" />
        <rect x="60" y="5" width={40 * aux1} height="12" rx="3" fill="#2e6ae6" />
        <text x="80" y="14" textAnchor="middle" fill="#fff" fontSize="7" fontWeight="bold" pointerEvents="none">
          AUX1
        </text>

        <rect x="200" y="5" width="40" height="12" rx="3" fill="#0f131a" stroke="#2f3848" />
        <rect x="200" y="5" width={40 * aux2} height="12" rx="3" fill="#ff9f1c" />
        <text x="220" y="14" textAnchor="middle" fill="#fff" fontSize="7" fontWeight="bold" pointerEvents="none">
          AUX2
        </text>

        {/* Stick zones */}
        <circle cx={L_STICK_X} cy={L_STICK_Y} r="25" fill="#0f131a" stroke="#2f3848" strokeWidth="1.5" />
        <circle cx={R_STICK_X} cy={R_STICK_Y} r="25" fill="#0f131a" stroke="#2f3848" strokeWidth="1.5" />

        {/* Stick caps */}
        <circle
          cx={L_STICK_X + lx * STICK_MAX_MOVE}
          cy={L_STICK_Y - ly * STICK_MAX_MOVE}
          r="10"
          fill="#2e6ae6"
          stroke="#fff"
          strokeWidth="0.5"
        />
        <circle
          cx={R_STICK_X + rx * STICK_MAX_MOVE}
          cy={R_STICK_Y - ry * STICK_MAX_MOVE}
          r="10"
          fill="#ff9f1c"
          stroke="#fff"
          strokeWidth="0.5"
        />

        {/* Buttons */}
        {btnPositions.map((pos, i) => (
          <g key={i}>
            <circle
              cx={pos.x}
              cy={pos.y}
              r="6"
              fill={buttons[i] ? "#00f5d4" : "#2f3848"}
              stroke={buttons[i] ? "#fff" : "#3a4454"}
              strokeWidth="1"
            />
            <text
              x={pos.x}
              y={pos.y + 2}
              textAnchor="middle"
              fill={buttons[i] ? "#000" : "#aaa"}
              fontSize="5"
              fontWeight="bold"
              pointerEvents="none"
            >
              {pos.label}
            </text>
          </g>
        ))}

        <text x={L_STICK_X} y="120" textAnchor="middle" fill="#aaa" fontSize="7" opacity="0.85">
          LS: Yaw / {leftVertical}
        </text>
        <text x={R_STICK_X} y="120" textAnchor="middle" fill="#aaa" fontSize="7" opacity="0.85">
          RS: Roll / {rightVertical}
        </text>
      </svg>
      <div className="gamepadFooter">
        <span style={{ color: "#7ea2ff" }}>AUX1: {Math.round(aux1 * 100)}%</span>
        <span style={{ color: "#ffbe63" }}>AUX2: {Math.round(aux2 * 100)}%</span>
      </div>
    </div>
  );
};
