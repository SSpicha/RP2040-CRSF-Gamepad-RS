import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { SerialService } from "./serialService";
import type {
  AckPayload,
  AxisMapping,
  ButtonMapping,
  DeviceStatus,
  ErrorPayload,
  IncomingMessage,
  MapPayload,
  OkPayload,
  ProtoPayload,
} from "./types";
import { CalibrationWizard } from "./CalibrationWizard";
import { GamepadSvg } from "./GamepadSvg";
import { GamepadTester } from "./GamepadTester";
import { MappingEditor } from "./MappingEditor";
import { TelemetryHistory } from "./TelemetryHistory";
import { TelemetryPanel } from "./TelemetryPanel";
import {
  AXIS_NAMES,
  AXIS_ROLES,
  CRSF_CHANNEL_MAX,
  CRSF_CHANNEL_MIN,
  DEFAULT_AXES,
  DEFAULT_BUTTONS,
  MAPPING_PRESETS,
  PROFILE_CH_OFF,
  PROFILE_COUNT,
  applyAxisPreset,
  applyCalibrationToAxes,
  buildMapPayload,
  clampNumber,
  cloneAxes,
  cloneButtons,
  demoFrame,
  formatCutoff,
  historyPoint,
  isForkProto,
  neutralChannels,
  newCalibration,
  observeCalibration,
  parseMapFile,
  pushHistory,
  validateExpoSettings,
  validateSettings,
  type Calibration,
  type HistoryPoint,
} from "./protocol";

const MAX_LOG_LINES = 200;
const TELEMETRY_CHOICES = [50, 100, 200, 500, 1000];
const DEMO_PROTO = "0.2.0-fork-demo";

type ActionMessage = { kind: "ok" | "error" | "info"; text: string } | null;

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function initialDemoMode(): boolean {
  if (typeof window === "undefined") return false;
  return new URLSearchParams(window.location.search).has("demo");
}

function expoDraftsFromStatus(st: DeviceStatus): string[][] {
  const from = (arr: number[] | undefined) =>
    Array.from({ length: 6 }, (_, i) => {
      const v = arr?.[i];
      return String(typeof v === "number" && Number.isFinite(v) ? v : 0);
    });
  return [from(st.expo0), from(st.expo1)].slice(0, PROFILE_COUNT);
}

function emptyExpoDrafts(): string[][] {
  return Array.from({ length: PROFILE_COUNT }, () => Array.from({ length: 6 }, () => "0"));
}

