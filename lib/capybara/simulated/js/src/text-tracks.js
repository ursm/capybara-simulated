// HTML's timed text tracks (§4.8.11.11) and WebVTT's cues: the bindings of the engine's (text_tracks.rs) — which tracks a
// media element has, their modes, their files' loading, their cues' order and which of them are active as it plays, and
// every event these owe. A TextTrack's and a VTTCue's object holds the engine's state of it (`state`), and here is kept
// which object is whose: a `<track>` element's track by the element, one `addTextTrack()` made by its media element and
// its key there, a cue by its track and its key.
//
// The interfaces are made as a realm first needs one (interface-objects.js), as the SVG DOM's values are: a page that
// never asks for them has none.
import { LAZY_INTERFACES, textTracksDefinitions } from './generated/bindings.js';
import { NODE_FRAGMENT, NODE_TEXT } from './constants.js';
import { appendChild, createFactoryElement, madeBy, setAttribute } from './dom-nodes.js';
import { DOMException } from './dom-exception.js';
import { fireEvent } from './dispatch.js';
import { dom, hostSteps, listPop, listPush, newList } from './engine.js';
import { Event, EventTarget, installEventHandlerAttrs } from './events.js';
import { interfacesMade, registerLazyInterfaces } from './interface-objects.js';
import { InternalMap, InternalSet } from './intrinsics.js';
import { rareDataOf, realmMember } from './native-query-shadow.js';
import { PLATFORM, registerInterfacesMadeAsAsked, slotsOf } from './webidl.js';

// What a track's and a cue's members read and write, by the codes the engine names them with, and the steps a cue's text
// is made by.
import { KIND, LABEL, LANGUAGE, TRACK_ID, MODE } from './generated/engine/text_tracks.js';
import { CUE_KEY, IN_TRACK, CUE_ID, START_TIME, END_TIME, PAUSE_ON_EXIT, CUE_TEXT } from './generated/engine/text_tracks.js';
import { CUE_VERTICAL, SNAP_TO_LINES, LINE, CUE_LINE_ALIGN, POSITION, CUE_POSITION_ALIGN, SIZE, CUE_ALIGN } from './generated/engine/text_tracks.js';
import { STEP_CLOSE, STEP_TEXT, STEP_TIMESTAMP } from './generated/engine/text_tracks.js';

registerInterfacesMadeAsAsked(new InternalSet(LAZY_INTERFACES.textTracks), (name) => (o) => slotsOf(o, name) !== undefined);

let made = null;
const textTrackInterfaces = () => (made ??= makeInterfaces());
registerLazyInterfaces(LAZY_INTERFACES.textTracks, (name) => textTrackInterfaces()[name]);

// The TextTrack of a `<track>` element, and that `key` names of those `addTextTrack()` made for a media element: the one
// the engine names `track` by, either, in the media element's list.
export const textTrackOf = realmMember('textTrackOf', (el) => (
  rareDataOf(el, true).textTrack ??= new (textTrackInterfaces().TextTrack)(PLATFORM, { state: dom.textTrack(el), element: el })
));
const trackNamed = (media, track) => (typeof track === 'number' ? rareDataOf(media)?.addedTextTracks?.get(track) : textTrackOf(track));
// A media element's `textTracks`, one object.
export const textTracksOf = realmMember('textTracksOf', (media) => (
  rareDataOf(media, true).textTracks ??= new (textTrackInterfaces().TextTrackList)(PLATFORM, media)
));
export const addTextTrack = realmMember('addTextTrack', (media, kind, label, language) => {
  const added = dom.textTrackAdd(media, kind, label, language), rare = rareDataOf(media, true);
  const track = new (textTrackInterfaces().TextTrack)(PLATFORM, { state: added[1], element: media });
  (rare.addedTextTracks ??= new InternalMap()).set(added[0], track);
  return track;
});

