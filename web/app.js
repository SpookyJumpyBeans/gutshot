// The playground page: an editor that recompiles on every change, and match
// controls. All compiling and playing happens in worker.js.

"use strict";

const STARTER = `// Your bot. Edit it, then press Play (Ctrl+Enter).
// Every change is compiled to WebAssembly as you type.
bot MyBot {
  fn act(s: State) -> Action {
    let eq = equity(s.hand, s.board)
    if eq > pot_odds(s) + 0.15 { Raise(s.pot) }
    elif eq > pot_odds(s) { Call }
    else { Fold }
  }
}
`;

const STORAGE_KEY = "gutshot.source";
const $ = (id) => document.getElementById(id);

// -- Worker RPC --------------------------------------------------------------

const pending = new Map();
let nextId = 1;

function startWorker() {
  const w = new Worker("worker.js");
  w.onmessage = receive;
  return w;
}

function receive({ data }) {
  const p = pending.get(data.id);
  if (!p) return;
  if (data.progress !== undefined) {
    p.onProgress?.(data);
    return;
  }
  pending.delete(data.id);
  if (data.error) p.reject(new Error(data.error));
  else p.resolve(data);
}

const worker = startWorker();

function call(msg, onProgress, to = worker) {
  const id = nextId++;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject, onProgress });
    to.postMessage({ ...msg, id });
  });
}

// -- Syntax highlighting -------------------------------------------------------

const KEYWORDS = "bot fn let var if elif else match for in and or not true false return".split(" ");
const TYPES = "Int Float Bool Rank Suit Card Street Action Hand Board State Result".split(" ");
const CONSTANTS = (
  "Fold Call Raise Preflop Flop Turn River Clubs Diamonds Hearts Spades " +
  "Two Three Four Five Six Seven Eight Nine Ten J Q K A"
).split(" ");
const BUILTINS = "equity pot_odds random float int abs min max".split(" ");

const TOKEN = /(\/\/[^\n]*)|(\d+(?:\.\d+)?(?:bb)?)|([A-Za-z_][A-Za-z0-9_]*)/g;

function classify(word) {
  if (KEYWORDS.includes(word)) return "kw";
  if (TYPES.includes(word)) return "ty";
  if (CONSTANTS.includes(word)) return "con";
  if (BUILTINS.includes(word)) return "fn";
  return "";
}

function escapeHtml(s) {
  return s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
}

/** Highlighted HTML for `src`, with `errors` ([start, end) ranges) underlined. */
function highlight(src, errors) {
  const cls = new Array(src.length).fill("");
  for (const m of src.matchAll(TOKEN)) {
    const c = m[1] ? "com" : m[2] ? "num" : classify(m[3]);
    if (c) cls.fill(c, m.index, m.index + m[0].length);
  }
  const bad = new Uint8Array(src.length + 1);
  for (const e of errors) {
    let end = Math.max(e.end, e.start + 1);
    // Keep an underline visible even when the span is a line ending.
    bad.fill(1, e.start, Math.min(end, src.length));
    if (e.start >= src.length || src[e.start] === "\n") bad[e.start] = 1;
  }
  let html = "";
  let i = 0;
  while (i < src.length) {
    let j = i + 1;
    while (j < src.length && cls[j] === cls[i] && bad[j] === bad[i] && src[j] !== "\n") j++;
    let text = escapeHtml(src.slice(i, j));
    if (bad[i] && text === "\n") text = " \n";
    const classes = [cls[i] && `t-${cls[i]}`, bad[i] && "t-err"].filter(Boolean).join(" ");
    html += classes ? `<span class="${classes}">${text}</span>` : text;
    i = j;
  }
  if (bad[src.length]) html += '<span class="t-err"> </span>';
  return html + "\n";
}

// -- Editor ------------------------------------------------------------------

const src = $("src");
const hl = $("hl");
const gutter = $("gutter");
let errors = [];

