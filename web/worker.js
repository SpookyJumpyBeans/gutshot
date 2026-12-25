// Runs the compiler and the match engine (gutshot_web.wasm) off the main
// thread, so long matches never freeze the page.
//
// Each bot in a match is its own compiled Wasm module. The engine calls a bot
// through its `bot_act` / `bot_hand_end` imports, naming it by slot; the bot's
// `equity` / `random` imports call back into the engine, so both sides use
// the same seeded generators as the `arena` command.

"use strict";

const encoder = new TextEncoder();
const decoder = new TextDecoder();

let core = null;
let catalog = null;
const slots = [null, null];
const modules = [null, null];
let onProgress = null;

const ready = (async () => {
  const imports = {
    env: {
      bot_act: (slot, ...state) => slots[slot].act(...state),
      bot_hand_end: (slot, ...result) => {
        const end = slots[slot].on_hand_end;
        if (end) end(...result);
      },
      bot_reset: (slot) => instantiate(slot),
      score_progress: (done) => onProgress?.(done),
    },
  };
  const response = fetch("gutshot_web.wasm");
  const { instance } = WebAssembly.instantiateStreaming
    ? await WebAssembly.instantiateStreaming(response, imports)
    : await WebAssembly.instantiate(await (await response).arrayBuffer(), imports);
  core = instance.exports;
  core.catalog();
  catalog = JSON.parse(decoder.decode(output()));
})();

/** A copy of the engine's output buffer. */
function output() {
  return new Uint8Array(core.memory.buffer, core.out_ptr(), core.out_len()).slice();
}

/** Calls `f(ptr, len)` with `text` copied into engine memory. */
function withText(text, f) {
  const bytes = encoder.encode(text);
  const ptr = core.alloc(bytes.length);
  new Uint8Array(core.memory.buffer, ptr, bytes.length).set(bytes);
  try {
    return f(ptr, bytes.length);
  } finally {
    core.dealloc(ptr, bytes.length);
  }
}

function compile(source) {
  const ok = withText(source, (ptr, len) => core.compile(ptr, len));
  const bytes = output();
  if (ok) return { ok: true, wasm: bytes };
  return { ok: false, ...JSON.parse(decoder.decode(bytes)) };
}

/**
 * Turns a bot spec into the id the engine's `play` takes: a built-in's index,
 * or -1/-2 for a compiled bot placed in slot 0/1.
 */
function prepare(spec, slot) {
  if (spec.builtin !== undefined) return spec.builtin;
  const compiled = compile(spec.source);
  if (!compiled.ok) {
    throw new Error(`${spec.name} does not compile:\n${compiled.report}`);
  }
  modules[slot] = new WebAssembly.Module(compiled.wasm);
  instantiate(slot);
  return -(slot + 1);
}

/** Puts a fresh copy of a slot's bot in place, with its vars reset. */
function instantiate(slot) {
  const instance = new WebAssembly.Instance(modules[slot], {
    env: {
      equity: (hand, board) => core.equity(slot, hand, board),
      random: () => core.random(slot),
    },
  });
  instance.exports.init(BigInt(catalog.big_blind));
  slots[slot] = instance.exports;
}

/** One match, from `a`'s point of view. Fresh bot instances every time. */
function play(a, b, deals, seed) {
  const ida = prepare(a, 0);
  const idb = prepare(b, 1);
  const start = performance.now();
  if (!core.play(ida, idb, deals, seed)) throw new Error("unknown bot");
  const result = JSON.parse(decoder.decode(output()));
  result.ms = performance.now() - start;
  return result;
}

self.onmessage = async ({ data: msg }) => {
  try {
    await ready;
    switch (msg.type) {
      case "catalog":
        self.postMessage({ id: msg.id, catalog });
        break;
      case "compile": {
        const r = compile(msg.source);
        if (r.ok) self.postMessage({ id: msg.id, ...r }, [r.wasm.buffer]);
        else self.postMessage({ id: msg.id, ...r });
        break;
      }
      case "match":
        self.postMessage({ id: msg.id, result: play(msg.a, msg.b, msg.deals, msg.seed) });
        break;
      case "score": {
        const id = prepare(msg.bot, 0);
        onProgress = (progress) => self.postMessage({ id: msg.id, progress });
        if (!core.score(id, msg.seed)) throw new Error("unknown bot");
        self.postMessage({ id: msg.id, result: JSON.parse(decoder.decode(output())) });
        break;
      }
      case "gauntlet": {
        // The player's bot against every opponent, reporting as it goes.
        const rows = [];
        for (const opp of msg.opponents) {
          const r = play(msg.you, opp, msg.deals, msg.seed);
          delete r.samples;
          rows.push({ name: opp.name, ...r });
          self.postMessage({ id: msg.id, progress: rows.length, row: rows[rows.length - 1] });
        }
        self.postMessage({ id: msg.id, rows });
        break;
      }
    }
  } catch (e) {
    self.postMessage({ id: msg.id, error: String(e.message || e) });
  }
};
