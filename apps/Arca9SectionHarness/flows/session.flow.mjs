// G3 flows (relay mode): authenticated relay, relay restart, ticket expiry.
// Source: A1-flows-order.md section 6.4; colours and relay skew from A1-rulings.md (rulings 7 and 15).
import assert from "node:assert/strict";
import * as h from "../lib/helpers.mjs";

const MOD = process.platform === "darwin" ? "Meta" : "Control";   // same rule as DEMO/editor.playwright.mjs:8

const pause = (ms) => new Promise(r => setTimeout(r, ms));
const waitStatus = async (page, want, ms) => { const end = Date.now() + ms; let st; while (Date.now() < end) { st = await page.evaluate(() => window.__SECTIONS__.connection.status()); if (st === want) return st; await pause(200); } return st; };

export default [
  { id: "G3-01", gap: "G3", title: "Relay with --require-auth: pages A and B converge using tickets", expected: "green", modes: ["relay"],
    async run(t) {
      // A1 ruling 15: the relay for every G3 flow runs with --auth-clock-skew-secs 0 (the order wrote 30 here).
      await t.relay.start({ ticketTtlSeconds: 180, clockSkewSecs: 0 });
      const probe = await t.relay.probeWithoutTicket();
      assert.equal(probe.accepted, false, "the relay accepted a socket WITHOUT a ticket: auth is not effective, this flow would prove nothing");
      const A = await t.openReplica("A");
      const B = await t.openReplica("B");
      await h.waitConverged([A, B], { timeoutMs: 15000 });
      assert.deepEqual(await h.tree(B, "B"), await h.tree(A, "A"));
      // A -> B: real typing at the end of C1
      const C1 = (await h.blocks(A, "context", "A"))[0];
      await h.caretAt(A, C1.id, C1.text.length);
      await A.keyboard.type(" via relay");
      await h.waitTree(B, tr => h.sec(tr, "context").blocks[0].text === "Alpha block one via relay", "B did not receive A's typing", { replica: "B", timeoutMs: 8000 });
      // B -> A: programmatic edit on B's replica (bridge)
      await B.evaluate(() => window.__SECTIONS__.remote.appendParagraph("brand_core", "from-B"));
      await h.waitTree(A, tr => h.sec(tr, "brand_core").blocks.at(-1).text === "from-B", "A did not receive B's paragraph", { replica: "A", timeoutMs: 8000 });
      await h.waitConverged([A, B]);
      assert.deepEqual(await h.tree(B, "B"), await h.tree(A, "A"));
      assert.ok(t.relay.mintCount("A") >= 1 && t.relay.mintCount("B") >= 1, "no ticket was requested: the session did not authenticate through the harness");
      for (const p of [A, B]) assert.equal(await p.evaluate(() => window.__SECTIONS__.connection.status()), "connected");
    } },

  { id: "G3-02", gap: "G3", title: "Kill the relay while A types 20 characters, restart it on the same data dir: A reconnects, B shows all 20 exactly once, reconnectCount >= 1, A's undo works", expected: "green", modes: ["relay"],
    async run(t) {
      // A1 ruling 15: the relay for every G3 flow runs with --auth-clock-skew-secs 0 (the order wrote 30 here).
      await t.relay.start({ ticketTtlSeconds: 180, clockSkewSecs: 0 });
      const A = await t.openReplica("A");
      const B = await t.openReplica("B");
      await h.waitConverged([A, B], { timeoutMs: 15000 });
      const C4 = (await h.blocks(A, "context", "A")).at(-1);
      const typed = "abcdefghijklmnopqrst";
      await h.caretAt(A, C4.id, C4.text.length);
      const typing = A.keyboard.type(typed, { delay: 150 });                 // about 3 s
      await pause(700);
      await t.relay.kill();
      await typing;
      const dead = await A.evaluate(() => window.__SECTIONS__.connection.status());
      assert.notEqual(dead, "connected", "A still reports connected after the relay was killed: the kill was not observed");
      await pause(1000);
      await t.relay.restart();
      const st = await waitStatus(A, "connected", 20000);
      assert.equal(st, "connected", `A did not reconnect by itself; status stays ${JSON.stringify(st)}`);
      assert.ok(await A.evaluate(() => window.__SECTIONS__.connection.reconnectCount()) >= 1, "reconnectCount() is 0");
      await h.waitConverged([A, B], { timeoutMs: 20000 });
      const expected = C4.text + typed;
      const textB = h.sec(await h.tree(B, "B"), "context").blocks.at(-1).text;
      assert.equal(textB, expected, `B shows ${JSON.stringify(textB)}`);
      assert.equal(textB.split(typed).length - 1, 1, "the typed text must appear exactly once");
      assert.equal(await A.evaluate(() => window.__SECTIONS__.connection.pendingChanges()), 0);
      // A's undo still works and replicates
      await A.keyboard.press(`${MOD}+z`);
      await h.waitTree(A, tr => h.sec(tr, "context").blocks.at(-1).text.length < expected.length, "A's undo did nothing after the reconnect", { replica: "A" });
      const afterA = h.sec(await h.tree(A, "A"), "context").blocks.at(-1).text;
      assert.ok(expected.startsWith(afterA), `undo result ${JSON.stringify(afterA)} must be a prefix of the typed text`);
      await h.waitConverged([A, B]);
      assert.equal(h.sec(await h.tree(B, "B"), "context").blocks.at(-1).text, afterA);
    } },

  { id: "G3-03", gap: "G3", title: "Tickets with a 5 s lifetime: 12 s of typing with pauses loses nothing and A never fails", expected: "green", modes: ["relay"],
    async run(t) {
      await t.relay.start({ ticketTtlSeconds: 5, clockSkewSecs: 0 });
      const A = await t.openReplica("A");
      const B = await t.openReplica("B");
      await h.waitConverged([A, B], { timeoutMs: 15000 });
      await A.evaluate(() => { window.__statusLog = []; let last = null; setInterval(() => { const s = window.__SECTIONS__.connection.status(); if (s !== last) { window.__statusLog.push({ t: Date.now(), s }); last = s; } }, 50); });
      const C4 = (await h.blocks(A, "context", "A")).at(-1);
      await h.caretAt(A, C4.id, C4.text.length);
      const t0 = Date.now();
      for (let i = 0; i < 6; i += 1) { await A.keyboard.type("abcd", { delay: 80 }); await pause(1600); }
      if (Date.now() - t0 < 12000) await pause(12000 - (Date.now() - t0));
      await h.waitConverged([A, B], { timeoutMs: 20000 });
      const expected = C4.text + "abcd".repeat(6);
      assert.equal(h.sec(await h.tree(B, "B"), "context").blocks.at(-1).text, expected, "B lost or duplicated characters");
      assert.equal(h.sec(await h.tree(A, "A"), "context").blocks.at(-1).text, expected, "A's own text differs");
      const log = await A.evaluate(() => window.__statusLog);
      assert.ok(!log.some(e => e.s === "failed" || e.s === "diverged"), `A visited a terminal state: ${JSON.stringify(log.map(e => e.s))}`);
      assert.ok(t.relay.mintCount("A") >= 2, `A requested only ${t.relay.mintCount("A")} ticket(s): no expiry/refresh happened in 12 s, the flow is vacuous (check --auth-clock-skew-secs 0 and the 5 s TTL)`);
      assert.ok(t.relay.mintCount("B") >= 2, `B requested only ${t.relay.mintCount("B")} ticket(s)`);
      assert.equal(await A.evaluate(() => window.__SECTIONS__.connection.status()), "connected");
    } },
  // Added by the lead after the G3 review (finding 1): a socket that dies on the client side only. The relay still holds the
  // old socket of the same session id, so a reconnect is first answered InvalidHello; that must be retried, never terminal.
  { id: "G3-04", gap: "G3", title: "A's socket dies on the client side only (the relay still holds the old one): A keeps retrying, never fails, reconnects when the relay frees the session, nothing typed is lost", expected: "green", modes: ["relay"],
    async run(t) {
      await t.relay.start({ ticketTtlSeconds: 180, clockSkewSecs: 0 });
      const routed = [];
      await t.context.routeWebSocket(/^ws:\/\//, (ws) => { const server = ws.connectToServer(); routed.push({ ws, server }); });
      const A = await t.openReplica("A");
      assert.equal(routed.length, 1, `expected exactly one routed socket after opening A, got ${routed.length}`);
      const first = routed[0];
      const B = await t.openReplica("B");
      await h.waitConverged([A, B], { timeoutMs: 15000 });
      const C4 = (await h.blocks(A, "context", "A")).at(-1);
      await h.caretAt(A, C4.id, C4.text.length);
      await A.keyboard.type("abc", { delay: 60 });
      await h.waitConverged([A, B], { timeoutMs: 15000 });
      // The page side closes; the relay side of that same connection stays open (the relay has not noticed).
      await first.ws.close({ code: 1001, reason: "client side only" });
      await A.keyboard.type("defgh", { delay: 120 });
      await pause(4000);                                                     // several reconnect attempts fit in here
      const during = await A.evaluate(() => window.__SECTIONS__.connection.status());
      assert.notEqual(during, "failed", `A went to "failed" while the relay still held its old socket (a refused reconnect must be retried)`);
      const stillTyped = h.sec(await h.tree(A, "A"), "context").blocks.at(-1).text;
      assert.equal(stillTyped, C4.text + "abcdefgh", "text typed while reconnecting must stay in A");
      await first.server.close();                                            // now the relay sees the old socket go away
      const st = await waitStatus(A, "connected", 30000);
      assert.equal(st, "connected", `A did not reconnect after the relay freed the session; status ${JSON.stringify(st)}`);
      assert.ok(await A.evaluate(() => window.__SECTIONS__.connection.reconnectCount()) >= 1, "reconnectCount() is 0");
      await h.waitConverged([A, B], { timeoutMs: 20000 });
      const textB = h.sec(await h.tree(B, "B"), "context").blocks.at(-1).text;
      assert.equal(textB, C4.text + "abcdefgh", `B shows ${JSON.stringify(textB)}`);
      assert.equal(await A.evaluate(() => window.__SECTIONS__.connection.pendingChanges()), 0);
    } },
];