function render() {
  hl.innerHTML = highlight(src.value, errors);
  const lines = src.value.split("\n").length;
  const badLines = new Set(errors.map((e) => e.line));
  let g = "";
  for (let n = 1; n <= lines; n++) g += `<div${badLines.has(n) ? ' class="bad"' : ""}>${n}</div>`;
  gutter.innerHTML = g;
  syncScroll();
}

function syncScroll() {
  hl.style.transform = `translate(${-src.scrollLeft}px, ${-src.scrollTop}px)`;
  gutter.scrollTop = src.scrollTop;
}

function insert(text) {
  // execCommand keeps the browser's undo history; setRangeText is the fallback.
  if (!document.execCommand("insertText", false, text)) {
    src.setRangeText(text, src.selectionStart, src.selectionEnd, "end");
    src.dispatchEvent(new Event("input"));
  }
}

src.addEventListener("scroll", syncScroll);
src.addEventListener("input", () => {
  render();
  localStorage.setItem(STORAGE_KEY, src.value);
  scheduleCompile();
});
src.addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
    e.preventDefault();
    playMatch();
  } else if (e.key === "Tab" && !e.shiftKey) {
    e.preventDefault();
    insert("  ");
  } else if (e.key === "Enter" && !e.ctrlKey && !e.metaKey) {
    // Keep the indentation, and indent one more level after `{`.
    const before = src.value.slice(0, src.selectionStart);
    const line = before.slice(before.lastIndexOf("\n") + 1);
    let indent = line.match(/^\s*/)[0];
    if (/\{\s*$/.test(line)) indent += "  ";
    e.preventDefault();
    insert("\n" + indent);
  } else if (e.key === "}") {
    // Dedent a closing brace typed on an otherwise blank line.
    const before = src.value.slice(0, src.selectionStart);
    const line = before.slice(before.lastIndexOf("\n") + 1);
    if (/^\s{2,}$/.test(line)) {
      e.preventDefault();
      src.setSelectionRange(src.selectionStart - 2, src.selectionStart);
      insert("}");
    }
  }
});

function setSource(text) {
  src.value = text;
  src.scrollTop = 0;
  render();
  localStorage.setItem(STORAGE_KEY, text);
  scheduleCompile(0);
}

function jumpTo(start, end) {
  src.focus();
  src.setSelectionRange(start, Math.max(end, start));
  const line = src.value.slice(0, start).split("\n").length;
  const lineHeight = parseFloat(getComputedStyle(src).lineHeight);
  src.scrollTop = Math.max(0, (line - 4) * lineHeight);
}

// -- Compiling -----------------------------------------------------------------

let compileTimer = 0;
let compileSeq = 0;
let compiled = null; // { ok, wasm?, errors? } for the current text
let wasmUrl = null;

function scheduleCompile(delay = 200) {
  clearTimeout(compileTimer);
  compileTimer = setTimeout(compileNow, delay);
}

async function compileNow() {
  const seq = ++compileSeq;
  const text = src.value;
  const r = await call({ type: "compile", source: text });
  if (seq !== compileSeq) return; // a newer edit superseded this one
  compiled = r;
  errors = r.ok ? [] : r.errors;
  render();
  showStatus(r);
  updateButtons();
}

function showStatus(r) {
  const status = $("status");
  const problems = $("problems");
  if (wasmUrl) URL.revokeObjectURL(wasmUrl);
  wasmUrl = null;
  if (r.ok) {
    wasmUrl = URL.createObjectURL(new Blob([r.wasm], { type: "application/wasm" }));
    const name = (src.value.match(/\bbot\s+([A-Za-z_]\w*)/)?.[1] ?? "bot").toLowerCase();
    status.innerHTML =
      `<span class="ok">✓ Compiles</span><span>${r.wasm.length.toLocaleString()} bytes of WebAssembly</span>` +
      `<a href="${wasmUrl}" download="${name}.wasm">Download .wasm</a>`;
    problems.hidden = true;
    return;
  }
  const n = r.errors.length;
  status.innerHTML = `<span class="bad">✗ ${n} error${n === 1 ? "" : "s"}</span><span>fix ${n === 1 ? "it" : "them"} to play</span>`;
  const list = $("problem-list");
  list.innerHTML = "";
  for (const e of r.errors) {
    const li = document.createElement("li");
    const b = document.createElement("button");
    b.innerHTML =
      `<span class="loc">Ln ${e.line}</span><span><span class="msg">${escapeHtml(e.message)}</span>` +
      (e.label ? ` <span class="label">— ${escapeHtml(e.label)}</span>` : "") + "</span>";
    b.addEventListener("click", () => jumpTo(e.start, e.end));
    li.append(b);
    list.append(li);
  }
  $("report").textContent = r.report;
  problems.hidden = false;
}

