import type { IncomingMessage } from "./types";

export type { IncomingMessage } from "./types";

interface Waiter {
  predicate: (msg: IncomingMessage) => boolean;
  resolve: (msg: IncomingMessage) => void;
  reject: (err: Error) => void;
  timer: number;
  label: string;
}

export interface ReadLoopCallbacks {
  onMessage: (msg: IncomingMessage) => void;
  /** No bytes/messages at all for `staleThresholdMs` (default 10 s). */
  onStale: () => void;
  /** The port closed / failed without `disconnect()` being called. */
  onClosed?: (reason: string) => void;
}

/**
 * Web Serial transport for the CRSF companion CLI.
 *
 * The device speaks newline-delimited JSON (plus plain text lines for legacy
 * commands and the upstream "# " prompt). `sendAndWait()` registers a
 * predicate and resolves with the matching reply, so callers can await acks
 * (`{"type":"ack","set":"map"}`) or errors without racing the read loop.
 */
export class SerialService {
  private port: SerialPort | null = null;
  private reader: ReadableStreamDefaultReader<Uint8Array> | null = null;
  private writer: WritableStreamDefaultWriter<Uint8Array> | null = null;
  private readLoopRunning = false;
  private readLoopDone: Promise<void> | null = null;
  private decoder = new TextDecoder();
  private encoder = new TextEncoder();
  private lastMessageTime = 0;
  private watchdogTimer: number | null = null;
  private staleThresholdMs = 10000;
  private waiters: Waiter[] = [];

  setStaleThreshold(ms: number): void {
    this.staleThresholdMs = ms;
  }

  getLastMessageAgeMs(): number {
    return this.lastMessageTime === 0 ? Number.POSITIVE_INFINITY : Date.now() - this.lastMessageTime;
  }

  async connect(baudRate = 115200): Promise<void> {
    if (!("serial" in navigator)) {
      throw new Error(
        "Web Serial API is not supported in this browser. Use Chrome/Edge over HTTPS or localhost.",
      );
    }
    if (this.port) throw new Error("Already connected");
    const port = await navigator.serial.requestPort();
    try {
      await port.open({ baudRate });
      const reader = port.readable?.getReader() ?? null;
      const writer = port.writable?.getWriter() ?? null;
      if (!reader || !writer) {
        if (reader) {
          try {
            reader.releaseLock();
          } catch {
            /* ignore */
          }
        }
        if (writer) {
          try {
            writer.releaseLock();
          } catch {
            /* ignore */
          }
        }
        throw new Error("Serial port streams are not available");
      }
      this.port = port;
      this.reader = reader;
      this.writer = writer;
    } catch (err) {
      try {
        await port.close();
      } catch {
        /* ignore */
      }
      throw err instanceof Error ? err : new Error(String(err));
    }
  }

  async disconnect(): Promise<void> {
    this.readLoopRunning = false;
    this.stopWatchdog();
    this.failWaiters("Disconnected");
    const reader = this.reader;
    if (reader) {
      try {
        await reader.cancel();
      } catch {
        /* ignore */
      }
    }
    if (this.readLoopDone) {
      try {
        await this.readLoopDone;
      } catch {
        /* ignore */
      }
      this.readLoopDone = null;
    }
    this.reader = null;
    const writer = this.writer;
    this.writer = null;
    if (writer) {
      try {
        writer.releaseLock();
      } catch {
        /* ignore */
      }
    }
    const port = this.port;
    this.port = null;
    if (port) {
      try {
        await port.close();
      } catch {
        /* ignore */
      }
    }
    this.lastMessageTime = 0;
  }

  isConnected(): boolean {
    return this.port !== null;
  }

  async send(command: string): Promise<void> {
    if (!this.writer) throw new Error("Serial writer is not available");
    await this.writer.write(this.encoder.encode(`${command}\n`));
  }

