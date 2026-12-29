// HTML's timed text tracks (§4.8.11.11): each `<track>` element's text track and those `addTextTrack()` added to a media
// element — its mode, its readiness, its list of cues — the list of a media element's, the loading of a `<track>`'s file
// (webvtt.rs parses it), automatic track selection, and which cues are active as the media element's position moves on
// (`march`, "time marches on"), with every event these owe. Media playback is media.rs's, which asks here for the next
// time a cue starts or ends. The bindings (text-tracks.js) hold a track or a cue as a handle its object wraps
// (`TextTrackState`), and keep the identity of the objects: the engine asks them for one only where one was made.
//
// A page with no text track has none of this: the arena's `TextTracks` stays empty.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use rustc_hash::FxHashMap;
use v8::cppgc::{GarbageCollected, Visitor};

use crate::dom::{NodeId, RealmArena, Text};
use crate::webvtt::{self, Settings, ALIGN, LINE_ALIGN, POSITION_ALIGN, VERTICAL};

// The readiness of a track, as `HTMLTrackElement.readyState` tells it.
const NONE: u32 = 0; // IDL: HTMLTrackElement
const LOADING: u32 = 1; // IDL: HTMLTrackElement
const LOADED: u32 = 2; // IDL: HTMLTrackElement
const ERROR: u32 = 3; // IDL: HTMLTrackElement
// The modes, each its place here.
const MODES: [&str; 3] = ["disabled", "hidden", "showing"];
const DISABLED: usize = 0;
const HIDDEN: usize = 1;
const SHOWING: usize = 2;

#[derive(Default)]
pub(crate) struct TextTracks {
    // Each `<track>` element's text track, from its first use, and each media element's own state.
    elements: FxHashMap<NodeId, Rc<Track>>,
    media: FxHashMap<NodeId, MediaTracks>,
    // The media elements the op under way made, their `<track>` children to be told of as it ends (`settle`).
    made: Vec<(NodeId, Made)>,
    // The last key given to a track, a cue or a region, and the last place in a list given to a cue.
    keys: u32,
    places: u64,
}
// A media element's: the tracks `addTextTrack()` added, whether the parser has it open still ("blocked-on-parser"), its
// automatic track selection ran and its `change` event is queued, and the position its cues were last brought up to, with
// whether playing on brought it there.
#[derive(Default)]
struct MediaTracks {
    added: Vec<Rc<Track>>,
    blocked: bool,
    selected: bool,
    change_queued: bool,
    last_time: Option<(f64, bool)>,
}

pub(crate) struct Track {
    key: u32,
    source: Source,
    mode: Cell<usize>,
    readiness: Cell<u32>,
    cues: RefCell<Vec<Rc<Cue>>>,
    // The media element whose list of text tracks it is in.
    listed: Cell<Option<NodeId>>,
    load: RefCell<Load>,
}
// Where its kind, label, language and id are from: a `<track>` element's attributes, or `addTextTrack()`'s arguments.
enum Source {
    Element(NodeId),
    Added { kind: Text, label: Text, language: Text },
}
// The track processing model's run for a `<track>`: the URL it is or was last for — none before the first, or where one of
// another is to come — whether it is under way, and whether past its start; its number, which a later one supersedes; and
// what its fetch obtained, for the task it lands in.
#[derive(Default)]
struct Load {
    url: Option<String>,
    running: bool,
    begun: bool,
    number: u32,
    obtained: Option<Vec<u8>>,
}

pub(crate) struct Cue {
    key: u32,
    // Whether the bindings have an object of it.
    made: Cell<bool>,
    active: Cell<bool>,
    data: RefCell<CueData>,
}
struct CueData {
    id: Text,
    start: f64,
    end: f64,
    pause_on_exit: bool,
    text: Text,
    settings: Settings,
    region: Option<Rc<(u32, webvtt::Region)>>,
    // Its place among those of the same times, and its track.
    place: u64,
    track: Weak<Track>,
}
impl Cue {
    // Its start and its end, one that ends before it starts taking no time there: Chrome and Firefox both have it enter and
    // exit as playback comes to its start, where HTML's steps have both as playback begins.
    fn times(&self) -> (f64, f64) {
        let data = self.data.borrow();
        (data.start, data.end.max(data.start))
    }
    // Whether it is one of the current cues at the position `now` (§4.8.11.8 "time marches on").
    fn current(&self, now: f64) -> bool {
        let (start, end) = self.times();
        start <= now && end > now
    }
}

impl Track {
    fn new(key: u32, source: Source, mode: usize, readiness: u32) -> Rc<Track> {
        Rc::new(Track { key, source, mode: Cell::new(mode), readiness: Cell::new(readiness), cues: RefCell::default(), listed: Cell::new(None), load: RefCell::default() })
    }
    fn element(&self) -> Option<NodeId> {
        match self.source {
            Source::Element(id) => Some(id),
            Source::Added { .. } => None,
        }
    }
    fn enabled(&self) -> bool {
        self.mode.get() != DISABLED
    }
    // The text track cue order (§4.8.11.11.1): the earlier start first, of two the later end, and of two the one added first.
    fn sort(&self) {
        self.cues.borrow_mut().sort_by(|a, b| {
            let (a, b) = (a.data.borrow(), b.data.borrow());
            a.start.total_cmp(&b.start).then(b.end.total_cmp(&a.end)).then(a.place.cmp(&b.place))
        });
    }
    // Its list of cues emptied.
    fn clear(&self) {
        for cue in self.cues.take() {
            cue.active.set(false);
            cue.data.borrow_mut().track = Weak::new();
        }
    }
    fn deactivate(&self) {
        for cue in self.cues.borrow().iter() {
            cue.active.set(false);
        }
    }
}

impl TextTracks {
    fn key(&mut self) -> u32 {
        self.keys += 1;
        self.keys
    }
    fn place(&mut self) -> u64 {
        self.places += 1;
        self.places
    }
    fn cue(&mut self, data: CueData) -> Rc<Cue> {
        Rc::new(Cue { key: self.key(), made: Cell::new(false), active: Cell::new(false), data: RefCell::new(data) })
    }
    pub(crate) fn forget(&mut self, id: NodeId) {
        if !self.elements.is_empty() || !self.media.is_empty() {
            self.elements.remove(&id);
            self.media.remove(&id);
        }
    }
    pub(crate) fn retain(&mut self, live: impl Fn(&NodeId) -> bool) {
        self.elements.retain(|id, _| live(id));
        self.media.retain(|id, _| live(id));
    }
}