// -- Matches -------------------------------------------------------------------

let catalog = null;
let busy = false;
/** The worker measuring a bot, or null. It has its own so the editor and
 * matches keep working meanwhile. */
let scorer = null;

function updateButtons() {
  const can = !busy && compiled?.ok;
  $("play").disabled = !can;
  $("gauntlet").disabled = !can;
  $("score").disabled = scorer === null && !compiled?.ok;
  $("play").textContent = busy ? "Playing…" : "Play";
}

function opponents() {
  return [
    ...catalog.builtins.map((name, i) => ({ name, builtin: i })),
    ...catalog.examples.map((e) => ({ name: `${e.name}.gut`, source: e.source })),
  ];
}

function you() {
  return { name: "your bot", source: src.value };
}

function settings() {
  const clamp = (v, lo, hi, d) => (Number.isFinite(v) ? Math.min(hi, Math.max(lo, Math.round(v))) : d);
  const deals = clamp($("deals").valueAsNumber, 10, 20000, 1000);
  const seed = clamp($("seed").valueAsNumber, 0, 4294967295, 1);
  $("deals").value = deals;
  $("seed").value = seed;
  return { deals, seed };
}

/** "win", "loss" or "unclear" at 95% confidence. */
function outcome(r) {
  if (r.ci95 === null || Math.abs(r.bb100) <= r.ci95) return "unclear";
  return r.bb100 > 0 ? "win" : "loss";
}

const fmt = (x) => (x > 0 ? "+" : x < 0 ? "−" : "") + Math.abs(x).toFixed(1);

async function withBusy(f) {
  if (busy || !compiled?.ok) return;
  busy = true;
  updateButtons();
  try {
    await f();
  } catch (e) {
    showError(e.message);
  } finally {
    busy = false;
    updateButtons();
  }
}

function showError(message) {
  const card = $("result-card");
  card.hidden = false;
  $("result-title").textContent = "Something went wrong";
  card.querySelector(".big").hidden = true;
  $("axis").hidden = true;
  card.querySelector(".facts").hidden = true;
  $("verdict").className = "verdict";
  $("verdict").innerHTML = `<pre class="error-box">${escapeHtml(message)}</pre>`;
}

function playMatch() {
  return withBusy(async () => {
    const opp = opponents()[$("opponent").value];
    const { deals, seed } = settings();
    const { result: r } = await call({ type: "match", a: you(), b: opp, deals, seed });
    showResult(r, opp.name);
    showHands(r.samples, opp.name);
  });
}

function showResult(r, oppName) {
  const card = $("result-card");
  card.hidden = false;
  card.querySelector(".big").hidden = false;
  $("axis").hidden = false;
  card.querySelector(".facts").hidden = false;
  $("result-title").textContent = `Your bot vs ${oppName}`;

  const o = outcome(r);
  const num = $("bb100");
  num.textContent = fmt(r.bb100);
  num.className = "num " + (o === "unclear" ? "" : o);
  $("ci").textContent = r.ci95 === null ? "" : `± ${r.ci95.toFixed(1)}`;

  // Place the estimate and its interval on an axis centred on zero.
  const ci = r.ci95 ?? 0;
  const range = Math.max(50, Math.abs(r.bb100) + ci) * 1.15;
  const pos = (x) => `${50 + (x / range) * 50}%`;
  $("interval").style.left = pos(r.bb100 - ci);
  $("interval").style.width = `${(ci / range) * 100}%`;
  $("point").style.left = pos(r.bb100);
  $("point").style.background = o === "win" ? "var(--green)" : o === "loss" ? "var(--red)" : "var(--amber)";

  const verdict = $("verdict");
  verdict.className = `verdict ${o}`;
  verdict.textContent =
    o === "win" ? "Your bot wins." :
    o === "loss" ? `${oppName} wins.` :
    "Too close to call at 95%: play more deals.";

  $("f-hands").textContent = r.hands.toLocaleString();
  $("f-showdowns").textContent = `${Math.round((100 * r.showdowns) / r.hands)}%`;
  $("f-speed").textContent = Math.round(r.hands / (r.ms / 1000)).toLocaleString();
}