export function App() {
  const serialRef = useRef<SerialService>(new SerialService());

  const [connected, setConnected] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [connectionError, setConnectionError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [actionMessage, setActionMessage] = useState<ActionMessage>(null);

  const [protoVersion, setProtoVersion] = useState<string | null>(null);
  const [status, setStatus] = useState<DeviceStatus | null>(null);
  const [channels, setChannels] = useState<number[]>(neutralChannels);
  const [telemetryMs, setTelemetryMs] = useState(100);

  const [axisMap, setAxisMap] = useState<AxisMapping[]>(() => cloneAxes(DEFAULT_AXES));
  const [buttonMap, setButtonMap] = useState<ButtonMapping[]>(() => cloneButtons(DEFAULT_BUTTONS));
  const [mapErrors, setMapErrors] = useState<string[]>([]);

  // Calibration wizard: mutable ref updated at telemetry rate, state mirrors
  // it for rendering.
  const [calibration, setCalibration] = useState<Calibration | null>(null);
  const calibrationRef = useRef<Calibration | null>(null);
  const axisMapRef = useRef(axisMap);
  const [history, setHistory] = useState<HistoryPoint[]>([]);
  const [stickMode, setStickMode] = useState<1 | 2>(2);

  const [draftSmoothing, setDraftSmoothing] = useState(false);
  const [draftCutoff, setDraftCutoff] = useState("50.0");
  const [draftDeadband, setDraftDeadband] = useState("4");
  const [draftFailsafeMs, setDraftFailsafeMs] = useState("500");
  const [draftFailsafeHold, setDraftFailsafeHold] = useState(false);
  const [draftHysteresis, setDraftHysteresis] = useState("0");
  const [draftProfile, setDraftProfile] = useState("0");
  const [draftProfileCh, setDraftProfileCh] = useState("off");
  const [draftProfileTh, setDraftProfileTh] = useState("1500");
  const [draftExpo, setDraftExpo] = useState<string[][]>(emptyExpoDrafts);
  const settingsDirtyRef = useRef(false);

  const [demoMode, setDemoMode] = useState<boolean>(initialDemoMode);
  const demoStartRef = useRef<number>(Date.now());

  const [logs, setLogs] = useState<string[]>([]);
  const [autoscrollLogs, setAutoscrollLogs] = useState(true);
  const [commandText, setCommandText] = useState("");
  const logsRef = useRef<HTMLPreElement | null>(null);

  const appendLog = useCallback((line: string) => {
    const stamp = new Date().toLocaleTimeString([], { hour12: false });
    setLogs((prev) => [...prev.slice(-(MAX_LOG_LINES - 1)), `${stamp}  ${line}`]);
  }, []);

  const syncSettingsDrafts = useCallback((st: DeviceStatus) => {
    if (settingsDirtyRef.current) return;
    setDraftSmoothing(!!st.smoothing);
    setDraftCutoff(formatCutoff(st.cutoff_hz));
    setDraftDeadband(String(st.deadband ?? 4));
    setDraftFailsafeMs(String(st.failsafe_ms ?? 500));
    setDraftFailsafeHold(!!st.failsafe_hold);
    setDraftHysteresis(String(st.button_hysteresis ?? 0));
    setDraftProfile(String(st.profile ?? 0));
    setDraftProfileCh(
      st.profile_ch === undefined || st.profile_ch >= PROFILE_CH_OFF ? "off" : String(st.profile_ch),
    );
    setDraftProfileTh(String(st.profile_th ?? 1500));
    setDraftExpo(expoDraftsFromStatus(st));
  }, []);

  const applyMapState = useCallback((map: MapPayload) => {
    setAxisMap(cloneAxes(Array.isArray(map.axes) ? map.axes : []));
    setButtonMap(cloneButtons(Array.isArray(map.buttons) ? map.buttons : []));
    setMapErrors([]);
  }, []);

  const recordStatus = useCallback((st: DeviceStatus) => {
    setHistory((prev) => pushHistory(prev, historyPoint(st)));
  }, []);

  const onMessage = useCallback(
    (msg: IncomingMessage) => {
      switch (msg.type) {
        case "status": {
          const st = msg as DeviceStatus;
          setStatus(st);
          if (Array.isArray(st.channels) && st.channels.length === 16) {
            setChannels(st.channels);
          }
          recordStatus(st);
          syncSettingsDrafts(st);
          break;
        }
        case "map":
          applyMapState(msg as MapPayload);
          appendLog("mapping loaded from device");
          break;
        case "proto": {
          const version = String((msg as ProtoPayload).version ?? "");
          setProtoVersion(version);
          appendLog(`device protocol: ${version}`);
          break;
        }
        case "pong":
          break;
        case "line": {
          const raw = (msg as { raw?: unknown }).raw;
          if (typeof raw === "string" && raw && raw !== "#") appendLog(`<< ${raw}`);
          break;
        }
        case "parse_error":
          appendLog(`parse error: ${String((msg as { raw?: unknown }).raw ?? "")}`);
          break;
        case "error": {
          const err = msg as ErrorPayload;
          appendLog(`device error: ${err.msg ?? err.message ?? JSON.stringify(msg)}`);
          break;
        }
        case "ack":
        case "ok": {
          const compact = JSON.stringify(msg);
          appendLog(`<< ${compact.length > 400 ? `${compact.slice(0, 400)}…` : compact}`);
          break;
        }
        default: {
          const compact = JSON.stringify(msg);
          appendLog(`<< ${compact.length > 400 ? `${compact.slice(0, 400)}…` : compact}`);
        }
      }
    },
    [appendLog, applyMapState, recordStatus, syncSettingsDrafts],
  );

  const disconnectInternal = useCallback(
    async (silent: boolean) => {
      const svc = serialRef.current;
      if (svc.isConnected()) {
        try {
          await svc.send("app unsub");
        } catch {
          /* port may already be gone */
        }
      }
      try {
        await svc.disconnect();
      } catch {
        /* ignore */
      }
      busyRef.current = false;
      setBusy(false);
      setConnected(false);
      setConnecting(false);
      setStatus(null);
      setChannels(neutralChannels());
      setProtoVersion(null);
      setConnectionError(null);
      settingsDirtyRef.current = false;
      calibrationRef.current = null;
      setCalibration(null);
      setHistory([]);
      if (!silent) appendLog("Disconnected");
    },
    [appendLog],
  );

  const connect = async () => {
    if (connected || connecting || demoMode) return;
    setConnectionError(null);
    setActionMessage(null);
    setConnecting(true);
    setProtoVersion(null);
    setStatus(null);
    settingsDirtyRef.current = false;
    calibrationRef.current = null;
    setCalibration(null);
    setHistory([]);
    const svc = serialRef.current;
    try {
      await svc.connect(115200);
      appendLog("Connected (Web Serial, 115200 baud)");
      const onClosed = (reason: string) => {
        appendLog(`Connection closed: ${reason}`);
        busyRef.current = false;
        setBusy(false);
        setConnected(false);
        setConnecting(false);
        setStatus(null);
        setChannels(neutralChannels());
        setProtoVersion(null);
        settingsDirtyRef.current = false;
        calibrationRef.current = null;
        setCalibration(null);
        setHistory([]);
        void svc.disconnect().catch(() => {});
      };
      void svc
        .startReadLoop({
          onMessage,
          onStale: () => {
            appendLog("No data for 10 s — disconnecting.");
            void svc.disconnect().catch(() => {});
          },
          onClosed,
        })
        .catch((err: unknown) => appendLog(`Read loop error: ${errorText(err)}`));

      const proto = await svc.sendAndWait<ProtoPayload>(
        "app get proto",
        (m) => m.type === "proto",
        2000,
      );
      setProtoVersion(String(proto.version ?? ""));
      const map = await svc.sendAndWait<MapPayload>("app get map", (m) => m.type === "map", 2000);
      applyMapState(map);
      await svc.sendAndWait<AckPayload>(
        `app sub telemetry ${telemetryMs}`,
        (m) => m.type === "ack" && (m as AckPayload).stream === "telemetry",
        2000,
      );
      setConnected(true);
      setConnecting(false);
      setActionMessage({ kind: "ok", text: "Connected: telemetry stream active." });
    } catch (err) {
      const text = errorText(err);
      setConnectionError(text);
      appendLog(`Connect error: ${text}`);
      try {
        await svc.disconnect();
      } catch {
        /* ignore */
      }
      setConnected(false);
      setConnecting(false);
      setProtoVersion(null);
      setStatus(null);
    }
  };

  /** Send a command that ends with an ack/ok/line reply; device errors reject. */
  const expectReply = async (
    command: string,
    match: (m: IncomingMessage) => boolean,
    timeoutMs = 2000,
    label = command,
  ): Promise<IncomingMessage> => {
    const reply = await serialRef.current.sendAndWait(
      command,
      (m) => m.type === "error" || match(m),
      timeoutMs,
      label,
    );
    if (reply.type === "error") {
      const err = reply as ErrorPayload;
      throw new Error(`Device error: ${err.msg ?? err.message ?? "unknown"}`);
    }
    return reply;
  };

  const runAction = async (fn: () => Promise<string | void>) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    try {
      const text = await fn();
      if (text) {
        setActionMessage({ kind: "ok", text });
        appendLog(`OK: ${text}`);
      }
    } catch (err) {
      const text = errorText(err);
      setActionMessage({ kind: "error", text });
      appendLog(`ERROR: ${text}`);
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  const requireConnected = () => {
    if (!connected || demoMode) throw new Error("Not connected");
    return serialRef.current;
  };

  const reloadMap = async (svc: SerialService) => {
    const map = await svc.sendAndWait<MapPayload>("app get map", (m) => m.type === "map", 1500);
    applyMapState(map);
  };

  const changeTelemetryInterval = async (ms: number) => {
    if (busyRef.current) return;
    setTelemetryMs(ms);
    if (!connected || demoMode) return;
    await runAction(async () => {
      const svc = requireConnected();
      const ack = await svc.sendAndWait<AckPayload>(
        `app sub telemetry ${ms}`,
        (m) => m.type === "ack" && (m as AckPayload).stream === "telemetry",
        2000,
      );
      return `Telemetry interval: ${ack.interval_ms ?? ms} ms.`;
    });
  };

  const refreshChannels = async () => {
    await runAction(async () => {
      await requireConnected().send("app get channels");
      return "Requested a fresh channel snapshot.";
    });
  };

  const applyMap = async () => {
    const { json, errors } = buildMapPayload(axisMap, buttonMap);
    setMapErrors(errors);
    if (errors.length > 0) {
      setActionMessage({
        kind: "error",
        text: `Mapping has ${errors.length} validation error(s) — fix them before applying.`,
      });
      return;
    }
    await runAction(async () => {
      const svc = requireConnected();
      await expectReply(
        `app set map ${json}`,
        (m) => m.type === "ack" && (m as AckPayload).set === "map",
        2500,
        "app set map",
      );
      await reloadMap(svc);
      return `Mapping applied and saved to flash (${json.length}-byte payload).`;
    });
  };

  const onReloadMap = async () => {
    await runAction(async () => {
      const svc = requireConnected();
      await reloadMap(svc);
      return "Mapping reloaded from device.";
    });
  };

  const resetMappingDefaults = async () => {
    await runAction(async () => {
      const svc = requireConnected();
      await expectReply(
        "app set defaults",
        (m) => m.type === "ack" && (m as AckPayload).set === "defaults",
        2500,
      );
      await reloadMap(svc);
      return "Axes/buttons reset to defaults (calibration and filters kept).";
    });
  };

  // ---- calibration wizard (editor-side: captured min/max -> axisMap) ----

  const stopCalibration = () => {
    calibrationRef.current = null;
    setCalibration(null);
  };

  const startCalibration = () => {
    const cal = newCalibration();
    calibrationRef.current = cal;
    setCalibration(cal);
    setActionMessage({
      kind: "info",
      text: "Calibration started: move every axis channel through its full range, then click Use captured values.",
    });
  };

  const cancelCalibration = () => {
    stopCalibration();
    setActionMessage(null);
  };

  const applyCapturedCalibration = () => {
    const cal = calibrationRef.current;
    if (!cal) return;
    const { axes, applied, skipped } = applyCalibrationToAxes(axisMapRef.current, cal);
    setAxisMap(axes);
    setMapErrors([]);
    stopCalibration();
    const appliedNames = applied.map((i) => AXIS_NAMES[i]).join(", ");
    const skippedNames = skipped.map((i) => AXIS_NAMES[i]).join(", ");
    let text = `Captured min/max written to the editor for ${applied.length} axis(es)`;
    if (appliedNames) text += ` (${appliedNames})`;
    if (skippedNames) text += `; unchanged (moved too little): ${skippedNames}`;
    text += ". Review and click Apply mapping to save to the device.";
    setActionMessage({ kind: "info", text });
  };

  // ---- mapping presets / import (editor-side) ----

  const applyPreset = (presetId: string) => {
    const preset = MAPPING_PRESETS.find((p) => p.id === presetId);
    setAxisMap((prev) => applyAxisPreset(prev, presetId));
    setMapErrors([]);
    if (preset) {
      setActionMessage({
        kind: "info",
        text: `Preset "${preset.name}" applied to the editor axes — click Apply mapping to save to the device.`,
      });
    }
  };

  const importMapText = (text: string) => {
    const result = parseMapFile(text);
    if (result.errors.length > 0) {
      setMapErrors(result.errors);
      setActionMessage({ kind: "error", text: `Map import failed: ${result.errors[0]}` });
      return;
    }
    setAxisMap(result.axes);
    setButtonMap(result.buttons);
    setMapErrors([]);
    setActionMessage({
      kind: "info",
      text: "Map imported into the editor — review it and click Apply mapping to save to the device.",
    });
  };

  const applySettings = async () => {
    const settingsCheck = validateSettings(
      draftCutoff,
      draftDeadband,
      isFork,
      draftFailsafeMs,
      draftHysteresis,
    );
    const expoCheck = validateExpoSettings({
      profile: draftProfile,
      profileCh: draftProfileCh,
      profileTh: draftProfileTh,
      expo: draftExpo,
    });
    const errors = [...settingsCheck.errors, ...(isFork ? expoCheck.errors : [])];
    if (errors.length > 0) {
      setActionMessage({ kind: "error", text: errors.join("; ") });
      return;
    }
    const { cutoff, deadband, failsafeMs, hysteresis } = settingsCheck;
    const smoothing = draftSmoothing;
    const failsafeHold = draftFailsafeHold;
    await runAction(async () => {
      const svc = requireConnected();
      if (isFork) {
        await expectReply(`app set smoothing ${smoothing ? 1 : 0}`, (m) => m.type === "ok", 1500);
        await expectReply(`app set cutoff ${cutoff}`, (m) => m.type === "ok", 1500);
        await expectReply(`app set deadband ${deadband}`, (m) => m.type === "ok", 1500);
        await expectReply(`app set failsafe ${failsafeMs}`, (m) => m.type === "ok", 1500);
        await expectReply(`app set failsafe_hold ${failsafeHold ? 1 : 0}`, (m) => m.type === "ok", 1500);
        await expectReply(`app set hysteresis ${hysteresis}`, (m) => m.type === "ok", 1500);
        await expectReply(`app set profile ${expoCheck.profile}`, (m) => m.type === "ok", 1500);
        const switchCh = expoCheck.profileCh >= PROFILE_CH_OFF ? "off" : String(expoCheck.profileCh);
        await expectReply(`app set profile_ch ${switchCh}`, (m) => m.type === "ok", 1500);
        await expectReply(`app set profile_th ${expoCheck.profileTh}`, (m) => m.type === "ok", 1500);
        for (let p = 0; p < PROFILE_COUNT; p++) {
          for (let a = 0; a < 6; a++) {
            await expectReply(`app set expo ${p} ${a} ${expoCheck.expo[p][a]}`, (m) => m.type === "ok", 1500);
          }
        }
        const saved = await expectReply(
          "app save",
          (m) => m.type === "ok" && (m as OkPayload).saved === true,
          3000,
        );
        settingsDirtyRef.current = false;
        const seq = (saved as OkPayload).seq;
        return `Settings applied and saved to flash (seq ${seq ?? "?"}).`;
      }
      // Upstream firmware: legacy text commands, EEPROM auto-save.
      await expectReply(
        `set smoothing ${smoothing ? "on" : "off"}`,
        (m) => m.type === "line" && /^Smoothing:/.test(String((m as { raw?: unknown }).raw ?? "")),
        1500,
      );
      await expectReply(
        `set cutoff ${cutoff}`,
        (m) => m.type === "line" && /^Cutoff:/.test(String((m as { raw?: unknown }).raw ?? "")),
        1500,
      );
      settingsDirtyRef.current = false;
      return `Settings applied: smoothing ${smoothing ? "ON" : "OFF"} @ ${cutoff} Hz.`;
    });
  };

  const saveConfig = async () => {
    await runAction(async () => {
      const svc = requireConnected();
      if (!isFork) throw new Error("Upstream firmware saves settings automatically");
      const saved = await expectReply(
        "app save",
        (m) => m.type === "ok" && (m as OkPayload).saved === true,
        3000,
      );
      return `Configuration saved to flash (seq ${(saved as OkPayload).seq ?? "?"}).`;
    });
  };

  const factoryReset = async () => {
    if (!isFork) return;
    if (!window.confirm("Reset ALL settings and mapping to factory defaults and save to flash?")) return;
    await runAction(async () => {
      const svc = requireConnected();
      await expectReply("app reset", (m) => m.type === "ok", 1500);
      const saved = await expectReply(
        "app save",
        (m) => m.type === "ok" && (m as OkPayload).saved === true,
        3000,
      );
      settingsDirtyRef.current = false;
      await reloadMap(svc);
      return `Factory defaults restored and saved (seq ${(saved as OkPayload).seq ?? "?"}).`;
    });
  };

  const rebootDevice = async () => {
    if (!window.confirm("Reboot the device?")) return;
    await runAction(async () => {
      const svc = requireConnected();
      await svc.send("reboot");
      appendLog(">> reboot");
      void disconnectInternal(true);
      return "Reboot command sent. Reconnect once the device re-enumerates.";
    });
  };

  const enterBootloader = async () => {
    if (!window.confirm("Reboot into the USB bootloader (RPI-RP2) to flash firmware?")) return;
    await runAction(async () => {
      const svc = requireConnected();
      await svc.send("dfu");
      appendLog(">> dfu");
      void disconnectInternal(true);
      return "Bootloader command sent: the device re-enumerates as RPI-RP2.";
    });
  };

  const toggleDemoMode = () => {
    if (demoMode) {
      setDemoMode(false);
      setStatus(null);
      setChannels(neutralChannels());
      setProtoVersion(null);
      settingsDirtyRef.current = false;
      calibrationRef.current = null;
      setCalibration(null);
      setHistory([]);
      setDraftSmoothing(false);
      setDraftCutoff("50.0");
      setDraftDeadband("4");
      setDraftFailsafeMs("500");
      setDraftFailsafeHold(false);
      setDraftHysteresis("0");
      setDraftProfile("0");
      setDraftProfileCh("off");
      setDraftProfileTh("1500");
      setDraftExpo(emptyExpoDrafts());
      setActionMessage(null);
      appendLog("Demo mode disabled.");
      return;
    }
    void disconnectInternal(true);
    setConnectionError(null);
    setMapErrors([]);
    setAxisMap(cloneAxes(DEFAULT_AXES));
    setButtonMap(cloneButtons(DEFAULT_BUTTONS));
    settingsDirtyRef.current = false;
    calibrationRef.current = null;
    setCalibration(null);
    setHistory([]);
    demoStartRef.current = Date.now();
    setProtoVersion(DEMO_PROTO);
    setDemoMode(true);
    setActionMessage({ kind: "info", text: "Demo mode: simulated telemetry, no hardware required." });
    appendLog("Demo mode enabled (simulated device).");
  };

  const sendRawCommand = async () => {
    const cmd = commandText.trim();
    if (!cmd) return;
    if (!connected || demoMode) {
      setActionMessage({ kind: "error", text: "Not connected" });
      return;
    }
    setCommandText("");
    appendLog(`>> ${cmd}`);
    try {
      await serialRef.current.send(cmd);
    } catch (err) {
      const text = errorText(err);
      appendLog(`Send error: ${text}`);
      setActionMessage({ kind: "error", text });
    }
  };

  // Keep refs in sync for telemetry-rate handlers (calibration wizard).
  useEffect(() => {
    axisMapRef.current = axisMap;
  }, [axisMap]);

  // Feed live channel snapshots into the calibration wizard while it runs.
  useEffect(() => {
    const cal = calibrationRef.current;
    if (!cal) return;
    const next = observeCalibration(cal, channels, axisMapRef.current);
    calibrationRef.current = next;
    setCalibration(next);
  }, [channels]);

  // Demo telemetry generator (also runs when the page is opened with ?demo=1).
  useEffect(() => {
    if (!demoMode) return;
    const apply = () => {
      const elapsed = Date.now() - demoStartRef.current;
      const frame = demoFrame(elapsed, Math.max(1, Math.floor(elapsed * 0.25)));
      setStatus(frame.status);
      setChannels(frame.channels);
      recordStatus(frame.status);
      syncSettingsDrafts(frame.status);
    };
    apply();
    const id = window.setInterval(apply, 100);
    return () => window.clearInterval(id);
  }, [demoMode, recordStatus, syncSettingsDrafts]);

  // Keep-alive: if telemetry is paused/rejected for some reason, ping the
  // device instead of letting the 10 s stale watchdog drop the connection.
  useEffect(() => {
    if (!connected) return;
    const id = window.setInterval(() => {
      const svc = serialRef.current;
      if (svc.isConnected() && svc.getLastMessageAgeMs() > 3000) {
        void svc.send("app ping").catch(() => {});
      }
    }, 1000);
    return () => window.clearInterval(id);
  }, [connected]);

  useEffect(() => {
    if (autoscrollLogs && logsRef.current) {
      logsRef.current.scrollTop = logsRef.current.scrollHeight;
    }
  }, [logs, autoscrollLogs]);

  const buttonStates = useMemo(
    () => buttonMap.map((b) => (channels[b.ch] ?? 992) > b.th),
    [buttonMap, channels],
  );

  const effectiveProto = demoMode ? (protoVersion ?? DEMO_PROTO) : protoVersion;
  const isFork = isForkProto(effectiveProto);
  const online = connected && !demoMode;
  const canConnect = !connected && !connecting && !demoMode;
  const canSend = online && !busy;

  return (
    <main>
      <header className="topbar">
        <div className="brand">
          <h1>RP2040 CRSF Companion</h1>
          <p className="subtitle">
            Web Serial configurator for RP2040-CRSF-Gamepad-RS (fork) and upstream RP2040 CRSF gamepad firmware
          </p>
        </div>
        <div className="pills">
          <span className={`pill ${connected ? "ok" : demoMode ? "demo" : "muted"}`}>
            {connected ? "Connected" : demoMode ? "Demo mode" : "Disconnected"}
          </span>
          <span className={`pill ${status ? (status.link_active ? "ok" : "danger") : "muted"}`}>
            Link: {status ? (status.link_active ? "UP" : "DOWN") : "—"}
          </span>
          <span className="pill muted">Mode: {status?.mode ?? "—"}</span>
          <span className="pill muted">Proto: {effectiveProto ?? "—"}</span>
          {status && (
            <span className={`pill ${status.smoothing ? "warn" : "muted"}`}>
              Smoothing: {status.smoothing ? `ON · ${formatCutoff(status.cutoff_hz)} Hz` : "OFF"}
            </span>
          )}
          {status && <span className="pill muted">Deadband: {status.deadband ?? "—"}</span>}
        </div>
      </header>

      {!("serial" in navigator) && (
        <p className="banner warn">
          Web Serial API is not available in this browser. Use Chrome or Edge (desktop) over HTTPS or
          localhost to talk to the device; demo mode works everywhere.
        </p>
      )}
      {connectionError && <p className="banner error">{connectionError}</p>}
      {actionMessage && (
        <p className={`banner ${actionMessage.kind}`} role="status">
          {actionMessage.text}
        </p>
      )}

      <section className="card">
        <div className="cardHead">
          <h2>Connection</h2>
          <div className="actions">
            <button
              type="button"
              className="primary"
              onClick={() => void connect()}
              disabled={!canConnect}
            >
              {connecting ? "Connecting…" : "Connect"}
            </button>
            <button
              type="button"
              onClick={() => void disconnectInternal(false)}
              disabled={!connected && !connecting}
            >
              Disconnect
            </button>
            <button type="button" onClick={toggleDemoMode} disabled={connected || connecting}>
              {demoMode ? "Stop demo" : "Start demo"}
            </button>
          </div>
        </div>
        <div className="formRow">
          <label className="fieldRow">
            <span>Telemetry interval</span>
            <select
              value={telemetryMs}
              onChange={(e) => void changeTelemetryInterval(Number(e.target.value))}
              disabled={demoMode}
            >
              {TELEMETRY_CHOICES.map((ms) => (
                <option key={ms} value={ms}>
                  {ms} ms
                </option>
              ))}
            </select>
          </label>
          <button
            type="button"
            onClick={() => void refreshChannels()}
            disabled={!canSend}
          >
            Refresh channels
          </button>
          <span className="hint">
            On connect the app sends <code>app get proto</code>, <code>app get map</code> and{" "}
            <code>app sub telemetry {telemetryMs}</code>.
          </span>
        </div>
      </section>

      <section className="card">
        <h2>Telemetry</h2>
        <TelemetryPanel status={status} isFork={isFork} />
        {status && <TelemetryHistory history={history} />}
      </section>

      <div className="cols2">
        <section className="card">
          <div className="cardHead">
            <h2>Live preview</h2>
            <label className="fieldRow">
              <span>Stick mode</span>
              <select
                value={stickMode}
                onChange={(e) => setStickMode(Number(e.target.value) === 1 ? 1 : 2)}
                title="Radio stick layout for the schematic preview"
              >
                <option value={2}>Mode 2 (throttle left)</option>
                <option value={1}>Mode 1 (throttle right)</option>
              </select>
            </label>
          </div>
          <GamepadSvg
            channels={channels}
            axisMap={axisMap}
            buttons={buttonStates}
            deadband={status?.deadband ?? 4}
            stickMode={stickMode}
          />
        </section>
        <section className="card">
          <h2>Channels</h2>
          <div className="channels">
            {channels.map((ch, i) => {
              const pct = ((clampNumber(ch, CRSF_CHANNEL_MIN, CRSF_CHANNEL_MAX) - CRSF_CHANNEL_MIN) /
                (CRSF_CHANNEL_MAX - CRSF_CHANNEL_MIN)) *
                100;
              return (
                <div key={i} className="channelLine">
                  <label>CH{i + 1}</label>
                  <progress value={pct} max={100} />
                  <span>{ch}</span>
                </div>
              );
            })}
          </div>
        </section>
      </div>

      <section className="card">
        <h2>HID output test (Gamepad API)</h2>
        <GamepadTester />
      </section>

      <section className="card">
        <h2>Filters &amp; device</h2>
        <div className="settingsGrid">
          <label className="checkRow">
            <input
              type="checkbox"
              checked={draftSmoothing}
              onChange={(e) => {
                settingsDirtyRef.current = true;
                setDraftSmoothing(e.target.checked);
              }}
            />
            <span>PT1 axis smoothing</span>
          </label>
          <label className="fieldRow">
            <span>Cutoff (Hz)</span>
            <input
              type="number"
              min={0.1}
              max={1000}
              step={0.1}
              value={draftCutoff}
              onChange={(e) => {
                settingsDirtyRef.current = true;
                setDraftCutoff(e.target.value);
              }}
            />
          </label>
          <label className="fieldRow">
            <span>Deadband (raw counts)</span>
            <input
              type="number"
              min={0}
              max={1000}
              step={1}
              value={draftDeadband}
              disabled={connected && !isFork}
              title={
                isFork
                  ? "Fork setting, saved with app save"
                  : "Deadband control is available on fork firmware only"
              }
              onChange={(e) => {
                settingsDirtyRef.current = true;
                setDraftDeadband(e.target.value);
              }}
            />
          </label>
          <label className="fieldRow">
            <span>Failsafe timeout (ms)</span>
            <input
              type="number"
              min={100}
              max={5000}
              step={50}
              value={draftFailsafeMs}
              disabled={connected && !isFork}
              title={
                isFork
                  ? "No RC frame for longer than this -> failsafe (100–5000 ms)"
                  : "Failsafe timeout is available on fork firmware only"
              }
              onChange={(e) => {
                settingsDirtyRef.current = true;
                setDraftFailsafeMs(e.target.value);
              }}
            />
          </label>
          <label className="fieldRow">
            <span>Button hysteresis (counts)</span>
            <input
              type="number"
              min={0}
              max={500}
              step={5}
              value={draftHysteresis}
              disabled={connected && !isFork}
              title={
                isFork
                  ? "Press above th+h, release at/below th-h (0 = single threshold)"
                  : "Button hysteresis is available on fork firmware only"
              }
              onChange={(e) => {
                settingsDirtyRef.current = true;
                setDraftHysteresis(e.target.value);
              }}
            />
          </label>
          <label className="checkRow" title="Fork setting: hold the last HID output during failsafe">
            <input
              type="checkbox"
              checked={draftFailsafeHold}
              disabled={connected && !isFork}
              onChange={(e) => {
                settingsDirtyRef.current = true;
                setDraftFailsafeHold(e.target.checked);
              }}
            />
            <span>Failsafe holds last output</span>
          </label>
        </div>
        <div className="expoBlock">
          <div className="expoHead">
            <h3 className="subhead">Expo profiles</h3>
            <span className="hint">
              Curve <code>y = (1 − e)·x + e·x³</code> after deadband: 0% = linear (bit-exact default), 100% =
              pure cubic. Active:{" "}
              <strong>Profile {((status?.profile_active ?? 0) % PROFILE_COUNT) + 1}</strong> (
              {status?.profile_ch !== undefined && status.profile_ch < PROFILE_CH_OFF
                ? `via CH${status.profile_ch + 1} > ${status.profile_th ?? 1500}`
                : "manual"}
              ).
            </span>
          </div>
          <div className="expoTopRow">
            <label className="fieldRow">
              <span>Manual profile</span>
              <select
                value={draftProfile}
                disabled={(connected && !isFork) || draftProfileCh !== "off"}
                title="Profile used while the switch channel is off"
                onChange={(e) => {
                  settingsDirtyRef.current = true;
                  setDraftProfile(e.target.value);
                }}
              >
                <option value="0">Profile 1</option>
                <option value="1">Profile 2</option>
              </select>
            </label>
            <label className="fieldRow">
              <span>Switch channel</span>
              <select
                value={draftProfileCh}
                disabled={connected && !isFork}
                title="RC channel that selects Profile 2 while above the threshold (fork setting)"
                onChange={(e) => {
                  settingsDirtyRef.current = true;
                  setDraftProfileCh(e.target.value);
                }}
              >
                <option value="off">Manual (off)</option>
                {Array.from({ length: 16 }, (_, i) => (
                  <option key={i} value={String(i)}>
                    CH{i + 1}
                  </option>
                ))}
              </select>
            </label>
            <label className="fieldRow">
              <span>Switch threshold (raw)</span>
              <input
                type="number"
                min={0}
                max={2047}
                step={10}
                value={draftProfileTh}
                disabled={connected && !isFork}
                title="Profile 2 is selected when the switch channel is above this raw value (0–2047)"
                onChange={(e) => {
                  settingsDirtyRef.current = true;
                  setDraftProfileTh(e.target.value);
                }}
              />
            </label>
          </div>
          <div className="expoGrid">
            <div className="expoHeader">
              <span>Axis</span>
              <span>Profile 1 expo (%)</span>
              <span>Profile 2 expo (%)</span>
            </div>
            {AXIS_NAMES.map((name, a) => (
              <div className="expoRow" key={name}>
                <span className="axisName">
                  {name}
                  <small>{AXIS_ROLES[a]}</small>
                </span>
                {Array.from({ length: PROFILE_COUNT }, (_, p) => (
                  <input
                    key={p}
                    type="number"
                    min={0}
                    max={100}
                    step={5}
                    value={draftExpo[p]?.[a] ?? "0"}
                    aria-label={`Profile ${p + 1} ${name} expo`}
                    disabled={connected && !isFork}
                    title="Expo percentage 0–100 for this profile and axis"
                    onChange={(e) => {
                      settingsDirtyRef.current = true;
                      const value = e.target.value;
                      setDraftExpo((prev) =>
                        prev.map((row, pi) =>
                          pi === p ? row.map((cell, ai) => (ai === a ? value : cell)) : row,
                        ),
                      );
                    }}
                  />
                ))}
              </div>
            ))}
          </div>
        </div>
        <div className="actions applyRow">
          <button
            type="button"
            className="primary"
            onClick={() => void applySettings()}
            disabled={!canSend}
          >
            Apply settings
          </button>
          <span className="hint">Applies smoothing/cutoff, deadband, failsafe, hysteresis and expo profiles.</span>
        </div>
        <p className="hint">
          Cutoff range 0.1–1000 Hz (default 50 Hz, smoothing off). Fork extras: failsafe timeout 100–5000 ms
          (default 500; without it the HID reports the safe failsafe axes `[0, 0, -32767, 0, 0, 0]`, with
          hold enabled it keeps the last sticks/buttons), button hysteresis 0–500 counts (default 0 = single
          threshold `raw &gt; th`; with h the button presses above `th+h` and releases at/below `th-h`). Expo
          profiles: 0–100% per axis for two profiles (default 0 = linear); Profile 2 is selected while the
          chosen switch channel is above the threshold, otherwise the manual profile is used. On fork firmware
          settings are written to RAM and saved to flash right away with <code>app save</code>; upstream
          firmware stores them automatically.
        </p>
        <div className="actions">
          <button
            type="button"
            onClick={() => void saveConfig()}
            disabled={!canSend || !isFork}
            title={isFork ? "Write the current configuration to flash (app save)" : "Upstream firmware saves automatically"}
          >
            Save to flash
          </button>
          <button
            type="button"
            onClick={() => void factoryReset()}
            disabled={!canSend || !isFork}
            title="Reset all settings and mapping to factory defaults (app reset + app save)"
          >
            Factory reset
          </button>
          <button type="button" onClick={() => void rebootDevice()} disabled={!canSend}>
            Reboot device
          </button>
          <button
            type="button"
            className="danger"
            onClick={() => void enterBootloader()}
            disabled={!canSend}
            title="Reboot into RPI-RP2 USB bootloader for flashing firmware"
          >
            Bootloader (DFU)
          </button>
        </div>
      </section>

      <section className="card">
        <h2>Mapping</h2>
        <CalibrationWizard
          channels={channels}
          axes={axisMap}
          calibration={calibration}
          onStart={startCalibration}
          onCancel={cancelCalibration}
          onApply={applyCapturedCalibration}
        />
        <MappingEditor
          axes={axisMap}
          buttons={buttonMap}
          channels={channels}
          errors={mapErrors}
          canSend={online}
          busy={busy}
          isFork={isFork}
          protoLabel={effectiveProto}
          onAxesChange={setAxisMap}
          onButtonsChange={setButtonMap}
          onApply={() => void applyMap()}
          onReload={() => void onReloadMap()}
          onDefaults={() => void resetMappingDefaults()}
          onPreset={applyPreset}
          onImportText={importMapText}
        />
      </section>

      <section className="card">
        <div className="cardHead">
          <h2>Logs &amp; console</h2>
          <label className="checkRow">
            <input
              type="checkbox"
              checked={autoscrollLogs}
              onChange={(e) => setAutoscrollLogs(e.target.checked)}
            />
            <span>Autoscroll</span>
          </label>
        </div>
        <div className="consoleRow">
          <input
            type="text"
            placeholder="Raw CLI command, e.g. app get status"
            value={commandText}
            onChange={(e) => setCommandText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void sendRawCommand();
              }
            }}
            disabled={!online}
          />
          <button type="button" onClick={() => void sendRawCommand()} disabled={!online || !commandText.trim()}>
            Send
          </button>
          <button type="button" onClick={() => setLogs([])}>
            Clear
          </button>
        </div>
        <pre ref={logsRef}>{logs.join("\n")}</pre>
      </section>

      <footer className="footer">
        Web Serial works in Chrome/Edge over HTTPS or localhost. Open{" "}
        <code>?demo=1</code> to simulate a device without hardware.
      </footer>
    </main>
  );
}