fn is_track(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.is_html_named("track"))
}
fn is_media(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(crate::media::is_media)
}
// The `<track>` children of `media`, in tree order.
fn track_children(arena: &RealmArena, media: NodeId) -> Vec<NodeId> {
    let children = arena.get(media).map(|n| n.children.iter().copied());
    children.into_iter().flatten().filter(|&c| is_track(arena, c)).collect()
}

impl RealmArena {
    // The text track of the `<track>` element `id`.
    fn text_track_of(&mut self, id: NodeId) -> Rc<Track> {
        if let Some(track) = self.text_tracks.elements.get(&id) {
            return track.clone();
        }
        let track = Track::new(self.text_tracks.key(), Source::Element(id), DISABLED, NONE);
        self.text_tracks.elements.insert(id, track.clone());
        track
    }
    // The list of text tracks of `media` (§4.8.11.11.1): its `<track>` children's, in tree order, then those
    // `addTextTrack()` added, in the order it did.
    fn text_tracks_of(&mut self, media: NodeId) -> Vec<Rc<Track>> {
        let mut tracks: Vec<Rc<Track>> = track_children(self, media).into_iter().map(|id| self.text_track_of(id)).collect();
        tracks.extend(self.text_tracks.media.get(&media).into_iter().flat_map(|m| m.added.iter().cloned()));
        tracks
    }
    // …those whose cues follow its position: none for an element no track was ever told of (`inserted`, `added`).
    fn marching(&mut self, media: NodeId) -> Vec<Rc<Track>> {
        if !self.text_tracks.media.contains_key(&media) {
            return Vec::new();
        }
        self.text_tracks_of(media)
    }
    // The next time past `now` a cue of an enabled track of `media` starts or ends.
    pub(crate) fn next_cue_time(&mut self, media: NodeId, now: f64) -> Option<f64> {
        let tracks = self.marching(media);
        let times = tracks.iter().filter(|t| t.enabled()).flat_map(|t| {
            t.cues.borrow().iter().flat_map(|c| <[f64; 2]>::from(c.times())).filter(|&at| at > now).reduce(f64::min)
        });
        times.reduce(f64::min)
    }
    // Whether the text tracks of `media` are ready (§4.8.11.11.1): the parser is past it, and none of those enabled is loading.
    pub(crate) fn text_tracks_ready(&mut self, media: NodeId) -> bool {
        !self.text_tracks.media.get(&media).is_some_and(|m| m.blocked) && self.marching(media).iter().all(|t| !t.enabled() || !t.load.borrow().running)
    }
    // `media` loaded anew: no cue of its is active, whatever its position was.
    pub(crate) fn text_tracks_restarted(&mut self, media: NodeId) {
        for track in self.marching(media) {
            track.deactivate();
        }
        if let Some(m) = self.text_tracks.media.get_mut(&media) {
            m.last_time = None;
        }
    }
    // A media element made, or on its way, by the op under way: its tracks told of as that ends (`settle`).
    pub(crate) fn media_made(&mut self, media: NodeId, how: Made) {
        if is_media(self, media) {
            self.text_tracks.made.push((media, how));
        }
    }
    // …by the parser of a document, which put `child` into `parent`.
    pub(crate) fn track_parsed(&mut self, parent: NodeId, child: NodeId) {
        if is_track(self, child) {
            self.media_made(parent, Made::Open);
        }
    }
    // The attribute `src` of the `<track>` `id`, parsed against its document's base URL — '' for none, or for no URL.
    fn track_url(&mut self, id: NodeId, doc: NodeId) -> String {
        let src = self.get(id).and_then(|n| n.plain_attr("src")).filter(|src| !src.is_empty()).map(str::to_owned);
        src.and_then(|src| self.parse_document_url(doc, &src)).map_or_else(String::new, |url| url.href().to_owned())
    }
}

// ── the list of text tracks ──

// How a media element was made (`media_made`): a `<track>` put into it by a document's parser, which has it open still;
// closed by that; or a copy, or a fragment's.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Made {
    Open,
    Closed,
    Whole,
}
// The media elements the op that ends now made (`media_made`): each `<track>` child's track in its element's list from now
// on, and the element's automatic track selection made — at once for one the parser closed ("When a media element is popped
// off the stack of open elements", §4.8.11.11.1), and by the task an insertion queues for either: a `<track default>` a
// script adds before that task is selected too, as Chrome and Firefox have it, where HTML has the parser's selection the
// element's last.
pub(crate) fn settle(scope: &mut v8::PinScope<'_, '_>) {
    if crate::dom::dom(scope).arena.text_tracks.made.is_empty() {
        return;
    }
    let made = std::mem::take(&mut crate::dom::dom(scope).arena.text_tracks.made);
    for (media, how) in made {
        for id in track_children(&crate::dom::dom(scope).arena, media) {
            inserted(scope, media, id);
        }
        let Some(entry) = crate::dom::dom(scope).arena.text_tracks.media.get_mut(&media) else { continue };
        if how == Made::Open {
            entry.blocked = true;
        } else if how == Made::Closed && std::mem::take(&mut entry.blocked) {
            select(scope, media);
            queue(scope, Step::Select, media, None);
            crate::media::cues_changed(scope, media);
        }
    }
}
// `nodes` inserted into `parent`: the `<track>`s among them, into a media element, in its list from now on.
pub(crate) fn children_inserted(scope: &mut v8::PinScope<'_, '_>, parent: NodeId, nodes: &[NodeId]) {
    if !is_media(&crate::dom::dom(scope).arena, parent) {
        return;
    }
    for &id in nodes {
        if is_track(&crate::dom::dom(scope).arena, id) {
            inserted(scope, parent, id);
        }
    }
}
fn inserted(scope: &mut v8::PinScope<'_, '_>, media: NodeId, id: NodeId) {
    let arena = &mut crate::dom::dom(scope).arena;
    let track = arena.text_track_of(id);
    if track.listed.replace(Some(media)) == Some(media) {
        return;
    }
    arena.text_tracks.media.entry(media).or_default();
    queue(scope, Step::TrackAdded, media, Some(&track));
    queue(scope, Step::Select, media, None);
    start(scope, id);
    crate::media::cues_changed(scope, media);
}
// `nodes` taken out of `parent`: the `<track>`s among them in its list no more.
pub(crate) fn children_removed(scope: &mut v8::PinScope<'_, '_>, parent: NodeId, nodes: &[NodeId]) {
    if crate::dom::dom(scope).arena.text_tracks.media.is_empty() {
        return;
    }
    for id in nodes {
        let track = crate::dom::dom(scope).arena.text_tracks.elements.get(id).cloned();
        let Some(track) = track.filter(|t| t.listed.get() == Some(parent)) else { continue };
        track.listed.set(None);
        queue(scope, Step::TrackRemoved, parent, Some(&track));
        crate::media::cues_changed(scope, parent);
    }
}

