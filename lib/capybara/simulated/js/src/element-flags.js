import { nidOf } from './node-identity.js';
import { dom } from './engine.js';

// The flags of an element's own steps that no attribute carries — the engine's (element_flags.rs,
// `NodeData::element_flags`), one bit each.
// A `<select>` has a `<selectedcontent>` it keeps mirroring its selection (custom-elements.js).
export { SELECT_HAS_SELECTED_CONTENT } from './generated/engine/element_flags.js';

// A select or a selectedcontent was connected before: its re-insertion re-snapshots.
export { EVER_CONNECTED } from './generated/engine/element_flags.js';

// A `<form>` is constructing its entry list (HTML §4.10.21.4): a submission meanwhile does nothing. (…and its bit 4, firing
// its submission events, is the engine's alone: form_entries.rs `formSubmitNext`)
export { FORM_CONSTRUCTING_ENTRY_LIST } from './generated/engine/element_flags.js';

// (…and bit 6, a `<style>`'s queued `load` for the sheet it has, is the engine's alone: link_loads.rs `styleLoadBegin`)
// A `<script>` has filed the resource timing entry of its fetch: the parser's connect pass and the insertion steps
// that fetch it both may, and one entry is its fetch's (the engine's to set: subresource_obtain.rs `classic_answer`).
export { SCRIPT_TIMING_FILED } from './generated/engine/element_flags.js';
// A select's selectedcontent update is running, which an update it causes waits out.
export const SELECT_IN_UPDATE              = 1 << 2;
// …is locked for reset (§4.10.22): a reset nested in its `reset` event does nothing.
export const FORM_LOCKED_FOR_RESET         = 1 << 5;

export const elementFlag = (el, flag) => (dom.elementFlags(nidOf(el)) & flag) !== 0;
export const setElementFlag = (el, flag, on) => dom.setElementFlags(nidOf(el), flag, on ? flag : 0);
