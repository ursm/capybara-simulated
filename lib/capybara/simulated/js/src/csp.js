// Content Security Policy's violation reports (CSP Level 3 §5.5 "report a violation"): the `securitypolicyviolation`
// event the engine's checks queue (csp.rs `flush`) — its policies, its checks and the task its own.

import { Event } from './events.js';
import { fireEvent } from './dispatch.js';
import { defineSecurityPolicyViolationEvent } from './generated/bindings.js';
import { referrerOf } from './document-state.js';
import { nodeDocumentOf } from './native-query-shadow.js';
import { isConnected } from './walk.js';
import { hooksOf, hostSteps, realmGlobalOf, realmHooks } from './engine.js';

export const SecurityPolicyViolationEvent = defineSecurityPolicyViolationEvent(Event);

// A violation realm `realm`'s checks found, a task of its event loop: fired in that realm (`fields` csp.rs `flush`'s).
hostSteps.securityPolicyViolation = (realm, element, fields) => {
  const g = realm === realmHooks.realmId() ? globalThis : realmGlobalOf(realm);
  if (g) hooksOf(g).securityPolicyViolation(element, fields);
};
// …at its element — none where it has none, or the element's shadow-including root is no longer this document — else at
// the document, or at a worker's global, which has none, bubbling and composed.
realmHooks.securityPolicyViolation = (element, fields) => {
  const doc = globalThis.document;
  const target = element !== null && isConnected(element) && nodeDocumentOf(element) === doc ? element : doc ?? globalThis;
  fireEvent(target, new SecurityPolicyViolationEvent('securitypolicyviolation', {
    __proto__: null,
    bubbles: true,
    composed: true,
    documentURI: fields[0],
    referrer: doc === undefined ? '' : referrerOf(doc) ?? '',
    blockedURI: fields[1],
    effectiveDirective: fields[2],
    violatedDirective: fields[2],
    originalPolicy: fields[3],
    sourceFile: fields[4],
    sample: fields[5],
    disposition: fields[6],
    statusCode: fields[7],
    lineNumber: fields[8],
    columnNumber: fields[9]
  }));
};