// "Honor user preferences for automatic text track selection" of `media`: of its subtitles and captions, of its
// descriptions and of its chapters, the first `<track default>` shown, where none is showing; and each `<track default>`
// of metadata hidden. (Chapters, which HTML has hidden with the metadata, Chrome 159 and Firefox 162 both show.)
fn select(scope: &mut v8::PinScope<'_, '_>, media: NodeId) {
    let arena = &mut crate::dom::dom(scope).arena;
    let tracks = arena.marching(media);
    let tracks: Vec<(String, bool, Rc<Track>)> = tracks.into_iter().map(|t| {
        let default = t.element().and_then(|id| arena.get(id)).is_some_and(|n| n.plain_attr("default").is_some());
        (kind(arena, &t), default && !t.enabled(), t)
    }).collect();
    for kinds in [&["subtitles", "captions"][..], &["descriptions"], &["chapters"]] {
        let candidates = || tracks.iter().filter(|(kind, ..)| kinds.contains(&kind.as_str()));
        if candidates().all(|(.., t)| t.mode.get() != SHOWING) {
            if let Some((.., track)) = candidates().find(|(_, chosen, _)| *chosen) {
                set_mode(scope, track, SHOWING);
            }
        }
    }
    for (kind, chosen, track) in &tracks {
        if kind == "metadata" && *chosen {
            set_mode(scope, track, HIDDEN);
        }
    }
}

// A track's mode set to another: its cues followed from now on, or no more, its file loaded where it is to be, and a
// `change` event queued at its list, one for all the changes until it fires.
fn set_mode(scope: &mut v8::PinScope<'_, '_>, track: &Rc<Track>, mode: usize) {
    if track.mode.replace(mode) == mode {
        return;
    }
    // (…none active in a track that is disabled, so each that is as it is enabled again enters: Chrome and Firefox)
    if mode == DISABLED {
        track.deactivate();
    }
    if let Some(id) = track.element() {
        start(scope, id);
    }
    let Some(media) = track.listed.get() else { return };
    if let Some(m) = crate::dom::dom(scope).arena.text_tracks.media.get_mut(&media) {
        if !std::mem::replace(&mut m.change_queued, true) {
            queue(scope, Step::Changed, media, None);
        }
    }
    crate::media::cues_changed(scope, media);
}

// ── loading ──

// "Start the track processing model" (§4.8.11.11.3) for the `<track>` element `id`: where its track is enabled and it is a
// media element's child in a document that loads anything, and its URL not the one its last run was for. A run under way
// for another ends with an `error` first, as HTML has it.
fn start(scope: &mut v8::PinScope<'_, '_>, id: NodeId) {
    let Some(doc) = crate::dom::node_document(scope, id) else { return };
    let arena = &mut crate::dom::dom(scope).arena;
    let track = arena.text_track_of(id);
    if !track.enabled() || !arena.parent_of(id).is_some_and(|p| is_media(arena, p)) || !arena.document_fully_active(doc) {
        return;
    }
    let url = arena.track_url(id, doc);
    let mut load = track.load.borrow_mut();
    if load.url.replace(url.clone()) == Some(url) {
        return;
    }
    let step = if load.begun {
        Step::Aborted
    } else if load.running {
        // (…its start yet to come: for this URL)
        return;
    } else {
        Step::Load
    };
    load.running = true;
    load.number += 1;
    drop(load);
    if step == Step::Aborted {
        abort(scope, id, &track);
    } else {
        queue(scope, step, id, Some(&track));
    }
}
// A load under way let go of, the entry of a file still to land a network error's.
fn abort(scope: &mut v8::PinScope<'_, '_>, id: NodeId, track: &Rc<Track>) {
    let cid = crate::dom::realm_id(scope);
    crate::subresource_obtain::landing_dropped(scope, cid, id);
    queue(scope, Step::Aborted, id, Some(track));
}
// The `src` of the `<track>` element `id` set or changed, or removed: its cues are gone, and those of its new URL to load.
// One set to the URL it was loaded from leaves them, as Chrome and Firefox do, where HTML's steps empty the list and load
// nothing; one removed loads nothing until it is set again. A load under way ends with an `error` (`Step::Aborted`).
fn src_changed(scope: &mut v8::PinScope<'_, '_>, id: NodeId) {
    let Some(doc) = crate::dom::node_document(scope, id) else { return };
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(track) = arena.text_tracks.elements.get(&id).cloned() else { return };
    let removed = arena.get(id).is_none_or(|n| n.plain_attr("src").is_none());
    let url = arena.track_url(id, doc);
    let mut aborted = false;
    {
        let mut load = track.load.borrow_mut();
        if !removed && load.url.as_ref() == Some(&url) {
            return;
        }
        if removed || !track.enabled() {
            load.number += 1;
            load.url = removed.then(String::new);
            load.obtained = None;
            aborted = load.running;
        }
    }
    if aborted {
        abort(scope, id, &track);
    }
    track.clear();
    if !removed || track.readiness.get() == LOADING {
        track.readiness.set(NONE);
    }
    if !removed {
        start(scope, id);
    }
    if let Some(media) = track.listed.get() {
        crate::media::cues_changed(scope, media);
    }
}
// The processing model's run `number` for `track`, of the element `id`, past its start: its URL fetched by its media
// element's `crossorigin`, as a request of the same origin where that has none (subresource_obtain.rs `fetch_track`).
fn load(scope: &mut v8::PinScope<'_, '_>, track: &Track, id: NodeId, number: u32) {
    let url = track.load.borrow().url.clone().unwrap_or_default();
    let media = crate::dom::dom(scope).arena.parent_of(id).filter(|&p| is_media(&crate::dom::dom(scope).arena, p));
    let (Some(media), Some(doc)) = (media, crate::dom::node_document(scope, id)) else {
        *track.load.borrow_mut() = Load { number, ..Load::default() };
        return;
    };
    track.load.borrow_mut().begun = true;
    track.readiness.set(LOADING);
    let host = crate::dom::call_host_step(scope, "obtainHost", &[]).and_then(|h| v8::Local::<v8::Function>::try_from(h).ok());
    match host.filter(|_| !url.is_empty()) {
        Some(host) => crate::subresource_obtain::fetch_track(scope, host, (id, media, doc), url, number),
        None => obtained(scope, id, number, None, 0.0),
    }
}
// What the run `number` for the `<track>` element `id` obtained — the bytes of a response, whatever its status and its
// type, which neither Chrome nor Firefox goes by; none for a network error — landing in a task `took` ms after it began.
pub(crate) fn obtained(scope: &mut v8::PinScope<'_, '_>, id: NodeId, number: u32, bytes: Option<Vec<u8>>, took: f64) {
    let Some(track) = crate::dom::dom(scope).arena.text_tracks.elements.get(&id).cloned() else { return };
    if track.load.borrow().number == number {
        track.load.borrow_mut().obtained = bytes;
        queue_in(scope, Step::Landed, id, Some(&track), took);
    }
}
// …the fetch of its file cancelled with its document's others (subresource_obtain.rs `landings_stop`): an `error` now, what was
// to land dropped.
pub(crate) fn cancelled(scope: &mut v8::PinScope<'_, '_>, id: NodeId) {
    let Some(track) = crate::dom::dom(scope).arena.text_tracks.elements.get(&id).cloned() else { return };
    let number = track.load.borrow().number + 1;
    track.load.borrow_mut().number = number;
    obtained(scope, id, number, None, 0.0);
}
fn landed(scope: &mut v8::PinScope<'_, '_>, track: &Rc<Track>, el: v8::Local<'_, v8::Value>) {
    let bytes = {
        let mut load = track.load.borrow_mut();
        (load.running, load.begun) = (false, false);
        load.obtained.take()
    };
    let file = bytes.and_then(|bytes| webvtt::parse(&bytes));
    let loaded = file.is_some();
    track.readiness.set(if loaded { LOADED } else { ERROR });
    if let Some(file) = file {
        let tracks = &mut crate::dom::dom(scope).arena.text_tracks;
        let regions: Vec<_> = file.regions.into_iter().map(|region| Rc::new((tracks.key(), region))).collect();
        for cue in file.cues {
            let place = tracks.place();
            let cue = tracks.cue(CueData {
                id: Text::Utf8(cue.id),
                start: cue.start,
                end: cue.end,
                pause_on_exit: false,
                text: Text::Utf8(cue.text),
                settings: cue.settings,
                region: cue.region.and_then(|i| regions.get(i).cloned()),
                place,
                track: Rc::downgrade(track),
            });
            track.cues.borrow_mut().push(cue);
        }
        track.sort();
    }
    if let Some(media) = track.listed.get() {
        crate::media::cues_changed(scope, media);
    }
    crate::media::fire(scope, el, if loaded { "load" } else { "error" });
}

