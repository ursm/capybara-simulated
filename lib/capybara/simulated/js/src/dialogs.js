// `window.alert` / `confirm` / `prompt` route through
// `modalDialog` (Ruby host fn). The Ruby side checks the active
// `accept_modal` / `dismiss_modal` handler stack and returns
// whatever the handler produced — true/false for confirm, the
// response string for prompt, null for alert. (…of the realm that raised it, whose window a handler is for:
// Browser#handle_modal)
import { logError } from './console.js';
import { SANDBOXED_MODALS, sandboxed } from './document-origin.js';
import { dom, hostObject, realmHooks } from './engine.js';

// HTML "cannot show simple dialogs" (and `print()`'s step 1): a document sandboxed against modals — no `allow-modals`,
// the engine's (realm_location.rs `sandboxed`) — shows none, the call ignored and said so, in Chrome's words
// (measured).
// (…none either while the document is being unloaded, or asked whether it may be: HTML's dialogs return while its unload
// counter is above 0 — Chrome's "Blocked alert() during unload")
// (…nor for a document no longer fully active — a frame navigated, a script still holding its window's functions — which
// has no window on screen to show one over, nor a host left to answer it: HTML's "optionally, return true", silently)
function modalRefused(name) {
  if (!dom.documentFullyActive()) return true;
  if (dom.unloading(realmHooks.realmId())) {
    logError(`Blocked ${name}() during unload.`);
    return true;
  }
  if (!sandboxed(SANDBOXED_MODALS)) return false;
  logError(`Ignored call to '${name}()'. The document is sandboxed, and the 'allow-modals' keyword is not set.`);
  return true;
}

export function alert(message) {
  if (modalRefused('alert')) return;
  hostObject.modalDialog('alert', String(message == null ? '' : message), null, realmHooks.realmId());
}

export function confirm(message) {
  if (modalRefused('confirm')) return false;
  return !!hostObject.modalDialog('confirm', String(message == null ? '' : message), null, realmHooks.realmId());
}

export function prompt(message, def) {
  if (modalRefused('prompt')) return null;
  return hostObject.modalDialog('prompt', String(message == null ? '' : message),
                                  def == null ? '' : String(def), realmHooks.realmId());
}

// `print()` — which prints nothing here, but says so where a sandbox refuses it.
export function print() {
  modalRefused('print');
}