const STREETS = ["Preflop", "Flop", "Turn", "River"];
const SUIT = { c: "♣", d: "♦", h: "♥", s: "♠" };

function cardHtml(c) {
  const rank = c[0] === "T" ? "10" : c[0];
  const red = c[1] === "h" || c[1] === "d";
  return `<span class="pc${red ? " red" : ""}">${rank}${SUIT[c[1]]}</span>`;
}

const cardsHtml = (cs) => `<span class="cards">${cs.map(cardHtml).join("")}</span>`;

function showHands(samples, oppName) {
  const list = $("hands");
  list.innerHTML = "";
  samples.forEach((h, i) => {
    const me = h.a_seat;
    const who = (seat) => (seat === me ? '<span class="you">You</span>' : escapeHtml(oppName));
    let actions = "";
    let street = -1;
    for (const e of h.events) {
      if (e.street !== street) {
        street = e.street;
        actions += `${actions ? "<br>" : ""}<span class="street">${STREETS[street]}</span> `;
      } else {
        actions += " · ";
      }
      // "You raise", "calling-station raises".
      const s = e.seat === me ? "" : "s";
      const verb = e.action === "raise" ? `raise${s} to ${e.amount.toLocaleString()}` : `${e.action}${s}`;
      actions += `${who(e.seat)} ${verb}`;
    }
    const end =
      h.folded !== null ? `${h.folded === me ? "You fold" : `${escapeHtml(oppName)} folds`}` :
      "Showdown";
    const bb = h.delta / catalog.big_blind;
    const li = document.createElement("li");
    li.className = "hand";
    li.innerHTML =
      `<div class="hand-head"><span>Hand ${i + 1} · ${me === 0 ? "you have the button" : "they have the button"} · ${end}</span>` +
      `<span class="delta ${bb > 0 ? "win" : bb < 0 ? "loss" : ""}">${fmt(bb)} bb</span></div>` +
      `<div class="cards-line"><span>You ${cardsHtml(h.hole[me])}</span>` +
      `<span>Them ${h.showdown ? cardsHtml(h.hole[1 - me]) : '<span class="cards"><span class="pc">?</span><span class="pc">?</span></span>'}</span>` +
      (h.board.length ? `<span>Board ${cardsHtml(h.board)}</span>` : "") +
      `</div><div class="actions">${actions}</div>`;
    list.append(li);
  });
  $("hands-card").hidden = samples.length === 0;
}

function runGauntlet() {
  return withBusy(async () => {
    const { deals, seed } = settings();
    const field = opponents();
    const tbody = $("gauntlet-rows");
    tbody.innerHTML = "";
    const rows = field.map((o) => {
      const tr = document.createElement("tr");
      tr.innerHTML = `<td>${escapeHtml(o.name)}</td><td class="r"><span class="pm">…</span></td><td><span class="pill pending">waiting</span></td>`;
      tbody.append(tr);
      return tr;
    });
    rows[0].querySelector(".pill").textContent = "playing";
    $("gauntlet-card").hidden = false;
    await call({ type: "gauntlet", you: you(), opponents: field, deals, seed }, ({ progress, row }) => {
      const o = outcome(row);
      const label = o === "win" ? "beats" : o === "loss" ? "loses" : "unclear";
      rows[progress - 1].innerHTML =
        `<td>${escapeHtml(row.name)}</td>` +
        `<td class="r">${fmt(row.bb100)} <span class="pm">± ${row.ci95?.toFixed(1) ?? "∞"}</span></td>` +
        `<td><span class="pill ${o}">${label}</span></td>`;
      if (progress < rows.length) {
        rows[progress].querySelector(".pill").textContent = "playing";
      }
    });
  });
}