// ── tasks ──

// What a task of a text track carries out (`run`): the event a list of text tracks owes, for a track added or removed or
// a mode changed; a media element's automatic track selection; and the steps of a `<track>`'s load — its start, which
// Chrome and Firefox both take from a task, HTML at the next stable state; its landing; and its abort for another URL,
// which starts that one's. (None dropped by the media element's load(), as HTML's media element tasks are: neither
// browser does.)
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    TrackAdded = 0,
    TrackRemoved = 1,
    Changed = 2,
    Select = 3,
    Load = 4,
    Landed = 5,
    Aborted = 6,
}
fn queue(scope: &mut v8::PinScope<'_, '_>, step: Step, el: NodeId, track: Option<&Rc<Track>>) {
    queue_in(scope, step, el, track, 0.0);
}
// …the element `el` it is for — held, the task's until it runs — with `track`'s own, or the key of one with none, and the
// number of its load.
fn queue_in(scope: &mut v8::PinScope<'_, '_>, step: Step, el: NodeId, track: Option<&Rc<Track>>, delay: f64) {
    let el = crate::dom::node_value(scope, Some(el));
    let of = match track.map(|t| (t.element(), t.key)) {
        Some((None, key)) => v8::Integer::new_from_unsigned(scope, key).into(),
        Some((id, _)) => crate::dom::node_value(scope, id),
        None => v8::null(scope).into(),
    };
    let number = track.map_or(0, |t| t.load.borrow().number);
    let items = [v8::Integer::new_from_unsigned(scope, step as u32).into(), el, of, v8::Integer::new_from_unsigned(scope, number).into()];
    let data = v8::Array::new_with_elements(scope, &items);
    if let Some(task) = v8::Function::builder(run).data(data.into()).build(scope) {
        crate::timers::queue_task_in(scope, task, delay);
    }
}
fn run(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(data) = v8::Local::<v8::Array>::try_from(args.data()) else { return };
    let [step, el, of, number] = [0, 1, 2, 3].map(|i| data.get_index(scope, i).unwrap_or_else(|| v8::undefined(scope).into()));
    let steps = [Step::TrackAdded, Step::TrackRemoved, Step::Changed, Step::Select, Step::Load, Step::Landed, Step::Aborted];
    let step = step.uint32_value(scope).and_then(|step| steps.into_iter().find(|&s| s as u32 == step));
    let (Some(step), Some(id)) = (step, crate::node_handle::nid_of(scope, el)) else { return };
    match step {
        Step::TrackAdded | Step::TrackRemoved => {
            let ty = if step == Step::TrackAdded { "addtrack" } else { "removetrack" };
            if let Some(ty) = v8::String::new(scope, ty) {
                crate::dom::call_host_step(scope, "fireTrackEvent", &[el, ty.into(), of]);
            }
        }
        Step::Changed => {
            if let Some(m) = crate::dom::dom(scope).arena.text_tracks.media.get_mut(&id) {
                m.change_queued = false;
            }
            if let Some(list) = object(scope, "textTrackListOf", &[el]) {
                crate::media::fire(scope, list, "change");
            }
        }
        // (…once: the tracks added after it are the page's to enable)
        Step::Select => {
            let m = crate::dom::dom(scope).arena.text_tracks.media.get_mut(&id);
            if m.is_some_and(|m| !m.blocked && !std::mem::replace(&mut m.selected, true)) {
                select(scope, id);
            }
        }
        Step::Load | Step::Landed | Step::Aborted => {
            let number = number.uint32_value(scope).unwrap_or(0);
            let track = crate::dom::dom(scope).arena.text_tracks.elements.get(&id).cloned();
            let Some(track) = track.filter(|t| t.load.borrow().number == number) else { return };
            match step {
                Step::Load => load(scope, &track, id, number),
                Step::Landed => landed(scope, &track, el),
                _ => {
                    let removed = crate::dom::dom(scope).arena.get(id).is_none_or(|n| n.plain_attr("src").is_none());
                    *track.load.borrow_mut() = Load { number, url: removed.then(String::new), ..Load::default() };
                    track.readiness.set(ERROR);
                    crate::media::fire(scope, el, "error");
                    start(scope, id);
                }
            }
        }
    }
}
// The object the bindings' step `name` answers for `args`: none where it was never made.
fn object<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str, args: &[v8::Local<'_, v8::Value>]) -> Option<v8::Local<'s, v8::Value>> {
    crate::dom::call_host_step(scope, name, args).filter(|o| o.is_object())
}

// ── time marches on ──

// The "time marches on" steps (§4.8.11.8) of `media`, at `now` — `played` where it came there by playing on: its cues
// that start or end made active or not, `enter` and `exit` queued at each of them in their order and `cuechange` at their
// tracks; a cue that asks for it as it ends pausing the element first. Whether it queued any.
pub(crate) fn march(scope: &mut v8::PinScope<'_, '_>, media: NodeId, now: f64, played: bool) -> bool {
    let arena = &mut crate::dom::dom(scope).arena;
    let tracks = arena.marching(media);
    let last = arena.text_tracks.media.get_mut(&media).and_then(|m| {
        let last = m.last_time;
        m.last_time = Some((now, played || last.is_some_and(|(at, by_playing)| at == now && by_playing)));
        played.then(|| last.unwrap_or((now, false)))
    });
    // (…each event by its time, its cue's order — its track's place, and its own there — and `enter` before `exit`)
    let mut events: Vec<(f64, (usize, usize), bool, Rc<Cue>)> = Vec::new();
    let mut pauses = false;
    for (t, track) in tracks.iter().enumerate() {
        for (c, cue) in track.cues.borrow().iter().enumerate() {
            if !track.enabled() {
                continue;
            }
            let (start, end) = cue.times();
            let current = cue.current(now);
            // (…one that started and ended since the last time: one that takes no time, right at it, where playing did not
            // come by it then — HTML's steps would have it again. (No list of newly introduced cues: one added as the
            // element has yet to play passes as any, in Chrome and Firefox both.)
            let since = |(last, by_playing): (f64, bool)| start > last || (start == last && (end > last || !by_playing));
            let missed = !current && !cue.active.get() && end <= now && last.is_some_and(since);
            let was = cue.active.replace(current);
            if missed || (current && !was) {
                events.push((start, (t, c), false, cue.clone()));
            }
            if missed || (!current && was) {
                events.push((end, (t, c), true, cue.clone()));
                pauses |= cue.data.borrow().pause_on_exit;
            }
        }
    }
    if events.is_empty() {
        return false;
    }
    if played && pauses {
        crate::media::pause(scope, media);
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let el = crate::dom::node_value(scope, Some(media));
    let mut changed: Vec<usize> = events.iter().map(|e| e.1 .0).collect();
    for (_, (t, _), exit, cue) in events {
        if cue.made.get() {
            let key = v8::Integer::new_from_unsigned(scope, cue.key).into();
            let track = named(scope, &tracks[t]);
            if let Some(cue) = object(scope, "textTrackCueOf", &[el, track, key]) {
                crate::media::queue_fire(scope, media, &[cue], if exit { "exit" } else { "enter" });
            }
        }
    }
    changed.sort_unstable();
    changed.dedup();
    for t in changed {
        let track = named(scope, &tracks[t]);
        let mut targets: Vec<v8::Local<v8::Value>> = object(scope, "textTrackOf", &[el, track]).into_iter().collect();
        if tracks[t].element().is_some() {
            targets.push(track);
        }
        crate::media::queue_fire(scope, media, &targets, "cuechange");
    }
    true
}
// A track as the bindings name it: its `<track>` element, or the key of one with none.
fn named<'s>(scope: &mut v8::PinScope<'s, '_>, track: &Track) -> v8::Local<'s, v8::Value> {
    match track.element() {
        Some(id) => crate::dom::node_value(scope, Some(id)),
        None => v8::Integer::new_from_unsigned(scope, track.key).into(),
    }
}

// ── the handles ──

// What a `TextTrackState` object of the bindings holds: a track, or a cue.
enum Held {
    Track(Rc<Track>),
    Cue(Rc<Cue>),
}
pub(crate) struct Handle(Held);
// The wrapper tag `Object::wrap` / `unwrap` file the handle under (extendable_events.rs' 22).
const TAG: u16 = 23;
// What marks an object as one of these (its internal field 0).
static BRAND: u8 = 0;

// SAFETY: a handle holds nothing of the collector's.
unsafe impl GarbageCollected for Handle {
    fn trace(&self, _visitor: &mut Visitor) {}
    fn get_name(&self) -> &'static std::ffi::CStr {
        c"TextTrackHandle"
    }
}

// An object holding `held`, of the isolate's one template of them.
fn wrapped<'s>(scope: &mut v8::PinScope<'s, '_>, held: Held) -> Option<v8::Local<'s, v8::Object>> {
    let kept = crate::dom::dom(scope).text_track_template.clone();
    let template = match kept {
        Some(t) => v8::Local::new(scope, t),
        None => {
            let t = v8::ObjectTemplate::new(scope);
            t.set_internal_field_count(1);
            crate::dom::dom(scope).text_track_template = Some(v8::Global::new(scope, t));
            t
        }
    };
    let object = template.new_instance(scope)?;
    let brand = v8::External::new(scope, std::ptr::addr_of!(BRAND) as *mut std::ffi::c_void);
    object.set_internal_field(0, brand.into());
    let heap = scope.get_cpp_heap()?;
    // SAFETY: the handle is moved onto the cppgc heap and its pointer straight into the wrapper, which traces it.
    unsafe {
        let ptr = v8::cppgc::make_garbage_collected(heap, Handle(held));
        v8::Object::wrap::<TAG, Handle>(scope, object, &ptr);
    }
    Some(object)
}
fn held<'h>(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<&'h Held> {
    let object = v8::Local::<v8::Object>::try_from(value).ok().filter(|o| o.internal_field_count() == 1)?;
    let field = object.get_internal_field(scope, 0)?;
    let brand = v8::Local::<v8::Value>::try_from(field).ok().and_then(|v| v8::Local::<v8::External>::try_from(v).ok())?;
    if brand.value() as *const u8 != std::ptr::addr_of!(BRAND) {
        return None;
    }
    // SAFETY: a branded object was made by `wrapped`, which wrapped a Handle under TAG; the handle lives while its object,
    // the argument, does — through this op.
    let handle = unsafe { v8::Object::unwrap::<TAG, Handle>(scope, object)? };
    Some(unsafe { &(*(handle.as_ref() as *const Handle)).0 })
}
fn track_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> Option<Rc<Track>> {
    match held(scope, args.get(i))? {
        Held::Track(track) => Some(track.clone()),
        Held::Cue(_) => None,
    }
}
fn cue_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> Option<Rc<Cue>> {
    match held(scope, args.get(i))? {
        Held::Cue(cue) => Some(cue.clone()),
        Held::Track(_) => None,
    }
}
fn text_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> Text {
    let value = args.get(i);
    match v8::Local::<v8::String>::try_from(value) {
        Ok(text) => Text::Units(crate::dom::utf16_arg(scope, text.into())),
        Err(_) => Text::Utf8(String::new()),
    }
}

// ── the ops ──

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "textTrack", text_track);
    crate::dom::register(scope, ns, "textTrackReadiness", text_track_readiness);
    crate::dom::register(scope, ns, "textTrackSrcChanged", text_track_src_changed);
    crate::dom::register(scope, ns, "textTrackAdd", text_track_add);
    crate::dom::register(scope, ns, "textTrackCount", text_track_count);
    crate::dom::register(scope, ns, "textTrackAt", text_track_at);
    crate::dom::register(scope, ns, "textTrackById", text_track_by_id);
    crate::dom::register(scope, ns, "textTrackGet", text_track_get);
    crate::dom::register(scope, ns, "textTrackSetMode", text_track_set_mode);
    crate::dom::register(scope, ns, "textTrackCueCount", text_track_cue_count);
    crate::dom::register(scope, ns, "textTrackCueAt", text_track_cue_at);
    crate::dom::register(scope, ns, "textTrackCueById", text_track_cue_by_id);
    crate::dom::register(scope, ns, "textTrackAddCue", text_track_add_cue);
    crate::dom::register(scope, ns, "textTrackRemoveCue", text_track_remove_cue);
    crate::dom::register(scope, ns, "vttCue", vtt_cue);
    crate::dom::register(scope, ns, "vttCueGet", vtt_cue_get);
    crate::dom::register(scope, ns, "vttCueSet", vtt_cue_set);
    crate::dom::register(scope, ns, "vttCueRegion", vtt_cue_region);
    crate::dom::register(scope, ns, "vttCueNodes", vtt_cue_nodes);
}
fn text_value<'s>(scope: &mut v8::PinScope<'s, '_>, text: &str) -> v8::Local<'s, v8::Value> {
    crate::subresource_obtain::text(scope, text)
}
fn track_units(arena: &RealmArena, track: &Track, local: &str) -> Vec<u16> {
    track.element().and_then(|id| arena.get(id)).and_then(|n| n.plain_attr_units(local)).unwrap_or_default()
}
// A track's kind: a `<track>`'s `kind` attribute's state — `subtitles` where it has none, `metadata` where it is no kind.
fn kind(arena: &RealmArena, track: &Track) -> String {
    match &track.source {
        Source::Added { kind, .. } => String::from_utf16_lossy(&kind.units()),
        Source::Element(id) => match arena.get(*id).and_then(|n| n.plain_attr("kind")).map(str::to_ascii_lowercase) {
            None => "subtitles".to_owned(),
            Some(kind) if ["subtitles", "captions", "descriptions", "chapters"].contains(&kind.as_str()) => kind,
            Some(_) => "metadata".to_owned(),
        },
    }
}

