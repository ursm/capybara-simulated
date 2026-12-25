// The Reporting API's page half (https://w3c.github.io/reporting/ §4): a report generated in this realm — a Content Security
// Policy violation's (csp.js) — shown to its ReportingObservers and kept in its report buffer, then on its way to the endpoint
// it names (reporting.rs, the endpoints of the realm's response; the host sends it). A report and its body are dictionaries,
// as the draft has them: plain objects. (Chrome 159 and Firefox 162 make them of interfaces the draft had before —
// `CSPViolationReportBody`, a `toJSON` on each)

import { defineReportingObserver } from './generated/bindings.js';
import { callbackRetired, slotsOf } from './webidl.js';
import { logThrew } from './console.js';
import { builtList, dom, hooksOf, hostObject, hostSteps, listIncludes, listIndexOf, listPush, listSlice, listSplice, newList, realmGlobalOf, realmHooks } from './engine.js';
import { queueTask } from './timers.js';
import { jsonParse, jsonStringify, reflectApply } from './intrinsics.js';

// The registered reporting observers, and the report buffer: `[type, url, body]` each, its body a JSON text, the last
// BUFFERED of a type.
const observers = newList();
const buffer = newList();
const BUFFERED = 100;

const observerOf = (o) => slotsOf(o, 'ReportingObserver');
export const ReportingObserver = defineReportingObserver({
  construct(slots, callback, options) {
    slots.callback = callback;
    slots.types = options.types;
    slots.buffered = options.buffered;
    slots.queue = newList();
  },
  observe(o) {
    const s = observerOf(o);
    if (listIndexOf(observers, o) < 0) listPush(observers, o);
    if (!s.buffered) return;
    s.buffered = false;
    for (let i = 0; i < buffer.length; i++) {
      const report = buffer[i];
      queueTask(() => addReport(report, o));
    }
  },
  disconnect(o) {
    const i = listIndexOf(observers, o);
    if (i >= 0) listSplice(observers, i, 1);
  },
  takeRecords(o) {
    return takeReports(observerOf(o));
  }
});
function takeReports(s) {
  const reports = s.queue;
  s.queue = newList();
  return builtList(reports);
}

// "Generate and queue a report" (§3.4.1) of `type`, visible to ReportingObservers, its body the JSON text `body`, for the
// endpoint named `destination`.
export function generateReport(type, destination, body) {
  const report = [type, dom.reportUrl(), body];
  for (let i = 0; i < observers.length; i++) addReport(report, observers[i]);
  listPush(buffer, report);
  // (…one more than a type's share dropping its first)
  let count = 0, first = -1;
  for (let i = buffer.length - 1; i >= 0; i--) if (buffer[i][0] === type) { count++; first = i; }
  if (count > BUFFERED) listSplice(buffer, first, 1);
  sendReport(type, destination, body);
}
function sendReport(type, destination, body) {
  const delivery = dom.reportDelivery(destination, type, body);
  if (delivery !== undefined) hostObject.sendReport(delivery[0], delivery[1]);
}

// A Content Security Policy's report of a script's hash (csp.rs `report_hash`), a task of realm `realm`'s event loop:
// on its way to its endpoint alone — "csp hash reports are not visible to ReportingObservers".
hostSteps.cspHashReport = (realm, endpoint, body) => {
  const g = realm === realmHooks.realmId() ? globalThis : realmGlobalOf(realm);
  if (g) hooksOf(g).cspHashReport(endpoint, body);
};
realmHooks.cspHashReport = (endpoint, body) => sendReport('csp-hash', endpoint, body);

// WebDriver's "Generate Test Report" (§7.1), for this realm.
hostSteps.generateTestReport = (message) => generateReport('test', 'default', jsonStringify({ __proto__: null, message }));

// "Add report to observer" (§4.3): the first queued to it queueing the task that notifies every one registered by now — one
// disconnected before it runs too (reporting/disconnect.html).
function addReport(report, o) {
  const s = observerOf(o);
  if (s.types !== undefined && s.types.length > 0 && !listIncludes(s.types, report[0])) return;
  listPush(s.queue, { body: jsonParse(report[2]), type: report[0], url: report[1] });
  if (s.queue.length !== 1) return;
  const registered = listSlice(observers);
  queueTask(() => notifyObservers(registered));
}
// "Invoke reporting observers with notify list" (§4.4).
function notifyObservers(notifyList) {
  for (let i = 0; i < notifyList.length; i++) {
    const o = notifyList[i];
    const s = observerOf(o);
    if (s.queue.length === 0 || callbackRetired(s.callback)) continue;
    const reports = takeReports(s);
    try { reflectApply(s.callback, o, [reports, o]); }
    catch (e) {
      try { realmHooks.reportCallbackError(s.callback, e); } catch (_) { logThrew('ReportingObserver callback', e); }
    }
  }
}