// What `arena exploit --quick` gives the other bots, for comparison.
const KNOWN_SCORES = [
  ["cfr", 0.9],
  ["exploiter.gut", 411.0],
  ["tight_aggro.gut", 519.1],
  ["value_bettor.gut", 715.2],
  ["trapper.gut", 901.3],
  ["profiler.gut", 944.2],
  ["lag.gut", 988.9],
  ["balanced.gut", 1015.1],
  ["push_fold.gut", 1059.1],
  ["maniac", 1482.8],
  ["calling-station", 2548.1],
];

async function scoreBot() {
  if (scorer) {
    stopScoring();
    $("score-card").hidden = true;
    return;
  }
  const { seed } = settings();
  const mine = startWorker();
  scorer = mine;
  $("score").textContent = "Stop";
  $("score-card").hidden = false;
  $("score-result").hidden = true;
  $("score-running").hidden = false;
  $("score-error").hidden = true;
  $("score-bar").value = 0;
  $("score-step").textContent = "Dealing practice hands.";
  try {
    const { result } = await call(
      { type: "score", bot: you(), seed },
      ({ progress }) => {
        $("score-bar").value = progress;
        if (progress > 0) $("score-step").textContent = "Studying your bot and building a strategy to beat it.";
      },
      mine,
    );
    if (scorer === mine) showScore(result);
  } catch (e) {
    $("score-error").textContent = e.message;
    $("score-error").hidden = false;
  }
  if (scorer === mine) stopScoring();
}

function stopScoring() {
  scorer.terminate();
  scorer = null;
  $("score").textContent = "How beatable is it?";
  $("score-running").hidden = true;
  updateButtons();
}

function showScore(r) {
  const beaten = r.bb100 > r.ci95;
  $("score-num").textContent = fmt(-r.bb100);
  $("score-num").className = `num ${beaten ? "loss" : ""}`;
  $("score-ci").textContent = `± ${r.ci95.toFixed(1)}`;
  $("score-verdict").textContent = beaten
    ? "A strategy built to beat your bot wins this much from it."
    : "Nothing it tried beats your bot. That is rare.";
  const rows = [...KNOWN_SCORES.map(([name, loss]) => ({ name, loss })), { name: "your bot", loss: r.bb100, you: true }];
  rows.sort((a, b) => a.loss - b.loss);
  $("score-rows").innerHTML = rows
    .map((b) => `<tr class="${b.you ? "you" : ""}"><td>${escapeHtml(b.name)}</td><td class="r">${fmt(-Math.round(b.loss)).replace(".0", "")}</td></tr>`)
    .join("");
  $("score-result").hidden = false;
}

// -- Start-up --------------------------------------------------------------------

async function start() {
  const r = await call({ type: "catalog" });
  catalog = r.catalog;

  const load = $("load");
  for (const e of catalog.examples) load.add(new Option(`${e.name}.gut`, e.name));
  load.addEventListener("change", () => {
    const e = catalog.examples.find((x) => x.name === load.value);
    setSource(e ? e.source : STARTER);
  });

  const opp = $("opponent");
  opponents().forEach((o, i) => opp.add(new Option(o.name, i)));
  opp.value = String(catalog.builtins.indexOf("tight-aggro"));

  $("play").addEventListener("click", playMatch);
  $("gauntlet").addEventListener("click", runGauntlet);
  $("score").addEventListener("click", scoreBot);

  setSource(localStorage.getItem(STORAGE_KEY) ?? STARTER);
}

render();
start().catch((e) => {
  $("status").innerHTML = `<span class="bad">Could not load the compiler:</span> ${escapeHtml(e.message)}`;
});