// __dom.textTrack(trackElement) -> the handle of a `<track>` element's text track.
fn text_track(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let track = crate::dom::dom(scope).arena.text_track_of(id);
    if let Some(handle) = wrapped(scope, Held::Track(track)) {
        rv.set(handle.into());
    }
}
// __dom.textTrackReadiness(trackElement) -> its readiness (`NONE` …).
fn text_track_readiness(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let track = crate::node_handle::nid_of(scope, args.get(0)).and_then(|id| crate::dom::dom(scope).arena.text_tracks.elements.get(&id));
    rv.set_uint32(track.map_or(NONE, |t| t.readiness.get()));
}
// __dom.textTrackSrcChanged(trackElement): `src_changed`.
fn text_track_src_changed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(id) = crate::node_handle::nid_of(scope, args.get(0)) {
        src_changed(scope, id);
    }
}
// __dom.textTrackAdd(media, kind, label, language) -> [key, handle]: a track `addTextTrack()` made, hidden and loaded, in
// the element's list, its `addtrack` queued.
fn text_track_add(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(media) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let source = Source::Added { kind: text_arg(scope, &args, 1), label: text_arg(scope, &args, 2), language: text_arg(scope, &args, 3) };
    let tracks = &mut crate::dom::dom(scope).arena.text_tracks;
    let track = Track::new(tracks.key(), source, HIDDEN, LOADED);
    track.listed.set(Some(media));
    tracks.media.entry(media).or_default().added.push(track.clone());
    queue(scope, Step::TrackAdded, media, Some(&track));
    let key = v8::Integer::new_from_unsigned(scope, track.key).into();
    if let Some(handle) = wrapped(scope, Held::Track(track)) {
        rv.set(v8::Array::new_with_elements(scope, &[key, handle.into()]).into());
    }
}
fn tracks_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> Vec<Rc<Track>> {
    crate::node_handle::nid_of(scope, args.get(0)).map_or_else(Vec::new, |media| crate::dom::dom(scope).arena.text_tracks_of(media))
}
// __dom.textTrackCount(media) -> how many text tracks its list has; textTrackAt(media, i) -> the one there, by its
// `<track>` element or its key (undefined for none); textTrackById(media, id) -> the first of that id.
fn text_track_count(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_uint32(tracks_arg(scope, &args).len() as u32);
}
fn text_track_at(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let i = args.get(1).uint32_value(scope).unwrap_or(u32::MAX) as usize;
    if let Some(track) = tracks_arg(scope, &args).get(i) {
        rv.set(named(scope, track));
    }
}
fn text_track_by_id(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = text_arg(scope, &args, 1).into_units();
    let tracks = tracks_arg(scope, &args);
    let arena = &crate::dom::dom(scope).arena;
    if let Some(track) = tracks.iter().find(|t| track_units(arena, t, "id") == id) {
        rv.set(named(scope, track));
    }
}
// What `textTrackGet` reads of a track.
const KIND: u32 = 0;
const LABEL: u32 = 1;
const LANGUAGE: u32 = 2;
const TRACK_ID: u32 = 3;
const MODE: u32 = 4;
// __dom.textTrackGet(track, member) -> it, a string.
fn text_track_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(track) = track_arg(scope, &args, 0) else { return };
    let member = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let arena = &crate::dom::dom(scope).arena;
    let value = match (member, &track.source) {
        (KIND, _) => {
            let kind = kind(arena, &track);
            text_value(scope, &kind)
        }
        (MODE, _) => text_value(scope, MODES[track.mode.get()]),
        (LABEL, Source::Added { label, .. }) => label.value(scope),
        (LANGUAGE, Source::Added { language, .. }) => language.value(scope),
        _ => {
            let units = track_units(arena, &track, match member {
                LABEL => "label",
                LANGUAGE => "srclang",
                TRACK_ID => "id",
                _ => return,
            });
            Text::Units(units).value(scope)
        }
    };
    rv.set(value);
}
// __dom.textTrackSetMode(track, mode): `set_mode`.
fn text_track_set_mode(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let mode = args.get(1).to_rust_string_lossy(scope);
    if let (Some(track), Some(mode)) = (track_arg(scope, &args, 0), MODES.iter().position(|m| *m == mode)) {
        set_mode(scope, &track, mode);
    }
}
// The cues of a track, or (`active`) those active, in their order.
fn cues_of(track: &Track, active: bool) -> Vec<Rc<Cue>> {
    track.cues.borrow().iter().filter(|c| !active || c.active.get()).cloned().collect()
}
// …one of them as the bindings are answered it: its key where they have its object, else the handle to make it of.
fn cue_value<'s>(scope: &mut v8::PinScope<'s, '_>, cue: &Rc<Cue>) -> v8::Local<'s, v8::Value> {
    if !cue.made.replace(true) {
        if let Some(handle) = wrapped(scope, Held::Cue(cue.clone())) {
            return handle.into();
        }
    }
    v8::Integer::new_from_unsigned(scope, cue.key).into()
}
// __dom.textTrackCueCount(track, active) -> how many cues it has, or that are active; textTrackCueAt(track, active, i) ->
// the one there (`cue_value`; undefined for none); textTrackCueById(track, active, id) -> the first of that id.
fn text_track_cue_count(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let active = args.get(1).is_true();
    let count = track_arg(scope, &args, 0).map_or(0, |t| t.cues.borrow().iter().filter(|c| !active || c.active.get()).count());
    rv.set_uint32(count as u32);
}
fn text_track_cue_at(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let active = args.get(1).is_true();
    let i = args.get(2).uint32_value(scope).unwrap_or(u32::MAX) as usize;
    let cue = track_arg(scope, &args, 0).and_then(|t| t.cues.borrow().iter().filter(|c| !active || c.active.get()).nth(i).cloned());
    if let Some(cue) = cue {
        rv.set(cue_value(scope, &cue));
    }
}
fn text_track_cue_by_id(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = text_arg(scope, &args, 2).into_units();
    let Some(track) = track_arg(scope, &args, 0).filter(|_| !id.is_empty()) else { return };
    let cue = cues_of(&track, args.get(1).is_true()).into_iter().find(|c| c.data.borrow().id.units() == id);
    if let Some(cue) = cue {
        rv.set(cue_value(scope, &cue));
    }
}
// __dom.textTrackAddCue(track, cue): `cue` out of the track it is in, and into `track`.
fn text_track_add_cue(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(track), Some(cue)) = (track_arg(scope, &args, 0), cue_arg(scope, &args, 1)) else { return };
    let from = cue.data.borrow().track.upgrade();
    if let Some(from) = from {
        remove_cue(scope, &from, &cue);
    }
    {
        let mut data = cue.data.borrow_mut();
        data.track = Rc::downgrade(&track);
        data.place = crate::dom::dom(scope).arena.text_tracks.place();
    }
    track.cues.borrow_mut().push(cue);
    track.sort();
    if let Some(media) = track.listed.get() {
        crate::media::cues_changed(scope, media);
    }
}
// __dom.textTrackRemoveCue(track, cue) -> whether it was in it.
fn text_track_remove_cue(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(track), Some(cue)) = (track_arg(scope, &args, 0), cue_arg(scope, &args, 1)) else { return };
    rv.set_bool(remove_cue(scope, &track, &cue));
}
fn remove_cue(scope: &mut v8::PinScope<'_, '_>, track: &Rc<Track>, cue: &Rc<Cue>) -> bool {
    let at = track.cues.borrow().iter().position(|c| Rc::ptr_eq(c, cue));
    let Some(at) = at else { return false };
    track.cues.borrow_mut().remove(at);
    cue.active.set(false);
    cue.data.borrow_mut().track = Weak::new();
    if let Some(media) = track.listed.get() {
        crate::media::cues_changed(scope, media);
    }
    true
}