// What the engine fires its events at: an object only where a page has it — one it never asked for has no listener.
const madeTrack = (media, track) => (typeof track === 'number' ? trackNamed(media, track) : rareDataOf(track)?.textTrack);
hostSteps.textTrackOf = madeTrack;
hostSteps.textTrackListOf = (media) => rareDataOf(media)?.textTracks;
hostSteps.textTrackCueOf = (media, track, key) => {
  const of = madeTrack(media, track);
  return of && slotsOf(of, 'TextTrack').made.get(key);
};
// …and the `addtrack` or `removetrack` of a media element's list, whose event has the track.
hostSteps.fireTrackEvent = realmMember('fireTrackEvent', (media, type, track) => {
  const list = rareDataOf(media)?.textTracks;
  if (!list) return;
  const init = { __proto__: null, bubbles: false, cancelable: false, composed: false, track: trackNamed(media, track) };
  fireEvent(list, new (textTrackInterfaces().TrackEvent)(PLATFORM, type, init));
});

function makeInterfaces() {
  const define = textTracksDefinitions();
  const stateOf = (o, name) => slotsOf(o, name).state;

  const TextTrackList = define.defineTextTrackList(EventTarget, {
    init(slots, media) { slots.media = media; },
    getter(list, index) {
      const { media } = slotsOf(list, 'TextTrackList'), track = dom.textTrackAt(media, index);
      return track === undefined ? null : trackNamed(media, track);
    },
    get_length: (list) => dom.textTrackCount(slotsOf(list, 'TextTrackList').media),
    getTrackById(list, id) {
      const { media } = slotsOf(list, 'TextTrackList'), track = dom.textTrackById(media, id);
      return track === undefined ? null : trackNamed(media, track);
    },
    installEventHandlers: installEventHandlerAttrs
  });

  // A list of the cues of a track, or of the active ones.
  const cueLists = define.defineTextTrackCueList({
    init(slots, track, active) {
      slots.track = track;
      slots.active = active;
    },
    getter: ({ track, active }, index) => cueOf(track, dom.textTrackCueAt(stateOf(track, 'TextTrack'), active, index)),
    get_length: ({ track, active }) => dom.textTrackCueCount(stateOf(track, 'TextTrack'), active),
    getCueById: ({ track, active }, id) => cueOf(track, dom.textTrackCueById(stateOf(track, 'TextTrack'), active, id))
  });
  // …a cue as the engine answers one: the key of an object there is, else the state to make it of — with the region its
  // file gave it, one object for its cues.
  function cueOf(track, cue) {
    if (cue === undefined) return null;
    const { made, regions } = slotsOf(track, 'TextTrack');
    if (typeof cue === 'number') return made.get(cue);
    const region = dom.vttCueRegion(cue);
    if (region !== null && !regions.has(region[0])) regions.set(region[0], new VTTRegion(PLATFORM, region));
    const object = new VTTCue(PLATFORM, { state: cue, track, region: region === null ? null : regions.get(region[0]) });
    made.set(dom.vttCueGet(cue, CUE_KEY), object);
    return object;
  }

  const trackGet = (member) => (track) => dom.textTrackGet(stateOf(track, 'TextTrack'), member);
  const cueListOf = (slot, active) => (track) => {
    const slots = slotsOf(track, 'TextTrack');
    return dom.textTrackGet(slots.state, MODE) === 'disabled' ? null : (slots[slot] ??= cueLists.create(track, active));
  };
  const TextTrack = define.defineTextTrack(EventTarget, {
    // (…its element held: a `<track>`, or the media element that made it)
    init(slots, { state, element }) {
      slots.state = state;
      slots.element = element;
      slots.made = new InternalMap();
      slots.regions = new InternalMap();
      slots.cues = slots.activeCues = undefined;
    },
    get_kind: trackGet(KIND),
    get_label: trackGet(LABEL),
    get_language: trackGet(LANGUAGE),
    get_id: trackGet(TRACK_ID),
    // (…an in-band track's: none here is one)
    get_inBandMetadataTrackDispatchType: () => '',
    get_mode: trackGet(MODE),
    set_mode(track, mode) { dom.textTrackSetMode(stateOf(track, 'TextTrack'), mode); },
    get_cues: cueListOf('cues', false),
    get_activeCues: cueListOf('activeCues', true),
    addCue(track, cue) {
      const slots = slotsOf(cue, 'TextTrackCue'), key = dom.vttCueGet(slots.state, CUE_KEY), was = slots.track;
      if (was !== null) slotsOf(was, 'TextTrack').made.delete(key);
      slots.track = track;
      slotsOf(track, 'TextTrack').made.set(key, cue);
      dom.textTrackAddCue(stateOf(track, 'TextTrack'), slots.state);
    },
    removeCue(track, cue) {
      const slots = slotsOf(cue, 'TextTrackCue');
      if (!dom.textTrackRemoveCue(stateOf(track, 'TextTrack'), slots.state)) {
        throw new DOMException("Failed to execute 'removeCue' on 'TextTrack': The specified cue is not listed in the TextTrack's list of cues.", 'NotFoundError');
      }
      slotsOf(track, 'TextTrack').made.delete(dom.vttCueGet(slots.state, CUE_KEY));
      slots.track = null;
    },
    installEventHandlers: installEventHandlerAttrs
  });

  const cueState = (cue) => stateOf(cue, 'TextTrackCue');
  const cueGet = (member) => (cue) => dom.vttCueGet(cueState(cue), member);
  const cueSet = (member) => (cue, value) => { dom.vttCueSet(cueState(cue), member, value); };
  // (…an end that is no number, or the time before all: a TypeError, Infinity a cue's that never ends)
  function checkEnd(time, during) {
    if (time !== time || time === -Infinity) throw new TypeError(`${during}The provided double value is non-finite.`);
  }
  const TextTrackCue = define.defineTextTrackCue(EventTarget, {
    // (…none for one the engine took out of its track: a `<track>`'s file changed)
    get_track: (cue) => (cueGet(IN_TRACK)(cue) ? slotsOf(cue, 'TextTrackCue').track : null),
    get_id: cueGet(CUE_ID),
    set_id: cueSet(CUE_ID),
    get_startTime: cueGet(START_TIME),
    set_startTime: cueSet(START_TIME),
    get_endTime: cueGet(END_TIME),
    set_endTime(cue, time) {
      checkEnd(time, "Failed to set the 'endTime' property on 'TextTrackCue': ");
      dom.vttCueSet(cueState(cue), END_TIME, time);
    },
    get_pauseOnExit: cueGet(PAUSE_ON_EXIT),
    set_pauseOnExit: cueSet(PAUSE_ON_EXIT),
    installEventHandlers: installEventHandlerAttrs
  });
  // A percentage's setter: one outside 0 to 100 an IndexSizeError.
  const percentage = (name, member) => (cue, value) => {
    if (typeof value === 'number') checkPercentage(value, name, 'VTTCue');
    dom.vttCueSet(cueState(cue), member, value);
  };
  function checkPercentage(value, name, of) {
    if (value >= 0 && value <= 100) return;
    throw new DOMException(`Failed to set the '${name}' property on '${of}': The value provided (${value}) is outside the range [0, 100].`, 'IndexSizeError');
  }
  const VTTCue = define.defineVTTCue(TextTrackCue, {
    construct(slots, start, end, text) {
      checkEnd(end, "Failed to construct 'VTTCue': ");
      slots.state = dom.vttCue(start, end, text);
      slots.track = slots.region = null;
    },
    init(slots, { state, track, region }) {
      slots.state = state;
      slots.track = track;
      slots.region = region;
    },
    get_region: (cue) => slotsOf(cue, 'TextTrackCue').region,
    set_region(cue, region) { slotsOf(cue, 'TextTrackCue').region = region; },
    get_vertical: cueGet(CUE_VERTICAL),
    set_vertical: cueSet(CUE_VERTICAL),
    get_snapToLines: cueGet(SNAP_TO_LINES),
    set_snapToLines: cueSet(SNAP_TO_LINES),
    get_line: cueGet(LINE),
    set_line: cueSet(LINE),
    get_lineAlign: cueGet(CUE_LINE_ALIGN),
    set_lineAlign: cueSet(CUE_LINE_ALIGN),
    get_position: cueGet(POSITION),
    set_position: percentage('position', POSITION),
    get_positionAlign: cueGet(CUE_POSITION_ALIGN),
    set_positionAlign: cueSet(CUE_POSITION_ALIGN),
    get_size: cueGet(SIZE),
    set_size: percentage('size', SIZE),
    get_align: cueGet(CUE_ALIGN),
    set_align: cueSet(CUE_ALIGN),
    get_text: cueGet(CUE_TEXT),
    set_text: cueSet(CUE_TEXT),
    getCueAsHTML: (cue) => fragmentOf(dom.vttCueNodes(cueState(cue)))
  });

  // A region's members, as a file gives them (text_tracks.rs `vttCueRegion`), after its key.
  const regionPercentage = (name) => (region, value) => {
    checkPercentage(value, name, 'VTTRegion');
    slotsOf(region, 'VTTRegion')[name] = value;
  };
  const regionSet = (name) => (region, value) => { slotsOf(region, 'VTTRegion')[name] = value; };
  const VTTRegion = define.defineVTTRegion({
    construct(slots) { this.init(slots, [0, '', 100, 3, 0, 100, 0, 100, '']); },
    init(slots, region) {
      slots.id = region[1];
      slots.width = region[2];
      slots.lines = region[3];
      slots.regionAnchorX = region[4];
      slots.regionAnchorY = region[5];
      slots.viewportAnchorX = region[6];
      slots.viewportAnchorY = region[7];
      slots.scroll = region[8];
    },
    set_id: regionSet('id'),
    set_width: regionPercentage('width'),
    set_lines: regionSet('lines'),
    set_regionAnchorX: regionPercentage('regionAnchorX'),
    set_regionAnchorY: regionPercentage('regionAnchorY'),
    set_viewportAnchorX: regionPercentage('viewportAnchorX'),
    set_viewportAnchorY: regionPercentage('viewportAnchorY'),
    set_scroll: regionSet('scroll')
  });

  return interfacesMade({
    __proto__: null, TextTrackList, TextTrack, TextTrackCueList: cueLists.interface, TextTrackCue, TrackEvent: define.defineTrackEvent(Event),
    VTTCue, VTTRegion
  });
}

// The fragment a cue's text is (WebVTT §6.5), of the steps the engine parsed it to (`vttCueNodes`).
function fragmentOf(steps) {
  const doc = globalThis.document, fragment = madeBy(doc, 'nodeOfType', NODE_FRAGMENT, undefined, doc);
  const open = newList();
  let into = fragment;
  for (let i = 0; i < steps.length;) {
    const step = steps[i++];
    if (step === STEP_CLOSE) {
      into = listPop(open);
    } else if (step === STEP_TEXT) {
      appendChild(into, madeBy(doc, 'nodeOfType', NODE_TEXT, steps[i++], doc));
    } else if (step === STEP_TIMESTAMP) {
      appendChild(into, madeBy(doc, 'processingInstructionNode', 'timestamp', steps[i++], doc));
    } else {
      const el = createFactoryElement(steps[i++]), classes = steps[i++], attribute = steps[i++], value = steps[i++];
      if (attribute !== null) setAttribute(el, attribute, value);
      if (classes !== '') setAttribute(el, 'class', classes);
      appendChild(into, el);
      listPush(open, into);
      into = el;
    }
  }
  return fragment;
}
