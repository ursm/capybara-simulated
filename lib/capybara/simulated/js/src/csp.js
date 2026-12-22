// Content Security Policy's violation reports (CSP Level 3 §5.5 "report a violation"): the `securitypolicyviolation`
// event the engine's checks queue (csp.rs `flush`) — its policies, its checks and the task its own — and what is delivered
// of it past the event.

import { Event } from './events.js';
import { fireEvent } from './dispatch.js';
import { defineSecurityPolicyViolationEvent } from './generated/bindings.js';
import { nodeDocumentOf } from './native-query-shadow.js';
import { isConnected } from './walk.js';
import { hooksOf, hostObject, hostSteps, realmGlobalOf, realmHooks } from './engine.js';
import { generateReport } from './reporting.js';

export const SecurityPolicyViolationEvent = defineSecurityPolicyViolationEvent(Event);

// A violation realm `realm`'s checks found, a task of its event loop: fired in that realm (`fields` and `delivery` csp.rs
// `report`'s).
hostSteps.securityPolicyViolation = (realm, element, fields, delivery) => {
  const g = realm === realmHooks.realmId() ? globalThis : realmGlobalOf(realm);
  if (g) hooksOf(g).securityPolicyViolation(element, fields, delivery);
};
// …at its element — none where it has none, or the element's shadow-including root is no longer this document — else at
// the document, or at a worker's global, which has none, bubbling and composed. Then its reports: the requests of its
// policy's `report-uri` sent, or the report its `report-to` asks for generated.
realmHooks.securityPolicyViolation = (element, fields, delivery) => {
  const doc = globalThis.document;
  const target = element !== null && isConnected(element) && nodeDocumentOf(element) === doc ? element : doc ?? globalThis;
  fireEvent(target, new SecurityPolicyViolationEvent('securitypolicyviolation', {
    __proto__: null,
    bubbles: true,
    composed: true,
    documentURI: fields[0],
    referrer: fields[1],
    blockedURI: fields[2],
    effectiveDirective: fields[3],
    violatedDirective: fields[3],
    originalPolicy: fields[4],
    sourceFile: fields[5],
    sample: fields[6],
    disposition: fields[7],
    statusCode: fields[8],
    lineNumber: fields[9],
    columnNumber: fields[10]
  }));
  if (delivery === undefined) return;
  if (typeof delivery[0] === 'string') {
    generateReport('csp-violation', delivery[0], delivery[1]);
  } else {
    for (let i = 0; i < delivery.length; i++) hostObject.sendReport(delivery[i][0], delivery[i][1]);
  }
};