// __dom.vttCue(start, end, text) -> the handle of a new cue, in no track.
fn vtt_cue(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let [start, end] = [0, 1].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    let text = text_arg(scope, &args, 2);
    let data = CueData { id: Text::Utf8(String::new()), start, end, pause_on_exit: false, text, settings: Settings::default(), region: None, place: 0, track: Weak::new() };
    let cue = crate::dom::dom(scope).arena.text_tracks.cue(data);
    cue.made.set(true);
    if let Some(handle) = wrapped(scope, Held::Cue(cue)) {
        rv.set(handle.into());
    }
}
// What `vttCueGet` reads of a cue, and `vttCueSet` writes — but its key, and whether it is in a track, which are no
// member's.
const CUE_KEY: u32 = 0;
const IN_TRACK: u32 = 1;
const CUE_ID: u32 = 2;
const START_TIME: u32 = 3;
const END_TIME: u32 = 4;
const PAUSE_ON_EXIT: u32 = 5;
const CUE_TEXT: u32 = 6;
const CUE_VERTICAL: u32 = 7;
const SNAP_TO_LINES: u32 = 8;
const LINE: u32 = 9;
const CUE_LINE_ALIGN: u32 = 10;
const POSITION: u32 = 11;
const CUE_POSITION_ALIGN: u32 = 12;
const SIZE: u32 = 13;
const CUE_ALIGN: u32 = 14;
// The setting of `settings` a member that is a keyword names, and its keywords.
fn keyword(settings: &mut Settings, member: u32) -> Option<(&mut usize, &'static [&'static str])> {
    Some(match member {
        CUE_VERTICAL => (&mut settings.vertical, &VERTICAL),
        CUE_LINE_ALIGN => (&mut settings.line_align, &LINE_ALIGN),
        CUE_POSITION_ALIGN => (&mut settings.position_align, &POSITION_ALIGN),
        CUE_ALIGN => (&mut settings.align, &ALIGN),
        _ => return None,
    })
}
// __dom.vttCueGet(cue, member) -> it, a line's or a position's `auto` a string.
fn vtt_cue_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(cue) = cue_arg(scope, &args, 0) else { return };
    let member = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let data = &mut *cue.data.borrow_mut();
    let number_or_auto = |scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>, n: Option<f64>| match n {
        Some(n) => rv.set_double(n),
        None => rv.set(text_value(scope, "auto")),
    };
    match member {
        CUE_KEY => rv.set_uint32(cue.key),
        IN_TRACK => rv.set_bool(data.track.strong_count() > 0),
        CUE_ID => rv.set(data.id.value(scope)),
        START_TIME => rv.set_double(data.start),
        END_TIME => rv.set_double(data.end),
        PAUSE_ON_EXIT => rv.set_bool(data.pause_on_exit),
        CUE_TEXT => rv.set(data.text.value(scope)),
        SNAP_TO_LINES => rv.set_bool(data.settings.snap_to_lines),
        LINE => number_or_auto(scope, &mut rv, data.settings.line),
        POSITION => number_or_auto(scope, &mut rv, data.settings.position),
        SIZE => rv.set_double(data.settings.size),
        _ => {
            if let Some((setting, keywords)) = keyword(&mut data.settings, member) {
                rv.set(text_value(scope, keywords[*setting]));
            }
        }
    }
}
// __dom.vttCueSet(cue, member, value): the member set to a value of its — a time moving the cue in its track's order,
// after those of the same times, as one added anew: Chrome's and Firefox's.
fn vtt_cue_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(cue) = cue_arg(scope, &args, 0) else { return };
    let member = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let value = args.get(2);
    let (number, flag) = (value.number_value(scope).filter(|_| value.is_number()), value.is_true());
    let track = {
        let data = &mut *cue.data.borrow_mut();
        match member {
            CUE_ID => data.id = text_arg(scope, &args, 2),
            PAUSE_ON_EXIT => data.pause_on_exit = flag,
            CUE_TEXT => data.text = text_arg(scope, &args, 2),
            SNAP_TO_LINES => data.settings.snap_to_lines = flag,
            LINE => data.settings.line = number,
            POSITION => data.settings.position = number,
            SIZE => data.settings.size = number.unwrap_or(data.settings.size),
            START_TIME | END_TIME => {
                let time = if member == START_TIME { &mut data.start } else { &mut data.end };
                let number = number.unwrap_or(*time);
                if std::mem::replace(time, number) != number {
                    data.place = crate::dom::dom(scope).arena.text_tracks.place();
                }
            }
            _ => {
                let named = value.to_rust_string_lossy(scope);
                if let Some((setting, keywords)) = keyword(&mut data.settings, member) {
                    *setting = keywords.iter().position(|k| *k == named).unwrap_or(*setting);
                }
            }
        }
        data.track.upgrade().filter(|_| matches!(member, START_TIME | END_TIME))
    };
    if let Some(track) = track {
        track.sort();
        if let Some(media) = track.listed.get() {
            // (…one its new times take from the position there is: active no more, with no `exit` — Chrome, and Firefox,
            // which has it active still)
            let now = crate::dom::dom(scope).arena.media_up_to_date(media).current_time();
            cue.active.set(cue.active.get() && cue.current(now));
            crate::media::cues_changed(scope, media);
        }
    }
}
// __dom.vttCueRegion(cue) -> the region its file gave it, [key, id, width, lines, regionAnchorX, regionAnchorY,
// viewportAnchorX, viewportAnchorY, scroll], null for none.
fn vtt_cue_region(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(region) = cue_arg(scope, &args, 0).and_then(|c| c.data.borrow().region.clone()) else { return };
    let (key, r) = &*region;
    let mut number = |n: f64| -> v8::Local<v8::Value> { v8::Number::new(scope, n).into() };
    let numbers = [f64::from(*key), r.width, f64::from(r.lines), r.anchor[0], r.anchor[1], r.viewport_anchor[0], r.viewport_anchor[1]].map(&mut number);
    let (id, scroll) = (text_value(scope, &r.id), text_value(scope, if r.scroll_up { "up" } else { "" }));
    let mut fields = numbers.to_vec();
    fields.insert(1, id);
    fields.push(scroll);
    rv.set(v8::Array::new_with_elements(scope, &fields).into());
}
// What `vttCueNodes` answers of a cue's text, in tree order (webvtt.rs `Node`), by the code each step begins with.
const STEP_CLOSE: u32 = 0; // the element open last, closed
const STEP_TEXT: u32 = 1; // its data
const STEP_TIMESTAMP: u32 = 2; // its data
const STEP_OPEN: u32 = 3; // an element's name, its `class` ('' for none), and the name and value of another attribute (null for none)
// __dom.vttCueNodes(cue) -> those steps, one list.
fn vtt_cue_nodes(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(cue) = cue_arg(scope, &args, 0) else { return };
    let text = String::from_utf16_lossy(&cue.data.borrow().text.units());
    let mut steps: Vec<v8::Local<v8::Value>> = Vec::new();
    for node in webvtt::cue_nodes(&text) {
        let (code, fields) = match &node {
            webvtt::Node::Close => (STEP_CLOSE, vec![]),
            webvtt::Node::Text(text) => (STEP_TEXT, vec![Some(text.as_str())]),
            webvtt::Node::Timestamp(at) => (STEP_TIMESTAMP, vec![Some(at.as_str())]),
            webvtt::Node::Open { name, classes, attribute } => {
                (STEP_OPEN, vec![Some(*name), Some(classes.as_str()), attribute.as_ref().map(|a| a.0), attribute.as_ref().map(|a| a.1.as_str())])
            }
        };
        steps.push(v8::Integer::new_from_unsigned(scope, code).into());
        steps.extend(fields.into_iter().map(|field| crate::subresource_obtain::text_or_null(scope, field)));
    }
    rv.set(v8::Array::new_with_elements(scope, &steps).into());
}