  /**
   * Send `command` and resolve with the first incoming message matching
   * `predicate`, or reject after `timeoutMs`.
   */
  sendAndWait<T extends IncomingMessage = IncomingMessage>(
    command: string,
    predicate: (msg: IncomingMessage) => boolean,
    timeoutMs = 1500,
    label = command,
  ): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      if (!this.writer) {
        reject(new Error("Serial writer is not available"));
        return;
      }
      const waiter: Waiter = {
        predicate,
        label,
        resolve: (msg) => resolve(msg as T),
        reject,
        timer: window.setTimeout(() => {
          this.waiters = this.waiters.filter((w) => w !== waiter);
          reject(new Error(`Timeout (${timeoutMs} ms) waiting for reply to "${label}"`));
        }, timeoutMs),
      };
      this.waiters.push(waiter);
      this.send(command).catch((err: unknown) => {
        window.clearTimeout(waiter.timer);
        this.waiters = this.waiters.filter((w) => w !== waiter);
        reject(err instanceof Error ? err : new Error(String(err)));
      });
    });
  }

  /**
   * Read newline-delimited messages until `disconnect()`, a read error or the
   * port closing. Resolves when the loop has stopped.
   */
  async startReadLoop(cb: ReadLoopCallbacks): Promise<void> {
    const reader = this.reader;
    if (!reader) throw new Error("Serial reader is not available");
    this.readLoopRunning = true;
    this.lastMessageTime = Date.now();
    this.startWatchdog(cb.onStale);
    let buffer = "";
    let reason = "connection closed";

    const loop = (async () => {
      try {
        while (this.readLoopRunning) {
          let chunk: ReadableStreamReadResult<Uint8Array>;
          try {
            chunk = await reader.read();
          } catch (err) {
            reason = `read error: ${(err as Error)?.message ?? String(err)}`;
            break;
          }
          if (chunk.done) {
            reason = "port closed";
            break;
          }
          const value = chunk.value;
          if (!value || value.length === 0) continue;
          this.lastMessageTime = Date.now();
          buffer += this.decoder.decode(value, { stream: true });
          let nl = buffer.indexOf("\n");
          while (nl >= 0) {
            const line = buffer.slice(0, nl);
            buffer = buffer.slice(nl + 1);
            this.handleLine(line, cb.onMessage);
            nl = buffer.indexOf("\n");
          }
          // A device streaming bytes without newlines must not grow memory.
          if (buffer.length > 8192) buffer = buffer.slice(-1024);
        }
      } finally {
        try {
          reader.releaseLock();
        } catch {
          /* ignore */
        }
      }
    })();
    this.readLoopDone = loop;
    await loop;

    // The loop ended on its own (not via disconnect()): report it once.
    if (this.readLoopRunning) {
      this.readLoopRunning = false;
      this.stopWatchdog();
      this.failWaiters(`Connection lost (${reason})`);
      cb.onClosed?.(reason);
    }
  }

  private handleLine(rawLine: string, onMessage: (msg: IncomingMessage) => void): void {
    let line = rawLine.replace(/\r/g, "").trim();
    if (!line) return;
    // Upstream firmware prints "# " after every command without a trailing
    // newline, so the next reply arrives as "# {json}" (or "# " alone).
    while (line.startsWith("#")) line = line.slice(1).trimStart();
    if (!line) return;
    if (line.startsWith("{") && line.endsWith("}")) {
      try {
        const parsed: unknown = JSON.parse(line);
        if (
          parsed === null ||
          typeof parsed !== "object" ||
          Array.isArray(parsed) ||
          typeof (parsed as { type?: unknown }).type !== "string"
        ) {
          throw new Error("missing message type");
        }
        this.dispatch(parsed as IncomingMessage, onMessage);
      } catch (error) {
        onMessage({
          type: "parse_error",
          raw: line,
          message: error instanceof Error ? error.message : String(error),
        });
      }
      return;
    }
    onMessage({ type: "line", raw: line });
  }

  private dispatch(msg: IncomingMessage, onMessage: (msg: IncomingMessage) => void): void {
    if (this.waiters.length > 0) {
      const remaining: Waiter[] = [];
      for (const waiter of this.waiters) {
        let matched = false;
        try {
          matched = waiter.predicate(msg);
        } catch {
          matched = false;
        }
        if (matched) {
          window.clearTimeout(waiter.timer);
          waiter.resolve(msg);
        } else {
          remaining.push(waiter);
        }
      }
      this.waiters = remaining;
    }
    onMessage(msg);
  }

  private failWaiters(reason: string): void {
    const pending = this.waiters;
    this.waiters = [];
    for (const waiter of pending) {
      window.clearTimeout(waiter.timer);
      waiter.reject(new Error(reason));
    }
  }

  private startWatchdog(onStale: () => void): void {
    this.stopWatchdog();
    this.watchdogTimer = window.setInterval(() => {
      if (this.readLoopRunning && this.getLastMessageAgeMs() > this.staleThresholdMs) {
        this.stopWatchdog();
        onStale();
      }
    }, 500);
  }

  private stopWatchdog(): void {
    if (this.watchdogTimer !== null) {
      window.clearInterval(this.watchdogTimer);
      this.watchdogTimer = null;
    }
  }
}
