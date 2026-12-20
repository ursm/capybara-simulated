// The Console Standard's `console` namespace (its binding generated from the IDL: `defineConsoleNamespace`), its Logger
// the Ruby `log_console` host fn, each line at the log level the standard names.
//
// Tracing is gated behind a flag the host sets (the `setTraceActive` step, which
// Ruby flips from `start_trace` / `clear_trace!`). When false, the logger short-
// circuits before doing any formatting work — Stimulus-heavy apps
// emit `console.debug` on every controller connect, and the V8 → Ruby
// round-trip is ~6μs per call. The fast-path return matters: without
// the gate the cost compounded across the find/dispatch hot path.
import { appendTo, jsonStringify } from './webidl.js';
import { defineConsoleNamespace } from './generated/bindings.js';
import { dom, hostObject, hostSteps, NO_ARGUMENTS } from './engine.js';
import { arrayJoin, InternalMap, InternalWeakSet, objectToString, reflectApply } from './intrinsics.js';

function consoleFmt(v, seen) {
  if (v && typeof v === 'object') {
    // (…an Error or a DOMException of any realm: a frame's is no instance of this realm's Error)
    const tag = reflectApply(objectToString, v, NO_ARGUMENTS);
    if (tag === '[object Error]' || tag === '[object DOMException]') return v.stack || (v.name + ': ' + v.message);
    if (seen.has(v)) return '[Circular]';
    seen.add(v);
    try { return jsonStringify(v); } catch (_) { return String(v); }
  }
  return v;
}

// Primitive-only fast path: most app logs are strings / numbers,
// skip the WeakSet + arg-array allocation when there's no object.
function consoleJoin(args) {
  let needsFormat = false;
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    if (a !== null && typeof a === 'object') { needsFormat = true; break; }
  }
  if (!needsFormat) return reflectApply(arrayJoin, args, [' ']);
  const seen = new InternalWeakSet();
  // (…joined as they are formatted, as `join` would — undefined and null as '' — with no list made: one with no
  // prototype is off `join`'s fast path)
  let out = '';
  for (let i = 0; i < args.length; i++) {
    const piece = consoleFmt(args[i], seen);
    out += (i === 0 ? '' : ' ') + (piece == null ? '' : `${piece}`);
  }
  return out;
}

// Module-local, so the hot path reads no property on every `console.debug`.
let traceActive = false;

hostSteps.setTraceActive = function (v) {
  traceActive = !!v;
};

// The group stack's depth, which indents each line printed inside a group (the standard's Printer), and the count map
// and timer table, by label — each the namespace's, so this realm's.
let groupDepth = 0;
const counts = new InternalMap(), timers = new InternalMap();

// Logger(logLevel, args) — `data` its args, an array or a function's `arguments` — printed as one line.
function logger(level, data) {
  if (!traceActive) return;
  try { hostObject.logConsole(level, printed(data)); } catch (_) {}
}
// (…the line `data` prints, indented by the group it is printed in)
function printed(data) {
  let line = consoleJoin(data);
  for (let i = 0; i < groupDepth; i++) line = '  ' + line;
  return line;
}
// …and the line a timer prints, `label: <duration>` (implementation-defined; Chrome's), first of `data`.
function timerLine(level, label, data, end) {
  const start = timers.get(label);
  if (start === undefined) { logger('warn', [`Timer '${label}' does not exist`]); return; }
  if (end) timers.delete(label);
  logger(level, prepended(`${label}: ${dom.hrNow() - start} ms`, data));
}
// (…`first`, then `data`'s, in a list a page's Array.prototype has no part in)
function prepended(first, data) {
  const list = [first];
  for (let i = 0; i < data.length; i++) appendTo(list, data[i]);
  return list;
}

// What the platform itself reports — an uncaught exception, an unhandled rejection, a driver diagnostic — logged as
// `console.error` logs, but by the platform's own function: a page that spied on or silenced `console.error` sees none
// of it, as Chrome reports these to its devtools without calling the page's.
export function logError() {
  logger('error', arguments);
}
// …and an uncaught exception or unhandled rejection, `e`, of the page's — which no handler of the page's cancelled — told
// the host as the page error it is, beside the line (Browser#page_console: a Playwright `pageerror`): its name, message
// and stack, of `e` an Error of any realm, else its string as the message.
export function logUncaught(e, ...data) {
  if (!traceActive) return;
  try {
    const native = dom.isNativeError(e);
    const error = native ? [`${e.name}`, `${e.message}`, `${e.stack ?? ''}`] : ['Error', dom.thrownText(e), ''];
    hostObject.logConsole('pageerror', printed(data), error);
  } catch (_) {}
}

defineConsoleNamespace({
  assert(condition, data) {
    if (condition) return;
    // (…"Assertion failed", the first of `data` where that is a string, before it — Console Standard §1.1.1)
    if (data.length === 0) data = ['Assertion failed'];
    else if (typeof data[0] === 'string') data[0] = `Assertion failed: ${data[0]}`;
    else data = prepended('Assertion failed', data);
    logger('assert', data);
  },
  clear() { groupDepth = 0; },
  debug: (data) => logger('debug', data),
  error: (data) => logger('error', data),
  info: (data) => logger('info', data),
  log: (data) => logger('log', data),
  table: (tabularData) => logger('table', [tabularData]),
  trace: (data) => logger('trace', data),
  warn: (data) => logger('warn', data),
  dir: (item) => logger('dir', [item]),
  dirxml: (data) => logger('dirxml', data),
  count(label) {
    const n = (counts.get(label) ?? 0) + 1;
    counts.set(label, n);
    logger('count', [`${label}: ${n}`]);
  },
  countReset(label) {
    if (counts.has(label)) counts.set(label, 0);
    else logger('warn', [`Count for '${label}' does not exist`]);
  },
  group(data) { logger('group', data); groupDepth++; },
  groupCollapsed(data) { logger('groupCollapsed', data); groupDepth++; },
  groupEnd() { if (groupDepth > 0) groupDepth--; },
  time(label) {
    if (timers.has(label)) logger('warn', [`Timer '${label}' already exists`]);
    else timers.set(label, dom.hrNow());
  },
  timeLog: (label, data) => timerLine('timeLog', label, data, false),
  timeEnd: (label) => timerLine('timeEnd', label, NO_ARGUMENTS, true)
});

// Shared `[csim] <label> threw:` log helper — every module that
// catches inside a try/catch around app callbacks (timers, MO
// callbacks, event listeners, IO callbacks, …) uses this shape.
// Centralising standardises whether to log `.stack` vs `.message`
// (we prefer stack for diagnostics, fall back to message).
export function logThrew(label, e) {
  try {
    const detail = e && (e.stack || e.message) || String(e);
    logError('[csim] ' + label + ' threw:', detail);
  } catch (_) {}
}
