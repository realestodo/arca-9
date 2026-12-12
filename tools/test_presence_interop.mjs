// Exercise two independent thin connectors against one disposable in-memory relay.
// Build the TypeScript connector, relay and Swift package tests before running.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import clientModule from "../connectors/typescript/dist/thin_client.js";

const { ArcaThinClient, ArcaPresenceController, createRootTextStep, decodePresenceBody } = clientModule;
const cwd = fileURLToPath(new URL("../", import.meta.url));
const zero = "0".repeat(32);

function until(source, predicate, signal) {
  return new Promise((resolve, reject) => {
    const stop = () => {
      unsubscribe();
      signal.removeEventListener("abort", abort);
    };
    const abort = () => {
      stop();
      reject(signal.reason);
    };
    const check = () => {
      const result = predicate(source.getSnapshot());
      if (result) {
        stop();
        resolve(result);
      }
    };
    const unsubscribe = source.subscribe(check);
    signal.addEventListener("abort", abort, { once: true });
    if (signal.aborted) abort();
    else check();
  });
}

test("Node and Swift exchange, remap and withdraw an anchored selection", {timeout: 60000}, async (t) => {
  const relay = spawn(process.env.ARCANINE_RELAY_BIN || "runtime/target/debug/arca9-relay", [
    "--bind", "127.0.0.1:0", "--provider", "memory", "--document-id", zero, "--scope-id", zero,
  ], { cwd, stdio: ["ignore", "pipe", "inherit"] });
  const lines = createInterface({ input: relay.stdout });
  t.after(() => {
    lines.close();
    relay.kill();
  });
  const startup = AbortSignal.any([t.signal, AbortSignal.timeout(10000)]);
  const [line] = await Promise.race([
    once(lines, "line", {signal: startup}),
    once(relay, "exit", {signal: startup}).then(() => { throw new Error("Relay exited before startup"); }),
  ]);
  const url = /^ARCANINE_RELAY_LISTENING (ws:\/\/\S+)/.exec(line)?.[1];
  assert.ok(url, line);
  const node = new ArcaThinClient({ documentIdHex: zero, scopeIdHex: zero });
  t.after(() => node.disconnect());
  await node.connect(url);
  const { created } = await node.executeStep(createRootTextStep());
  const textIdHex = created[0].idHex;
  const text = "a🚀bc";
  await node.executeStep({kind: "insertText", textIdHex, scalarIndex: 0, text});
  const initial = node.getSnapshot().stateHashHex;
  const presence = new ArcaPresenceController(node, {kind: "human", name: "Node", color: "#3B82F6"});
  t.after(() => presence.dispose());
  const swift = spawn("swift", [
    "test", "--package-path", "connectors/swiftui", "--skip-build",
    "--filter", "ArcaThinClientTests/testPresenceInterop",
  ], { cwd, stdio: "inherit", env: { ...process.env, ARCA9_PRESENCE_INTEROP_URL: url } });
  t.after(() => swift.kill());
  const finished = once(swift, "exit");
  const signal = AbortSignal.any([t.signal, AbortSignal.timeout(35000)]);
  const exchange = async () => {
    // Wait for the Swift subscription before sending the selection.
    const peer = await until(presence, s => s.peers.find(p => p.profile.name === "Swift"), signal);
    assert.deepEqual(peer.profile, { kind: "agent", name: "Swift", color: "#0e7490" });
    const selection = { textIdHex, startScalar: 1, endScalar: 2 };
    presence.setSelection(selection, text);
    const range = s => s.peers.find(p => p.sessionIdHex === peer.sessionIdHex)?.selection;
    assert.deepEqual(await until(presence, range, signal), selection);
    assert.equal(node.getSnapshot().stateHashHex, initial);
    await node.executeStep({kind: "insertText", textIdHex, scalarIndex: 0, text: "🎈"});
    const shifted = await until(presence, s => range(s)?.startScalar === 2 && range(s), signal);
    assert.deepEqual(shifted, { textIdHex, startScalar: 2, endScalar: 3 });
    const edited = node.getSnapshot().stateHashHex;
    presence.dispose();
    await until(node, s => {
      const body = s.peerPresence[peer.sessionIdHex];
      return body && decodePresenceBody(body).status === "leave";
    }, signal);
    assert.equal(node.getSnapshot().stateHashHex, edited);
  };
  await Promise.all([exchange(), finished.then(([code]) => assert.equal(code, 0, "Swift interop test failed"))]);
});
