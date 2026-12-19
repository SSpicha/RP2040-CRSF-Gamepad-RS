import test from "node:test";
import assert from "node:assert/strict";
import { SerialService, type IncomingMessage } from "../src/serialService.ts";

// The service uses `window.*` timers (DOM typing); in Node map them to globals.
const g = globalThis as unknown as { window?: unknown };
if (!g.window) {
  g.window = {
    setTimeout: (...args: Parameters<typeof setTimeout>) => setTimeout(...args),
    clearTimeout: (id: ReturnType<typeof setTimeout>) => clearTimeout(id),
    setInterval: (...args: Parameters<typeof setInterval>) => setInterval(...args),
    clearInterval: (id: ReturnType<typeof setInterval>) => clearInterval(id),
  };
}

const tick = (ms = 15) => new Promise((resolve) => setTimeout(resolve, ms));

interface FakeSerial {
  push: (text: string) => void;
  closeStream: () => void;
  written: string[];
  port: {
    readable: ReadableStream<Uint8Array>;
    writable: WritableStream<Uint8Array>;
    close: () => Promise<void>;
    closeCalls: () => number;
  };
}

function makeFakeSerial(): FakeSerial {
  let controller: ReadableStreamDefaultController<Uint8Array> | null = null;
  const readable = new ReadableStream<Uint8Array>({
    start(c) {
      controller = c;
    },
  });
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const written: string[] = [];
  const writable = new WritableStream<Uint8Array>({
    write(chunk) {
      written.push(decoder.decode(chunk));
    },
  });
  let closes = 0;
  const port = {
    readable,
    writable,
    async close() {
      closes++;
    },
    closeCalls: () => closes,
  };
  return {
    push: (text: string) => controller?.enqueue(encoder.encode(text)),
    closeStream: () => {
      try {
        controller?.close();
      } catch {
        /* already closed */
      }
    },
    written,
    port,
  };
}

/** Bypass connect()/navigator.serial: hand the fake port streams to the service. */
function attach(svc: SerialService, fake: FakeSerial): void {
  const priv = svc as unknown as {
    port: unknown;
    reader: ReadableStreamDefaultReader<Uint8Array>;
    writer: WritableStreamDefaultWriter<Uint8Array>;
  };
  priv.port = fake.port;
  priv.reader = fake.port.readable.getReader();
  priv.writer = fake.port.writable.getWriter();
}

test("parses newline-delimited JSON, plain lines, prompts and split chunks", async () => {
  const svc = new SerialService();
  const fake = makeFakeSerial();
  attach(svc, fake);
  const msgs: IncomingMessage[] = [];
  const loop = svc.startReadLoop({ onMessage: (m) => msgs.push(m), onStale: () => {} });

  fake.push('{"type":"proto","ver');
  await tick();
  fake.push('sion":"0.2.0-fork"}\r\n# {"type":"ack","set":"map"}\n# \nplain line\r\n{"type":"hi');
  await tick();
  fake.push('"}\n');
  await tick();
  await svc.disconnect();
  await loop;

  assert.deepEqual(
    msgs.map((m) => m.type),
    ["proto", "ack", "line", "hi"],
  );
  assert.equal((msgs[0] as unknown as { version: string }).version, "0.2.0-fork");
  assert.equal((msgs[1] as unknown as { set: string }).set, "map");
  assert.equal((msgs[2] as unknown as { raw: string }).raw, "plain line");
});

test("malformed JSON and objects without a type become parse_error", async () => {
  const svc = new SerialService();
  const fake = makeFakeSerial();
  attach(svc, fake);
  const msgs: IncomingMessage[] = [];
  const loop = svc.startReadLoop({ onMessage: (m) => msgs.push(m), onStale: () => {} });
  fake.push('{bad}\n{"no":"type"}\n[1,2]\n{"type":"ok","saved":true}\n');
  await tick();
  await svc.disconnect();
  await loop;
  // Only {...} lines are parsed as JSON; "[1,2]" stays a plain text line.
  assert.deepEqual(
    msgs.map((m) => m.type),
    ["parse_error", "parse_error", "line", "ok"],
  );
});

test("send() appends a newline and sendAndWait() resolves on the matching reply", async () => {
  const svc = new SerialService();
  const fake = makeFakeSerial();
  attach(svc, fake);
  const msgs: IncomingMessage[] = [];
  const loop = svc.startReadLoop({ onMessage: (m) => msgs.push(m), onStale: () => {} });

  const pending = svc.sendAndWait("app ping", (m) => m.type === "pong", 1000);
  await tick();
  assert.deepEqual(fake.written, ["app ping\n"]);

  let settled = false;
  void pending.then(() => {
    settled = true;
  });
  fake.push('{"type":"ok","saved":true}\n');
  await tick();
  assert.equal(settled, false, "non-matching replies must not resolve the waiter");

  fake.push('{"type":"pong"}\n');
  const reply = await pending;
  assert.equal(reply.type, "pong");
  assert.equal(msgs.length, 2, "matching message is still delivered to onMessage");
  await svc.disconnect();
  await loop;
});

test("sendAndWait() rejects on timeout and on disconnect", async () => {
  const svc = new SerialService();
  const fake = makeFakeSerial();
  attach(svc, fake);
  const loop = svc.startReadLoop({ onMessage: () => {}, onStale: () => {} });

  await assert.rejects(
    svc.sendAndWait("app ping", (m) => m.type === "pong", 40),
    /Timeout \(40 ms\) waiting for reply to "app ping"/,
  );

  const pending = svc.sendAndWait("app get status", (m) => m.type === "status", 5000);
  const rejection = assert.rejects(pending, /Disconnected/);
  await tick();
  await svc.disconnect();
  await rejection;
  await loop;
  assert.equal(fake.port.closeCalls(), 1);
});

test("onClosed fires when the stream ends on its own, not on explicit disconnect", async () => {
  const svc = new SerialService();
  const fake = makeFakeSerial();
  attach(svc, fake);
  const closed: string[] = [];
  const loop = svc.startReadLoop({
    onMessage: () => {},
    onStale: () => {},
    onClosed: (reason) => closed.push(reason),
  });
  await tick();
  fake.closeStream();
  await loop;
  assert.deepEqual(closed, ["port closed"]);
  await svc.disconnect();

  const svc2 = new SerialService();
  const fake2 = makeFakeSerial();
  attach(svc2, fake2);
  const closed2: string[] = [];
  const loop2 = svc2.startReadLoop({
    onMessage: () => {},
    onStale: () => {},
    onClosed: (reason) => closed2.push(reason),
  });
  await tick();
  await svc2.disconnect();
  await loop2;
  assert.deepEqual(closed2, []);
});

test("stale watchdog fires when no bytes arrive for the threshold", async () => {
  const svc = new SerialService();
  svc.setStaleThreshold(60);
  const fake = makeFakeSerial();
  attach(svc, fake);
  let staleCalls = 0;
  const loop = svc.startReadLoop({
    onMessage: () => {},
    onStale: () => {
      staleCalls++;
    },
  });
  fake.push('{"type":"pong"}\n');
  await tick();
  assert.equal(Number.isFinite(svc.getLastMessageAgeMs()), true);
  await tick(750);
  assert.equal(staleCalls, 1);
  await svc.disconnect();
  await loop;
});
