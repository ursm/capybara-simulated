// A media element's state (HTML §4.8.11) — `<video>` and `<audio>` — and its algorithms, the engine's: its network and
// ready states, the resource its load algorithm last selected, its playback position, duration and paused-ness, its
// rates, volume and mutedness, the error its last load failed with, a decoded video's size, and which load is the
// current one; the media element load algorithm, the resource selection algorithm with its `<source>` candidates (its
// synchronous sections at the stable state they await), the resource fetch algorithm as far as nothing streams — a
// resource is fetched whole, a video's decoded to its size, duration and first frame (video.rs), an audio's not decoded
// at all, its duration read off its container (audio.rs) — +Infinity where it says none, as HTML has it for one "not
// known" — and the media data processing steps; and its playback, its position moving on with the event loop's clock while
// it plays (`Media::moving`). Each event the element owes fired from a media element task (`queue_task`) at its own turn, the document's load waiting
// on the element's delaying-the-load-event flag until it has its first frame (`loadeddata`). The bindings only call in
// (media.js) and
// keep the MediaError and TimeRanges objects. Kept per element in the arena (`RealmArena::media`), from its first use.

use crate::dom::{NodeId, RealmArena};

// The network states (HTMLMediaElement's constants).
const NETWORK_EMPTY: u8 = 0; // IDL: HTMLMediaElement
const NETWORK_IDLE: u8 = 1; // IDL: HTMLMediaElement
const NETWORK_LOADING: u8 = 2; // IDL: HTMLMediaElement
const NETWORK_NO_SOURCE: u8 = 3; // IDL: HTMLMediaElement
// The ready states that matter here: none, the metadata, and all the data there is (nothing streams: a resource is all
// there as its metadata is).
const HAVE_NOTHING: u8 = 0; // IDL: HTMLMediaElement
const HAVE_METADATA: u8 = 1; // IDL: HTMLMediaElement
const HAVE_CURRENT_DATA: u8 = 2; // IDL: HTMLMediaElement
const HAVE_ENOUGH_DATA: u8 = 4; // IDL: HTMLMediaElement
// MediaError's code for a source that could not be loaded or decoded.
const MEDIA_ERR_SRC_NOT_SUPPORTED: u8 = 4; // IDL: MediaError

#[derive(Clone)]
pub(crate) struct Media {
    network: u8,
    ready: u8,
    current_src: String,
    // The current playback position — as of the last time it was brought up to the clock, while it moves (`advance`) — and
    // the default playback start position: a seek made with no media data, which
    // the position takes once there is some (HTML §4.8.11.8) — what `currentTime` reads meanwhile, where it is not 0.
    current_time: f64,
    default_start: f64,
    // Its playback while it is potentially playing (§4.8.11.8): when on the event loop's clock, and from which position, it
    // has moved since, at its playback rate — none while it stands still. The clock stands still in a task, and the
    // position with it.
    moving: Option<(f64, f64)>,
    // The task queued to go on with it (`Task::Play`), and the position that task is due at where it is due at one — a
    // cue's start or end, the end of the resource — which the position is taken to be then, whatever a sum of fractions
    // makes of it; and when, on the clock, its playback last owed a `timeupdate`.
    wake: Option<i64>,
    due_at: Option<f64>,
    told: f64,
    // The ranges of the timeline it has played, but the one it is playing (`played`).
    played: Vec<[f64; 2]>,
    // The seeks under way (HTML §4.8.11.9 "seek"): each begun — `seeking` true from then — and not yet past its stable
    // state (`SEEK_STABLE`), the last of which sets `seeking` false; an earlier one a later one aborted (step 3) ends
    // there, its `timeupdate` and `seeked` not fired.
    seeks: u32,
    // Its show poster flag (§4.8.11.5): set as its resource selection begins, unset as it first plays or seeks — what it
    // represents while paused at its first frame, its poster frame where it has one (`video_shows_poster`).
    show_poster: bool,
    // NaN with no media data.
    duration: f64,
    playing: bool,
    default_rate: f64,
    rate: f64,
    preserves_pitch: bool,
    volume: f64,
    muted: bool,
    // The MediaError code the last load failed with, 0 for none — and how many failures there have been, which the
    // bindings key the error's object on (one object per failure).
    error: u8,
    failures: u32,
    video_size: [u32; 2],
    // Whether the decoded frame taints a canvas it is drawn into (clears its origin-clean flag): its resource an opaque
    // response — a no-cors cross-origin one — which a failed load discards with the frame.
    tainted: bool,
    // Which load is the current one: a later load supersedes what an earlier one had queued.
    load: u32,
    // Whether the current load's resource fetch waits for its trigger — `preload` none — and whether that trigger came:
    // the page asked it to play, which no fetch of the load waits for after (`fetch_selected`, `mediaPlay`).
    deferred: bool,
    play_requested: bool,
    // Whether the current load selects among the `<source>` children — the children mode, whose candidate's failure is
    // the candidate's, not the element's — its candidate, none once it is removed from the element, and its pointer: the
    // child it follows, none before the first (the candidate, or the one before a child it followed that was removed:
    // `media_child_detached`); `waiting` where every candidate failed, the algorithm awaiting a `<source>` inserted past
    // it (`source_inserted`).
    children: bool,
    candidate: Option<NodeId>,
    pointer: Option<NodeId>,
    waiting: bool,
    // Its delaying-the-load-event flag (HTML §4.8.11.5): set as its resource selection begins, unset once it has its
    // first frame, fails, waits for a candidate, or puts its fetch off — what its document's load waits on meanwhile
    // (`media_delays_load`).
    delaying: bool,
    // When, on the event loop's clock, the task its resource's fetch lands in is due (as far after the fetch as its server
    // took): what a visit steps to while it delays the load (`media_delays_load`, frame_navigation.rs `loadDueIn`).
    due: f64,
}

// An element's state before its first use.
static INITIAL: Media = Media {
    network: NETWORK_EMPTY,
    ready: HAVE_NOTHING,
    current_src: String::new(),
    current_time: 0.0,
    default_start: 0.0,
    moving: None,
    wake: None,
    due_at: None,
    told: f64::NEG_INFINITY,
    played: Vec::new(),
    seeks: 0,
    show_poster: true,
    duration: f64::NAN,
    playing: false,
    default_rate: 1.0,
    rate: 1.0,
    preserves_pitch: true,
    volume: 1.0,
    muted: false,
    error: 0,
    failures: 0,
    video_size: [0, 0],
    tainted: false,
    load: 0,
    deferred: false,
    play_requested: false,
    children: false,
    candidate: None,
    pointer: None,
    waiting: false,
    delaying: false,
    due: 0.0,
};

impl Default for Media {
    fn default() -> Media {
        INITIAL.clone()
    }
}

impl Media {
    // A seek begun (§4.8.11.9 "seek", its step 4: the show poster flag unset).
    fn seek(&mut self) {
        self.seeks += 1;
        self.show_poster = false;
    }
    // What `currentTime` reads: the default playback start position while there is no media data and it is not 0.
    pub(crate) fn current_time(&self) -> f64 {
        if self.ready == HAVE_NOTHING && self.default_start != 0.0 { self.default_start } else { self.current_time }
    }
    // Whether its position is the end of the resource, its direction of playback forwards: its metadata there, its
    // position the end, its playback rate not negative.
    fn at_end(&self) -> bool {
        self.ready >= HAVE_METADATA && self.current_time == self.duration && self.rate >= 0.0
    }
    // …and whether it has ended playback so (HTML §4.8.11.8) — what `ended` reads: at the end, with no `loop` attribute
    // (`looping`).
    fn ended(&self, looping: bool) -> bool {
        self.at_end() && !looping
    }
    // Its position brought up to `clock`, while it moves: no later than the end of the resource.
    fn advance(&mut self, clock: f64) {
        let Some((since, from)) = self.moving else { return };
        let at = from + (clock - since).max(0.0) / 1000.0 * self.rate;
        let at = self.due_at.filter(|due| (at - due).abs() < SAME_POSITION).unwrap_or(at);
        self.current_time = if self.duration.is_nan() { at } else { at.min(self.duration) };
    }
    // …and stopped there, what it played kept.
    fn stop_moving(&mut self, clock: f64) {
        self.advance(clock);
        self.played = self.played();
        self.moving = None;
        self.due_at = None;
    }
    // Whether its position is to move: it is potentially playing — not paused, its data there, not at the end of the
    // resource (a looping element's seek back to the start on its way) — at a playback rate other than 0.
    fn moves(&self) -> bool {
        self.playing && self.ready > HAVE_CURRENT_DATA && self.rate != 0.0 && !self.at_end()
    }
    // The ranges of the timeline it has played (§4.8.11.8 `played`), in order, those that overlap or touch one.
    fn played(&self) -> Vec<[f64; 2]> {
        let mut ranges = self.played.clone();
        ranges.extend(self.moving.map(|(_, from)| [from, self.current_time]).filter(|[from, to]| from < to));
        ranges.sort_by(|a, b| a[0].total_cmp(&b[0]));
        ranges.into_iter().fold(Vec::new(), |mut merged: Vec<[f64; 2]>, [from, to]| {
            match merged.last_mut().filter(|last| from <= last[1]) {
                Some(last) => last[1] = last[1].max(to),
                None => merged.push([from, to]),
            }
            merged
        })
    }
}
// Two positions the same: nearer than any two of a media timeline's are.
const SAME_POSITION: f64 = 1e-6;
// How long an element plays between two `timeupdate`s (HTML: no more often than every 15 ms, no less than every 250).
const TIMEUPDATE_MS: f64 = 250.0;
// Whether the element `id` has a `loop` attribute.
fn looping(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.plain_attr("loop").is_some())
}

// The poster frames (HTML §4.8.12): each image a video's `poster` URL obtained — by that URL, as a page fetches each
// once (subresources.rs `timed_resources`), its bytes decoded the first time a layout or a paint asks for it — the
// layout of a video showing it, whose natural size is its (`video_natural_size`), and once per URL whatever asks — and
// the URL of each video's poster as it was last connected, with the attribute's value that named it: one changed since
// names no poster frame until it is obtained.
#[derive(Default)]
pub(crate) struct Posters {
    frames: std::cell::RefCell<std::collections::HashMap<String, Poster>>,
    named: rustc_hash::FxHashMap<NodeId, (String, String)>,
}
enum Poster {
    Obtained(Vec<u8>),
    // …none for bytes that are no image.
    Decoded(Option<std::sync::Arc<crate::image_decode::Bitmap>>),
}
impl Posters {
    // The video `id`'s poster attribute `value` names `url` (None: it has none).
    pub(crate) fn name(&mut self, id: NodeId, named: Option<(String, String)>) {
        match named {
            Some(named) => self.named.insert(id, named),
            None => self.named.remove(&id),
        };
    }
    // `url` obtained `bytes`.
    pub(crate) fn obtained(&mut self, url: String, bytes: Vec<u8>) {
        self.frames.get_mut().insert(url, Poster::Obtained(bytes));
    }
    // …`id` freed, and every element `live` does not keep.
    pub(crate) fn forget(&mut self, id: NodeId) {
        if !self.named.is_empty() {
            self.named.remove(&id);
        }
    }
    pub(crate) fn retain(&mut self, live: impl Fn(&NodeId) -> bool) {
        self.named.retain(|id, _| live(id));
    }
}

impl RealmArena {
    // The poster frame of the video `id`: the image its `poster` attribute's URL obtained — none where it has no such
    // attribute, or one that names no image obtained.
    pub(crate) fn poster_frame(&self, id: NodeId) -> Option<std::sync::Arc<crate::image_decode::Bitmap>> {
        let (value, url) = self.posters.named.get(&id)?;
        self.get(id)?.plain_attr("poster").filter(|v| v == value)?;
        let mut frames = self.posters.frames.borrow_mut();
        let poster = frames.get_mut(url)?;
        if let Poster::Obtained(bytes) = poster {
            let decoded = match std::panic::catch_unwind(|| crate::image_decode::decode(bytes, None)) {
                Ok(crate::image_decode::Decoded::Bitmap(b)) if !b.rgba.is_empty() || b.vector.is_some() => Some(std::sync::Arc::new(b)),
                _ => None,
            };
            *poster = Poster::Decoded(decoded);
        }
        match poster {
            Poster::Decoded(decoded) => decoded.clone(),
            Poster::Obtained(_) => None,
        }
    }
    // Whether the video `id` represents its poster frame (§4.8.12): it has one, and its show poster flag is set or it has
    // no frame of its video to show — else its frame, where it has one.
    pub(crate) fn video_shows_poster(&self, id: NodeId) -> bool {
        (self.media(id).show_poster || !self.video_frames.contains_key(&id)) && self.poster_frame(id).is_some()
    }
    // What a video element says of itself as an image source (canvas_image.rs): its decoded frame's size — none where it
    // has none — and whether that frame taints a canvas.
    pub(crate) fn video_source_facts(&self, id: NodeId) -> (Option<[u32; 2]>, bool) {
        let m = self.media(id);
        (self.video_frames.contains_key(&id).then_some(m.video_size), m.tainted)
    }
    // …and the natural size of the playback area it lays out (HTML §4.8.12): its poster frame's while it represents that
    // (`video_shows_poster`) — before its metadata, and after it until it plays or seeks: Chrome's `poster.png` video is
    // 102x77 until a seek makes it 320x240, where Firefox takes the video's as soon as it has it — else its video
    // resource's once its metadata is known; none before, and none of no size. A poster that failed to load is no poster
    // frame (HTML: "if this fails … there is no poster frame"): its video is its resource's size, as in Firefox, where
    // Chrome leaves one of a 404 poster 300x150.
    pub(crate) fn video_natural_size(&self, id: NodeId) -> Option<[f64; 2]> {
        if let Some(poster) = self.poster_frame(id).filter(|_| self.video_shows_poster(id)) {
            return Some([poster.width, poster.height].map(f64::from));
        }
        let m = self.media(id);
        (m.ready >= HAVE_METADATA && m.video_size[0] > 0 && m.video_size[1] > 0).then(|| m.video_size.map(f64::from))
    }
    // …which moved, as a canvas's does with its bitmap (canvas_state.rs): its box laid out again, in the realm whose tree it is in — stamped, as a write to it is, so the walk
    // reads its size again rather than splice back the record of the last (walk.rs `splice`).
    pub(crate) fn replaced_resized(&mut self, id: NodeId) {
        if let Some(cid) = self.get(id).map(|n| n.realm) {
            let arena = self.enter(cid);
            arena.stamp_change(id);
            arena.note_shown_changed(1);
        }
    }
    // The poster `url` obtained `bytes` (media.rs `Posters`): every video it is the poster frame of laid out again.
    pub(crate) fn poster_obtained(&mut self, url: String, bytes: Vec<u8>) {
        let named: Vec<NodeId> = self.posters.named.iter().filter(|(_, (_, u))| *u == url).map(|(&id, _)| id).collect();
        self.posters.obtained(url, bytes);
        for id in named {
            self.replaced_resized(id);
        }
    }
    fn media(&self, id: NodeId) -> &Media {
        self.media.get(&id).unwrap_or(&INITIAL)
    }
    fn media_mut(&mut self, id: NodeId) -> &mut Media {
        self.media.entry(id).or_default()
    }
    // …its position brought up to the clock where it plays.
    pub(crate) fn media_up_to_date(&mut self, id: NodeId) -> &Media {
        if self.media(id).moving.is_some() {
            let clock = self.event_loop.now();
            self.media_mut(id).advance(clock);
        }
        self.media(id)
    }
    // `run`, a media element's children from index `at` on, taken out of it (§4.8.11.5): the candidate among them no longer
    // one — its failure no `error` at it — and a pointer that followed one now follows the child before them, the pointer
    // sitting between nodes.
    pub(crate) fn media_children_detached(&mut self, media: NodeId, run: &[NodeId], at: usize) {
        let m = self.media(media);
        let among = |node: Option<NodeId>| node.is_some_and(|n| run.contains(&n));
        let (candidate, pointer) = (among(m.candidate), among(m.pointer));
        if !candidate && !pointer {
            return;
        }
        let before = at.checked_sub(1).and_then(|at| self.get(media)?.children.get(at).copied());
        let m = self.media_mut(media);
        if candidate {
            m.candidate = None;
        }
        if pointer {
            m.pointer = before;
        }
    }
    // HTMLSourceElement's insertion steps (HTML §4.8.11.2 `source`): into a media element with no `src` whose network
    // state is EMPTY, the resource selection algorithm invoked — its first step, NO_SOURCE, its rest as the stable state
    // comes — `Some((load, false))`; into one whose children mode waits for a candidate, past its pointer, the wait over —
    // the next candidate tried as the stable state comes — `Some((load, true))`.
    fn source_inserted(&mut self, media: NodeId, source: NodeId) -> Option<(u32, bool)> {
        let n = self.get(media).filter(|n| is_media(n))?;
        let at = |node: NodeId| n.children.iter().position(|&c| c == node);
        let index = at(source)?;
        let m = self.media(media);
        if m.network == NETWORK_EMPTY && n.plain_attr("src").is_none() {
            let m = self.media_mut(media);
            m.network = NETWORK_NO_SOURCE;
            m.delaying = true;
            return Some((m.load, false));
        }
        if !m.waiting || m.pointer.and_then(at).is_some_and(|pointer| index < pointer) {
            return None;
        }
        let m = self.media_mut(media);
        m.waiting = false;
        Some((m.load, true))
    }
}

pub(crate) fn is_media(n: &crate::dom::NodeData) -> bool {
    n.is_html_named("video") || n.is_html_named("audio")
}
impl RealmArena {
    // A media element created with its attributes — the parser's, a clone's: one with a `muted` attribute muted (HTML
    // §4.8.11.13: "when a media element is created, if the element has a muted content attribute specified, then the
    // muted IDL attribute should be set to true"); one an `setAttribute('muted')` gave it later not (Chrome and Firefox
    // reject its play() as an unmuted one's, csim-bench img13 `m9`).
    pub(crate) fn media_created(&mut self, id: NodeId) {
        if self.get(id).is_some_and(|n| is_media(n) && n.plain_attr("muted").is_some()) {
            self.media_mut(id).muted = true;
        }
    }
}

// `steps` run on the media element `id`, which lay it out again where they changed its playback area's natural size
// (`video_natural_size`): a load's or a failure's forgetting its resource, its metadata, a play's or a seek's unsetting
// its show poster flag.
fn resizing<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>, id: NodeId, steps: impl FnOnce(&mut v8::PinScope<'s, 'i>)) {
    let size = |scope: &mut v8::PinScope<'s, 'i>| crate::dom::dom(scope).arena.video_natural_size(id);
    let before = size(scope);
    steps(scope);
    if size(scope) != before {
        crate::dom::dom(scope).arena.replaced_resized(id);
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "mediaGet", media_get);
    crate::dom::register(scope, ns, "mediaSet", media_set);
    crate::dom::register(scope, ns, "mediaLoad", media_load);
    crate::dom::register(scope, ns, "mediaInvoke", media_invoke);
    crate::dom::register(scope, ns, "mediaPlay", media_play);
    crate::dom::register(scope, ns, "mediaPause", media_pause);
    crate::dom::register(scope, ns, "mediaPlayed", media_played);
    crate::dom::register(scope, ns, "mediaSourceInserted", media_source_inserted);
    crate::dom::register(scope, ns, "canPlayType", can_play_type_op);
}

// `canPlayType` (§4.8.11.3): '' for a container we cannot demux or a codec we do not decode in it; for MP4 or WebM with no
// `codecs` to say what is in it 'maybe'; 'probably' where every codec it names is one we decode there — H.264, VP9 or AV1
// in MP4, VP8, VP9 or AV1 in WebM (video.rs, av1.rs) — or an audio one the container carries (an audio track is no
// obstacle to loading the video, which is all the element does). For an audio type, what Chrome answers: audio is not
// decoded at all, but the playback state an element keeps for it does not need it to be, and a page picks the format it
// plays by the answer (Howler, Modernizr). Chrome's answers, measured — but for Ogg and Matroska (`video/ogg`,
// `audio/matroska`, …), containers we demux not at all, which Chrome answers maybe.
pub(crate) fn can_play_type(ty: &str) -> &'static str {
    // (…the type parsed as a MIME type, the engine's parser: a quoted `codecs` list whole, the first of a name kept)
    let Some(mime) = crate::mime::parse(ty) else { return "" };
    let Some((bare, plays)) = known_type(&mime.essence) else { return "" };
    // (…an empty `codecs` saying no more than none)
    let named = mime.parameters.iter().find(|(name, _)| name == "codecs").map(|(_, value)| value.as_str());
    let Some(named) = named.filter(|n| !n.trim().is_empty()) else { return bare };
    // (…an empty item in a list naming no codec we play — Chrome)
    if named.split(',').all(|c| plays(&c.trim().to_ascii_lowercase())) { "probably" } else { "" }
}
// A type's answer with no `codecs`, and the codecs it plays.
fn known_type(container: &str) -> Option<(&'static str, fn(&str) -> bool)> {
    // (…a codec named alone, or with a profile after a dot)
    fn family(c: &str, names: &[&str]) -> bool {
        names.iter().any(|n| c == *n || c.strip_prefix(n).is_some_and(|rest| rest.starts_with('.')))
    }
    fn mp4_audio(c: &str) -> bool {
        family(c, &["mp4a"]) || matches!(c, "flac" | "opus" | "mp3")
    }
    Some(match container {
        "video/mp4" => ("maybe", |c| family(c, &["avc1", "avc3", "av01", "vp09", "mp4a"]) || matches!(c, "opus" | "flac" | "mp3")),
        "video/webm" => ("maybe", |c| family(c, &["av01", "vp09"]) || matches!(c, "vp8" | "vp9" | "vp8.0" | "vp9.0" | "opus" | "vorbis")),
        "audio/mpeg" | "audio/mp3" => ("probably", |c| c == "mp3"),
        "audio/aac" | "audio/flac" => ("probably", |_| false),
        "audio/mp4" | "audio/x-m4a" => ("maybe", mp4_audio),
        "audio/ogg" => ("maybe", |c| matches!(c, "vorbis" | "opus" | "flac")),
        "audio/webm" => ("maybe", |c| matches!(c, "vorbis" | "opus")),
        "audio/wav" | "audio/x-wav" => ("maybe", |c| c == "1"),
        _ => return None,
    })
}
// __dom.canPlayType(type) -> '', 'maybe' or 'probably' (`can_play_type`).
fn can_play_type_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let ty = args.get(0).to_rust_string_lossy(scope);
    let answer = can_play_type(&ty);
    rv.set(v8::String::new(scope, answer).map_or_else(|| v8::undefined(scope).into(), Into::into));
}

// The media state a member reads or writes, by the code the bindings name it with.
const NETWORK_STATE: u32 = 0;
const READY_STATE: u32 = 1;
const CURRENT_TIME: u32 = 2;
const DURATION: u32 = 3;
const PAUSED: u32 = 4;
const DEFAULT_PLAYBACK_RATE: u32 = 5;
const PLAYBACK_RATE: u32 = 6;
const PRESERVES_PITCH: u32 = 7;
const VOLUME: u32 = 8;
const MUTED: u32 = 9;
const VIDEO_WIDTH: u32 = 10;
const VIDEO_HEIGHT: u32 = 11;
const CURRENT_SRC: u32 = 12;
const ERROR: u32 = 13;
const ENDED: u32 = 14;
const SEEKING: u32 = 15;

fn element(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<NodeId> {
    crate::node_handle::nid_of(scope, value)
}

// __dom.mediaGet(media, member) -> what the member (`NETWORK_STATE` …) reads: a number, a boolean, the current source
// URL; for `ERROR`, the failure's number (0 for no error), which the bindings make its MediaError by.
fn media_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = element(scope, args.get(0)) else { return };
    let code = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    if code == CURRENT_SRC {
        let src = crate::dom::dom(scope).arena.media(id).current_src.clone();
        return rv.set(v8::String::new(scope, &src).map_or_else(|| v8::undefined(scope).into(), Into::into));
    }
    let m = crate::dom::dom(scope).arena.media_up_to_date(id);
    match code {
        NETWORK_STATE => rv.set_uint32(u32::from(m.network)),
        READY_STATE => rv.set_uint32(u32::from(m.ready)),
        CURRENT_TIME => rv.set_double(m.current_time()),
        DURATION => rv.set_double(m.duration),
        PAUSED => rv.set_bool(!m.playing),
        DEFAULT_PLAYBACK_RATE => rv.set_double(m.default_rate),
        PLAYBACK_RATE => rv.set_double(m.rate),
        PRESERVES_PITCH => rv.set_bool(m.preserves_pitch),
        VOLUME => rv.set_double(m.volume),
        MUTED => rv.set_bool(m.muted),
        VIDEO_WIDTH => rv.set_uint32(m.video_size[0]),
        VIDEO_HEIGHT => rv.set_uint32(m.video_size[1]),
        ERROR => rv.set_uint32(if m.error == 0 { 0 } else { m.failures }),
        SEEKING => rv.set_bool(m.seeks > 0),
        ENDED => {
            let looping = looping(&crate::dom::dom(scope).arena, id);
            rv.set_bool(crate::dom::dom(scope).arena.media(id).ended(looping));
        }
        _ => {}
    }
}

// __dom.mediaPlayed(media) -> the ranges it has played (`Media::played`), a list of `[start, end]`.
fn media_played(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = element(scope, args.get(0)) else { return };
    let ranges = crate::dom::dom(scope).arena.media_up_to_date(id).played();
    let ranges: Vec<v8::Local<v8::Value>> = ranges.iter().map(|range| {
        let ends = range.map(|end| v8::Number::new(scope, end).into());
        v8::Array::new_with_elements(scope, &ends).into()
    }).collect();
    rv.set(v8::Array::new_with_elements(scope, &ranges).into());
}

// What `mediaSet` answers: done, or — a volume outside [0, 1] — an IndexSizeError for the bindings to throw, or — a
// playback rate below 0, which no engine plays backwards at — a NotSupportedError.
const DONE: u32 = 0;
const NO_SUCH_RATE: u32 = 1;
const OUT_OF_RANGE: u32 = 2;

// __dom.mediaSet(media, member, value) -> `DONE`, `NO_SUCH_RATE` or `OUT_OF_RANGE`: the member set — a rate, the volume (0 to 1),
// mutedness or pitch preservation, its event (`ratechange`, `volumechange`: §4.8.11.8, §4.8.11.13) queued only where
// what it reads changed; the current time — a seek, `seeking` true from now, its `seeking`, `timeupdate` and `seeked`
// queued, where there is media data, else the default playback start position, which reads back. A value that reads the
// same is not written: -0 for 0 reads back 0.
fn media_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_uint32(DONE);
    let Some(id) = element(scope, args.get(0)) else { return };
    replaying(scope, id, |scope| media_set_steps(scope, id, args, rv));
}
fn media_set_steps(scope: &mut v8::PinScope<'_, '_>, id: NodeId, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let which = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let value = args.get(2);
    let (number, flag) = (value.number_value(scope).unwrap_or(f64::NAN), value.boolean_value(scope));
    let m = crate::dom::dom(scope).arena.media_mut(id);
    // (…`value` written where it differs, `event` owed then)
    fn write<T: PartialEq>(slot: &mut T, value: T, event: &'static [&'static str]) -> &'static [&'static str] {
        if *slot == value {
            return &[];
        }
        *slot = value;
        event
    }
    let owed: &[&str] = match which {
        // (…one no resource plays at, which Chrome ignores; Firefox throws an error of its own)
        DEFAULT_PLAYBACK_RATE if number < 0.0 => &[],
        DEFAULT_PLAYBACK_RATE => write(&mut m.default_rate, number, &["ratechange"]),
        PLAYBACK_RATE if number < 0.0 => return rv.set_uint32(NO_SUCH_RATE),
        PLAYBACK_RATE => write(&mut m.rate, number, &["ratechange"]),
        PRESERVES_PITCH => {
            m.preserves_pitch = flag;
            &[]
        }
        VOLUME if !(0.0..=1.0).contains(&number) => return rv.set_uint32(OUT_OF_RANGE),
        VOLUME => write(&mut m.volume, number, &["volumechange"]),
        MUTED => write(&mut m.muted, flag, &["volumechange"]),
        CURRENT_TIME if m.ready == HAVE_NOTHING => {
            m.default_start = number + 0.0;
            &[]
        }
        // (…the new position no later than the end of the resource and no earlier than its start: the seek's steps 8-9)
        CURRENT_TIME => {
            m.current_time = number.min(m.duration).max(0.0) + 0.0;
            m.seek();
            &SEEK
        }
        _ => &[],
    };
    // (…an element made audible while it plays, by no user's activation, not allowed to play any more: the internal pause
    // steps — paused at once, its `timeupdate` and `pause` behind its `volumechange` — Chrome and Firefox, rv `ap`)
    let arena = &mut crate::dom::dom(scope).arena;
    let audible = matches!(which, VOLUME | MUTED) && !owed.is_empty();
    if audible && arena.media(id).playing && !allowed_to_play(arena, id) {
        arena.media_mut(id).playing = false;
        return queue_events(scope, id, &["volumechange", "timeupdate", "pause", ABORT_PLAY]);
    }
    if !owed.is_empty() {
        queue_events(scope, id, owed);
    }
    if which == CURRENT_TIME && !owed.is_empty() {
        reached_end(scope, id);
    }
}
// HTML §4.8.11.8: the current playback position reaching the end of the resource, the direction of playback forwards —
// as it plays to there, a seek takes it there, or play() starts it playing from there. An element with a
// `loop` attribute seeks back to the start: a task queued that does (`Task::Loop`) — where it plays; a paused one stays
// at the end, as Chrome and Firefox leave it (csim-bench gen46 `loop2`), its playback not moving on from there. Else a
// task queued that fires `timeupdate`, pauses an element playing (its `pause`, its pending play promises rejected with
// an AbortError) and fires `ended`.
fn reached_end(scope: &mut v8::PinScope<'_, '_>, id: NodeId) {
    let arena = &mut crate::dom::dom(scope).arena;
    let looping = looping(arena, id);
    let m = arena.media_mut(id);
    if !m.at_end() {
        return;
    }
    if looping {
        if m.playing {
            queue_task(scope, id, Task::Loop, None);
        }
        return;
    }
    if std::mem::take(&mut m.playing) {
        queue_events(scope, id, &["timeupdate", "pause", ABORT_PLAY, "ended"]);
    } else {
        queue_events(scope, id, &["timeupdate", "ended"]);
    }
}

// __dom.mediaLoad(media, host) — the media element load algorithm (§4.8.11.5), whichever asked — its `src` set, load()
// — `host` the steps its fetch is made by: this load the current one (what an earlier one queued superseded); an
// `abort` for a load under way or done, and, for an element that had any state, an `emptied` — a `timeupdate` too where
// its position was not at the start — fired from a task, its state forgotten (no media data, paused, at the start, no
// duration, no frame), its pending play promises rejected with an AbortError; no error; its playback rate its default
// one (Chrome and Firefox: 1 after `playbackRate = 2; load()`, rv `rate`); then the resource selection algorithm
// (`invoke_selection`).
fn media_load(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = element(scope, args.get(0)) else { return };
    replaying(scope, id, |scope| media_load_steps(scope, id, args));
}
fn media_load_steps(scope: &mut v8::PinScope<'_, '_>, id: NodeId, args: v8::FunctionCallbackArguments<'_>) {
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(1)) else { return };
    let cid = crate::dom::realm_id(scope);
    let arena = &mut crate::dom::dom(scope).arena;
    let m = arena.media_mut(id);
    m.load += 1;
    let mut owed = Vec::new();
    if matches!(m.network, NETWORK_LOADING | NETWORK_IDLE) {
        owed.push("abort");
    }
    let had = m.network != NETWORK_EMPTY;
    if had {
        owed.push("emptied");
        // (…where `currentTime` read other than 0 — the default playback start position too, which the load keeps, as
        // Chrome: Firefox fires it, Chrome not, csim-bench img13 `m4`; HTML: "if this changed the official playback
        // position")
        if m.current_time() != 0.0 {
            owed.push("timeupdate");
        }
        m.ready = HAVE_NOTHING;
        m.playing = false;
        m.current_time = 0.0;
        m.duration = f64::NAN;
        m.played.clear();
        arena.text_tracks_restarted(id);
    }
    let m = arena.media_mut(id);
    // (…no seek under way: what one had queued is the earlier load's)
    m.seeks = 0;
    m.error = 0;
    m.rate = m.default_rate;
    m.deferred = false;
    m.play_requested = false;
    m.children = false;
    m.candidate = None;
    m.pointer = None;
    m.waiting = false;
    m.network = NETWORK_EMPTY;
    arena.media_arrived.remove(&id);
    if had {
        arena.video_frames.remove(&id);
    }
    if !owed.is_empty() {
        queue_events(scope, id, &owed);
    }
    // (…its pending play promises rejected with an AbortError at once: HTML "take pending play promises and reject")
    let el = crate::dom::node_value(scope, Some(id));
    settle_play(scope, el, ABORTED);
    invoke_selection(scope, cid, id, host);
}

// HTML's resource selection algorithm invoked on an element whose network state is EMPTY (§4.8.11.5): its first step,
// NO_SOURCE, its rest once the stable state comes (`run_select`) — none for one that has a state already (a load ran, or
// a `<source>` inserted into it invoked it).
fn invoke_selection(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, host: v8::Local<'_, v8::Function>) {
    let m = crate::dom::dom(scope).arena.media_mut(id);
    if m.network != NETWORK_EMPTY {
        return;
    }
    m.network = NETWORK_NO_SOURCE;
    m.show_poster = true;
    m.delaying = true;
    select_soon(scope, cid, id, host, false);
}
// __dom.mediaInvoke(media, host) — `invoke_selection` for an element created with a `src` (the parser's, a clone's,
// whose attribute change steps do not run).
fn media_invoke(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = element(scope, args.get(0)) else { return };
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(1)) else { return };
    let cid = crate::dom::realm_id(scope);
    invoke_selection(scope, cid, id, host);
}
// __dom.mediaSourceInserted(parent, source, host) — HTMLSourceElement's insertion steps (`source_inserted`): the resource
// selection algorithm invoked, or its children mode's wait for a candidate over — the next one tried as the stable state
// comes.
fn media_source_inserted(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(media), Some(source)) = (element(scope, args.get(0)), element(scope, args.get(1))) else { return };
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(2)) else { return };
    let cid = crate::dom::realm_id(scope);
    let Some((_, resumed)) = crate::dom::dom(scope).arena.source_inserted(media, source) else { return };
    select_soon(scope, cid, media, host, resumed);
}
// …the rest of the algorithm awaiting the stable state (a microtask) under the current load — `resumed`, its children
// mode's search for the next candidate going on.
fn select_soon(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, host: v8::Local<'_, v8::Function>, resumed: bool) {
    let load = crate::dom::dom(scope).arena.media(id).load;
    let el = crate::dom::node_value(scope, Some(id));
    let items = [
        el,
        v8::Integer::new_from_unsigned(scope, load).into(),
        host.into(),
        v8::Integer::new(scope, cid).into(),
        v8::Boolean::new(scope, resumed).into(),
    ];
    let data = v8::Array::new_with_elements(scope, &items);
    let Some(step) = v8::Function::builder(run_select).data(data.into()).build(scope) else { return };
    crate::dom::call_host_step(scope, "queueMicrotask", &[step.into()]);
}
fn run_select(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(data) = v8::Local::<v8::Array>::try_from(args.data()) else { return };
    let [el, load, host, cid, resumed] = [0, 1, 2, 3, 4].map(|i| data.get_index(scope, i).unwrap_or_else(|| v8::undefined(scope).into()));
    let (Some(id), Ok(host)) = (element(scope, el), v8::Local::<v8::Function>::try_from(host)) else { return };
    let (load, cid) = (load.uint32_value(scope).unwrap_or(0), cid.int32_value(scope).unwrap_or(0));
    if !is_current(&crate::dom::dom(scope).arena, id, load) {
        return;
    }
    if resumed.is_true() {
        let m = crate::dom::dom(scope).arena.media_mut(id);
        m.network = NETWORK_LOADING;
        m.delaying = true;
        next_candidate(scope, cid, id, load, host);
    } else {
        select(scope, cid, id, load, host);
    }
}
// The resource selection algorithm's synchronous section, at the stable state, its mode decided then: with a `src`,
// the attribute mode — the network state LOADING, a `loadstart` queued, the URL the `src` parses to its current source,
// fetched (`fetch_selected`) — an empty `src`, or one that parses to none, failing (`Task::Failed`); else with a
// `<source>` child the children mode — LOADING, a `loadstart`, its candidates tried (`next_candidate`); else nothing to
// select, the network state EMPTY.
fn select(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, load: u32, host: v8::Local<'_, v8::Function>) {
    let Some(doc) = crate::dom::node_document(scope, id) else { return };
    let arena = crate::dom::realm(scope, cid);
    let Some(n) = arena.get(id) else { return };
    let src = n.plain_attr("src").map(str::to_owned);
    let source_child = n.children.iter().any(|&c| arena.get(c).is_some_and(|c| c.is_html_named("source")));
    if src.is_none() && !source_child {
        let m = arena.media_mut(id);
        m.network = NETWORK_EMPTY;
        m.delaying = false;
        return load_settled(scope);
    }
    let url = src.as_deref().filter(|s| !s.is_empty()).and_then(|s| arena.parse_document_url(doc, s)).map(|u| u.href().to_owned());
    let m = arena.media_mut(id);
    m.network = NETWORK_LOADING;
    m.children = src.is_none();
    queue_events(scope, id, &["loadstart"]);
    if src.is_none() {
        return next_candidate(scope, cid, id, load, host);
    }
    match url {
        Some(url) => fetch_selected(scope, cid, id, load, url, host),
        None => queue_task(scope, id, Task::Failed, None),
    }
}
// The children mode's next candidate (§4.8.11.5), in tree order from its pointer, which moves to it: one that fails at
// once — no `src`, an empty one, a `type` we cannot play (`can_play_type`, an empty one none), a `media` that does not
// match the realm's viewport, a URL that does not parse — its `error` queued at it and the next one tried; the first that
// does not, the current source, fetched (`fetch_selected`); none left, the network state NO_SOURCE, the algorithm waiting
// for a `<source>` inserted past the pointer (`source_inserted`).
fn next_candidate(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, load: u32, host: v8::Local<'_, v8::Function>) {
    let Some(doc) = crate::dom::node_document(scope, id) else { return };
    loop {
        let arena = crate::dom::realm(scope, cid);
        let (Some(n), m) = (arena.get(id), arena.media(id)) else { return };
        if m.load != load || !m.children || m.waiting {
            return;
        }
        let start = m.pointer.map_or(0, |node| n.children.iter().position(|&c| c == node).map_or(n.children.len(), |at| at + 1));
        let candidate = n.children.iter().skip(start).find_map(|&c| {
            let source = arena.get(c).filter(|c| c.is_html_named("source"))?;
            let playable = source.plain_attr("type").is_none_or(|ty| ty.is_empty() || !can_play_type(ty).is_empty());
            let src = source.plain_attr("src").filter(|src| !src.is_empty() && playable).map(str::to_owned);
            Some((c, src, source.plain_attr("media").map(str::to_owned)))
        });
        let Some((source, mut src, media)) = candidate else {
            let m = arena.media_mut(id);
            m.waiting = true;
            m.network = NETWORK_NO_SOURCE;
            m.delaying = false;
            return load_settled(scope);
        };
        if let Some(media) = media.filter(|_| src.is_some()) {
            let viewport = crate::viewport::of(scope, cid).map(|v| v as f32);
            if !crate::media_query_lists::matches(scope, cid, &media, (viewport[0], viewport[1])) {
                src = None;
            }
        }
        let arena = crate::dom::realm(scope, cid);
        let url = src.and_then(|s| arena.parse_document_url(doc, &s)).map(|u| u.href().to_owned());
        let m = arena.media_mut(id);
        m.candidate = Some(source);
        m.pointer = Some(source);
        match url {
            Some(url) => return fetch_selected(scope, cid, id, load, url, host),
            None => queue_task(scope, id, Task::SourceError, Some(source)),
        }
    }
}
// The selected resource `url`, the element's current source: fetched (`fetch_resource`), or — `preload` none, ASCII
// case-insensitively, the fetch put off until the page asks it to play, unless `autoplay` overrides it (an element that
// will play must buffer: HTML's note on `preload`) or the page asked already — the network state IDLE and a `suspend`
// queued, the fetch waiting for `mediaPlay`.
fn fetch_selected(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, load: u32, url: String, host: v8::Local<'_, v8::Function>) {
    let arena = crate::dom::realm(scope, cid);
    let deferred = !arena.media(id).play_requested
        && arena.get(id).is_some_and(|n| n.plain_attr("preload").is_some_and(|p| p.eq_ignore_ascii_case("none")) && n.plain_attr("autoplay").is_none());
    let m = arena.media_mut(id);
    m.current_src = url.clone();
    if deferred {
        m.network = NETWORK_IDLE;
        m.deferred = true;
        m.delaying = false;
        queue_events(scope, id, &["suspend"]);
        return load_settled(scope);
    }
    fetch_resource(scope, cid, id, load, url, host);
}
// …and fetched (subresource_obtain.rs `fetch_media`): in a document that is not fully active — a `createHTMLDocument`'s,
// a DOMParser's, template contents' — failing, such a document loading nothing.
fn fetch_resource(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, load: u32, url: String, host: v8::Local<'_, v8::Function>) {
    let doc = crate::dom::node_document(scope, id).filter(|&doc| crate::dom::realm(scope, cid).document_fully_active(doc));
    let (outcome, took) = match doc {
        Some(doc) => crate::subresource_obtain::fetch_media(scope, host, cid, id, doc, url, load),
        None => (crate::subresource_obtain::MediaFetched::Failed, 0.0),
    };
    fetched(scope, cid, id, load, outcome, took, host);
}
// What the fetch of the element `id`'s resource under `load` came to, while that is its current load: the resource,
// whose media data processing runs from a task (`Task::Fetched`); a failure — the attribute mode's the element's own
// (`Task::Failed`), the children mode's its candidate's, its `error` queued at it where it is the element's still, and the
// next one tried; or, a service worker's to answer, nothing yet (subresource_obtain.rs hands it here then).
pub(crate) fn fetched(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, load: u32, outcome: crate::subresource_obtain::MediaFetched, took: f64, host: v8::Local<'_, v8::Function>) {
    use crate::subresource_obtain::MediaFetched;
    if !is_current(&crate::dom::dom(scope).arena, id, load) {
        return;
    }
    match outcome {
        MediaFetched::Pending => {}
        MediaFetched::Arrived(resource) => {
            let arena = &mut crate::dom::dom(scope).arena;
            arena.media_arrived.insert(id, resource);
            let clock = arena.event_loop.now();
            arena.media_mut(id).due = clock + took;
            queue_task_in(scope, id, Task::Fetched, took);
        }
        MediaFetched::Failed => {
            let m = crate::dom::dom(scope).arena.media(id);
            if !m.children {
                queue_task_in(scope, id, Task::Failed, took);
                return;
            }
            if let Some(candidate) = m.candidate {
                queue_task(scope, id, Task::SourceError, Some(candidate));
            }
            next_candidate(scope, cid, id, load, host);
        }
    }
}

// What `mediaPlay` answers: played, or rejected — the element not allowed to play (a NotAllowedError), its resource not
// supported (a NotSupportedError).
const PLAYED: u32 = 0;
const NOT_ALLOWED: u32 = 1;
const NOT_SUPPORTED: u32 = 2;

// Whether the element `id` is allowed to play (HTML leaves it to the user agent; Chrome and Firefox agree, csim-bench
// img13 `m9`): an inaudible one — muted, or at volume 0 — or one whose document's window has sticky activation (a user
// has interacted with the page), or any, where the session allows it (`autoplay`, the driver's). What `autoplay` starts
// by too.
fn allowed_to_play(arena: &RealmArena, id: NodeId) -> bool {
    let m = arena.media(id);
    arena.autoplay || m.muted || m.volume == 0.0 || arena.get(id).is_some_and(|n| arena.sticky_activated(n.realm))
}

// __dom.mediaPlay(media, host) -> HTML's play() (§4.8.11.8), `PLAYED` or what rejects it: an element not allowed to play
// (`allowed_to_play`), one whose resource is not supported (its error MEDIA_ERR_SRC_NOT_SUPPORTED, every error this model
// has); else the internal play steps — an element whose network state is EMPTY invoking its resource selection
// algorithm, one that has ended playback sought back to the start, a paused element unpaused, its `play` then — with no
// data to play from (up to HAVE_CURRENT_DATA) — `waiting`, or `playing`, queued; one playing already, none — and the
// fetch `preload` put off, which playing triggers, made.
fn media_play(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = element(scope, args.get(0)) else { return rv.set_uint32(NOT_SUPPORTED) };
    replaying(scope, id, |scope| media_play_steps(scope, id, args, rv));
}
fn media_play_steps(scope: &mut v8::PinScope<'_, '_>, id: NodeId, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(1)) else { return rv.set_uint32(NOT_SUPPORTED) };
    let cid = crate::dom::realm_id(scope);
    let arena = &crate::dom::dom(scope).arena;
    if !allowed_to_play(arena, id) {
        return rv.set_uint32(NOT_ALLOWED);
    }
    if arena.media(id).error != 0 {
        return rv.set_uint32(NOT_SUPPORTED);
    }
    rv.set_uint32(PLAYED);
    invoke_selection(scope, cid, id, host);
    // (…its promise pending, the bindings', until the element is playing — `RESOLVE`, "notify about playing" — or is
    // paused or loaded again first)
    // (…an element that has ended playback, forwards, sought back to the start of the resource first — its `seeking` queued
    // before the play steps' events, its `timeupdate` and `seeked`, the seek's steps past its stable state, after them)
    let looped = looping(&crate::dom::dom(scope).arena, id);
    let m = crate::dom::dom(scope).arena.media_mut(id);
    let rewound = m.ended(looped);
    if rewound {
        m.current_time = 0.0;
        m.seek();
    }
    let has_data = m.ready > HAVE_CURRENT_DATA;
    let mut events: Vec<&str> = if rewound { vec![SEEK[0]] } else { vec![] };
    let paused = !std::mem::replace(&mut m.playing, true);
    if paused {
        // (…its position marching on from the first, what its cues owe before its `play`)
        if std::mem::take(&mut m.show_poster) {
            let now = m.current_time;
            crate::text_tracks::march(scope, id, now, true);
        }
        events.extend(if has_data { &["play", "playing", RESOLVE][..] } else { &["play", "waiting"][..] });
    } else if has_data {
        events.push(RESOLVE);
    }
    if rewound {
        events.extend(&SEEK[1..]);
    }
    if !events.is_empty() {
        queue_events(scope, id, &events);
    }
    // (…a looping element playing from the end of the resource, sought back to the start behind them)
    if looped {
        reached_end(scope, id);
    }
    let m = crate::dom::dom(scope).arena.media_mut(id);
    m.play_requested = true;
    if std::mem::take(&mut m.deferred) {
        m.network = NETWORK_LOADING;
        let (load, url) = (m.load, m.current_src.clone());
        fetch_resource(scope, cid, id, load, url, host);
    }
}
// __dom.mediaPause(media, host) — the internal pause steps: an element whose network state is EMPTY invoking its
// resource selection algorithm first; a playing element paused, its `timeupdate` then `pause` queued, its pending play
// promises rejected with an AbortError after them; one paused already, none.
fn media_pause(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = element(scope, args.get(0)) else { return };
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(1)) else { return };
    let cid = crate::dom::realm_id(scope);
    invoke_selection(scope, cid, id, host);
    replaying(scope, id, |scope| pause(scope, id));
}
pub(crate) fn pause(scope: &mut v8::PinScope<'_, '_>, id: NodeId) {
    if std::mem::take(&mut crate::dom::dom(scope).arena.media_mut(id).playing) {
        queue_events(scope, id, &["timeupdate", "pause", ABORT_PLAY]);
    }
}

// `steps` run on the media element `id`, which may play it, pause it, or move its position or its rate: what it played by
// now kept, and its playback going on from where the steps left it (`go_on`).
fn replaying<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>, id: NodeId, steps: impl FnOnce(&mut v8::PinScope<'s, 'i>)) {
    let arena = &mut crate::dom::dom(scope).arena;
    let clock = arena.event_loop.now();
    arena.media_mut(id).stop_moving(clock);
    resizing(scope, id, steps);
    let active = crate::node_handle::node_document_of(scope, id).is_none_or(|doc| crate::dom::dom(scope).arena.document_fully_active(doc));
    let m = crate::dom::dom(scope).arena.media_mut(id);
    if active && m.moves() {
        m.stop_moving(clock);
        m.moving = Some((clock, m.current_time));
        if m.told + TIMEUPDATE_MS < clock {
            m.told = clock;
        }
    }
    go_on(scope, id);
}
// The playback of the element `id`, where it moves: the task that goes on with it queued for when it next owes something
// — a `timeupdate`, a cue's start or end, or its own — in place of the one queued before.
fn go_on(scope: &mut v8::PinScope<'_, '_>, id: NodeId) {
    if let Some(wake) = crate::dom::dom(scope).arena.media_mut(id).wake.take() {
        crate::timers::cancel_task(scope, wake);
    }
    let arena = &mut crate::dom::dom(scope).arena;
    let clock = arena.event_loop.now();
    let m = arena.media_mut(id);
    if m.moving.is_none() {
        return;
    }
    let to_end = (m.duration - m.current_time) / m.rate * 1000.0;
    let to_timeupdate = m.told + TIMEUPDATE_MS - clock;
    let (now, rate, end) = (m.current_time, m.rate, m.duration);
    let cue = arena.next_cue_time(id, now).map(|at| ((at - now) / rate * 1000.0, at)).filter(|(to_cue, _)| *to_cue < to_end);
    let (to_next, next) = cue.unwrap_or((to_end, end));
    arena.media_mut(id).due_at = (to_next <= to_timeupdate).then_some(next);
    // (…a timer's delay a whole number of milliseconds, rounded up: due no sooner than what it is due for — and
    // one at least, or a rate high enough to play it all in less, looping, never lets the clock go on)
    let delay = (to_next.min(to_timeupdate) - SAME_POSITION).ceil().max(1.0);
    let wake = queue_task_in(scope, id, Task::Play, delay);
    crate::dom::dom(scope).arena.media_mut(id).wake = wake;
}
// …and that task: the position brought up to the clock, the `timeupdate` queued where it is time for one, its cues
// (text_tracks.rs `march`), one of which may pause it, and the playback at the end of the resource (`reached_end`) or
// going on.
fn play_on(scope: &mut v8::PinScope<'_, '_>, id: NodeId) {
    let arena = &mut crate::dom::dom(scope).arena;
    let clock = arena.event_loop.now();
    let m = arena.media_mut(id);
    m.wake = None;
    m.advance(clock);
    if m.told + TIMEUPDATE_MS - clock < SAME_POSITION {
        m.told = clock;
        queue_events(scope, id, &["timeupdate"]);
    }
    let now = crate::dom::dom(scope).arena.media(id).current_time;
    crate::text_tracks::march(scope, id, now, true);
    let m = crate::dom::dom(scope).arena.media_mut(id);
    if m.at_end() {
        m.stop_moving(clock);
        return reached_end(scope, id);
    }
    if !m.playing {
        m.stop_moving(clock);
    }
    go_on(scope, id);
}
// What the cues of the element `id`'s text tracks are, or which of its tracks are enabled or loading, changed: those at
// its position brought up to it, once it has played or sought (§4.8.11.8 "time marches on"); its playback going on to the
// next of them; and its data all there, where it waited for its tracks (`Task::Enough`).
pub(crate) fn cues_changed(scope: &mut v8::PinScope<'_, '_>, id: NodeId) {
    let arena = &mut crate::dom::dom(scope).arena;
    let m = arena.media_up_to_date(id);
    let (marches, now, moves) = (!m.show_poster, m.current_time, m.moving.is_some());
    let enough = m.ready == HAVE_CURRENT_DATA && arena.text_tracks_ready(id);
    if marches {
        crate::text_tracks::march(scope, id, now, false);
    }
    if moves {
        go_on(scope, id);
    }
    if enough {
        queue_task(scope, id, Task::Enough, None);
    }
}
// The document of realm `cid` is fully active no more (dom.rs `retire_context`): what plays of it stops where it is (§4.8.11.8),
// not paused, as in Firefox and the text; Chrome pauses it.
pub(crate) fn document_inactive(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let arena = &crate::dom::dom(scope).arena;
    let moving: Vec<NodeId> = arena.media.iter().filter(|(_, m)| m.moving.is_some()).map(|(&id, _)| id).collect();
    for id in moving {
        let doc = crate::node_handle::node_document_of(scope, id);
        let arena = &mut crate::dom::dom(scope).arena;
        if doc.and_then(|doc| arena.get(doc)).is_some_and(|doc| doc.realm == cid) {
            let clock = arena.event_loop.now();
            arena.media_mut(id).stop_moving(clock);
            go_on(scope, id);
        }
    }
}
// Whatever plays in the subtree of `node`, just removed from a document: paused, from a task, where it is in no document
// still (§4.8.11.8 "When a media element is removed from a Document"; HTML's microtask, the task Chrome and Firefox pause
// it from).
pub(crate) fn left_document(scope: &mut v8::PinScope<'_, '_>, node: NodeId) {
    let arena = &crate::dom::dom(scope).arena;
    if arena.media.is_empty() {
        return;
    }
    let within = |id: NodeId| std::iter::successors(Some(id), |&n| arena.shadow_including_parent(n)).any(|n| n == node);
    let playing: Vec<NodeId> = arena.media.iter().filter(|&(&id, m)| m.playing && within(id)).map(|(&id, _)| id).collect();
    for id in playing {
        queue_task(scope, id, Task::Left, None);
    }
}

// Whether `load` is the element `id`'s current one, no later load superseding it.
pub(crate) fn is_current(arena: &RealmArena, id: NodeId, load: u32) -> bool {
    arena.media(id).load == load
}

// What a media element task carries out (`run_task`), under the load it was queued for: events fired; the media data
// processing steps of the resource fetched — fetched whole (`progress`, the network state IDLE, `suspend`), its metadata
// (HAVE_METADATA: the duration, a video's size, the seek to the default playback start position: `durationchange`,
// `resize`, `loadedmetadata`, …), its data (HAVE_ENOUGH_DATA: `loadeddata`, `canplay`, `playing`, `canplaythrough` — those
// from `canplay` on once its text tracks are ready, HAVE_CURRENT_DATA until then: Chrome and Firefox) — each queued as the one before ran, as Chrome and Firefox run a timer a `loadedmetadata` listener sets before `loadeddata`
// (csim-bench img13 `m1`); the dedicated media source failure steps; a candidate's `error`; a looping element's seek back
// to the start; its playback going on (`play_on`); a removed element's pause (`left_document`); and an event of its cues (`queue_fire`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Task {
    Events = 0,
    Fetched = 1,
    Metadata = 2,
    Data = 3,
    Failed = 4,
    SourceError = 5,
    Loop = 6,
    Play = 7,
    Left = 8,
    Enough = 9,
    Fire = 10,
}

// A media element task of the element `id`'s current load queued, each at its own turn of the event loop — `source` the
// `<source>` a candidate's error is fired at. (The document's load waits on the element's delaying-the-load-event flag
// meanwhile, not on these: `media_delays_load`.)
fn queue_task(scope: &mut v8::PinScope<'_, '_>, id: NodeId, task: Task, source: Option<NodeId>) {
    let extra = crate::dom::node_value(scope, source);
    queue_with(scope, id, task, extra, 0.0);
}
// …one due `delay` ms from now — its fetch's response lands in it as far after the fetch as its server took — its key on
// the event loop.
fn queue_task_in(scope: &mut v8::PinScope<'_, '_>, id: NodeId, task: Task, delay: f64) -> Option<i64> {
    let extra = v8::null(scope).into();
    queue_with(scope, id, task, extra, delay)
}
// …the events `events`, fired in turn while the load is the element's: one a listener supersedes — setting its `src`,
// calling load() — drops the rest, as the load algorithm removes the element's queued tasks.
fn queue_events(scope: &mut v8::PinScope<'_, '_>, id: NodeId, events: &[&str]) {
    let items: Vec<v8::Local<v8::Value>> = events.iter().filter_map(|e| v8::String::new(scope, e)).map(Into::into).collect();
    let names = v8::Array::new_with_elements(scope, &items).into();
    queue_with(scope, id, Task::Events, names, 0.0);
}
// …and the event `ty` at each of `targets` in turn: a cue's, or a text track's and its element's.
pub(crate) fn queue_fire(scope: &mut v8::PinScope<'_, '_>, id: NodeId, targets: &[v8::Local<'_, v8::Value>], ty: &str) {
    let Some(ty) = v8::String::new(scope, ty) else { return };
    let mut items: Vec<v8::Local<v8::Value>> = vec![ty.into()];
    items.extend(targets.iter().map(|&target| v8::Local::new(scope, target)));
    let fired = v8::Array::new_with_elements(scope, &items).into();
    queue_with(scope, id, Task::Fire, fired, 0.0);
}
fn queue_with(scope: &mut v8::PinScope<'_, '_>, id: NodeId, task: Task, extra: v8::Local<'_, v8::Value>, delay: f64) -> Option<i64> {
    let load = crate::dom::dom(scope).arena.media(id).load;
    let el = crate::dom::node_value(scope, Some(id));
    let items = [el, v8::Integer::new_from_unsigned(scope, load).into(), v8::Integer::new_from_unsigned(scope, task as u32).into(), extra];
    let data = v8::Array::new_with_elements(scope, &items);
    let step = v8::Function::builder(run_task).data(data.into()).build(scope)?;
    crate::timers::queue_task_in(scope, step, delay)
}
// …and the document's load asked about again, a media element delaying it no more (bridge.entry.js
// `realmHooks.loadBlockerSettled`).
fn load_settled(scope: &mut v8::PinScope<'_, '_>) {
    crate::dom::call_host_step(scope, "loadBlockerSettled", &[]);
}
impl RealmArena {
    // Whether a media element of realm `cid`'s delays its document's load (its delaying-the-load-event flag).
    pub(crate) fn media_delays_load(&self, cid: i32) -> bool {
        self.media.iter().any(|(&id, m)| m.delaying && self.get(id).is_some_and(|n| n.realm == cid))
    }
    // …and when, on the clock, the earliest of those has work due: its fetch's landing, else now (its tasks queued now).
    pub(crate) fn media_load_due(&self, cid: i32) -> Option<f64> {
        let (clock, now) = (self.event_loop.clock, self.event_loop.now());
        let delaying = self.media.iter().filter(|&(&id, m)| m.delaying && self.get(id).is_some_and(|n| n.realm == cid));
        delaying.map(|(_, m)| if m.due > clock { m.due } else { now }).reduce(f64::min)
    }
}
fn run_task(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(data) = v8::Local::<v8::Array>::try_from(args.data()) else { return };
    let task = [0, 1, 2, 3].map(|i| data.get_index(scope, i).unwrap_or_else(|| v8::undefined(scope).into()));
    let Some(id) = element(scope, task[0]) else { return };
    resizing(scope, id, |scope| run_task_steps(scope, id, task));
}
// …its element `id`, and the task's `[element, load, task, extra]` as queued.
fn run_task_steps(scope: &mut v8::PinScope<'_, '_>, id: NodeId, [el, load, task, extra]: [v8::Local<'_, v8::Value>; 4]) {
    let (load, task) = (load.uint32_value(scope).unwrap_or(0), task.uint32_value(scope).unwrap_or(u32::MAX));
    let tasks = [Task::Events, Task::Fetched, Task::Metadata, Task::Data, Task::Failed, Task::SourceError, Task::Loop, Task::Play, Task::Left, Task::Enough, Task::Fire];
    let Some(task) = tasks.into_iter().find(|&t| t as u32 == task) else { return };
    let current = |scope: &mut v8::PinScope<'_, '_>| is_current(&crate::dom::dom(scope).arena, id, load);
    if !current(scope) {
        return;
    }
    let events: Vec<String> = match task {
        Task::Events => {
            let Ok(names) = v8::Local::<v8::Array>::try_from(extra) else { return };
            (0..names.length()).filter_map(|i| names.get_index(scope, i)).map(|n| n.to_rust_string_lossy(scope)).collect()
        }
        Task::SourceError => return fire(scope, extra, "error"),
        Task::Failed => {
            replaying(scope, id, |scope| failure_steps(&mut crate::dom::dom(scope).arena, id));
            fire(scope, el, "error");
            settle_play(scope, el, NOT_SUPPORTED);
            return load_settled(scope);
        }
        Task::Fetched => {
            fire(scope, el, "progress");
            if !current(scope) {
                return;
            }
            crate::dom::dom(scope).arena.media_mut(id).network = NETWORK_IDLE;
            fire(scope, el, "suspend");
            if current(scope) {
                queue_task(scope, id, Task::Metadata, None);
            }
            return;
        }
        Task::Play => return play_on(scope, id),
        Task::Fire => {
            let Ok(fired) = v8::Local::<v8::Array>::try_from(extra) else { return };
            let Some(ty) = fired.get_index(scope, 0).map(|ty| ty.to_rust_string_lossy(scope)) else { return };
            for i in 1..fired.length() {
                if let Some(target) = fired.get_index(scope, i) {
                    fire(scope, target, &ty);
                }
            }
            return;
        }
        Task::Left => {
            // (…put into another document at once, it plays on where that one is fully active: Firefox and the text)
            let paused = !crate::dom::dom(scope).arena.is_connected(id);
            replaying(scope, id, |scope| if paused { pause(scope, id) });
            return;
        }
        Task::Loop => loop_steps(&mut crate::dom::dom(scope).arena, id).iter().map(|e| (*e).to_owned()).collect(),
        Task::Metadata => metadata_steps(&mut crate::dom::dom(scope).arena, id).iter().map(|e| (*e).to_owned()).collect(),
        Task::Data => data_steps(&mut crate::dom::dom(scope).arena, id).iter().map(|e| (*e).to_owned()).collect(),
        Task::Enough => enough_steps(&mut crate::dom::dom(scope).arena, id).iter().map(|e| (*e).to_owned()).collect(),
    };
    if matches!(task, Task::Loop | Task::Data | Task::Enough) {
        replaying(scope, id, |_| ());
    }
    for (i, ty) in events.iter().enumerate() {
        if !current(scope) {
            return;
        }
        match ty.as_str() {
            RESOLVE => settle_play(scope, el, PLAYED),
            ABORT_PLAY => settle_play(scope, el, ABORTED),
            SEEK_STABLE => {
                let m = crate::dom::dom(scope).arena.media_mut(id);
                m.seeks = m.seeks.saturating_sub(1);
                if m.seeks > 0 || marched(scope, id, false, &events[i + 1..]) {
                    break;
                }
            }
            STARTED => {
                if marched(scope, id, true, &events[i + 1..]) {
                    break;
                }
            }
            _ => fire(scope, el, ty),
        }
    }
    if task == Task::Metadata && current(scope) {
        queue_task(scope, id, Task::Data, None);
    }
    if task == Task::Data {
        load_settled(scope);
    }
}
// The cues of the element `id` brought up to where it is, by playing or not (text_tracks.rs `march`): where that owes any
// event, `rest`, the events behind it, are queued after them.
fn marched(scope: &mut v8::PinScope<'_, '_>, id: NodeId, played: bool, rest: &[String]) -> bool {
    let now = crate::dom::dom(scope).arena.media_up_to_date(id).current_time;
    let owed = crate::text_tracks::march(scope, id, now, played);
    if owed {
        let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
        queue_events(scope, id, &rest);
    }
    owed
}
// What an event list may hold beside events: its pending play promises resolved ("notify about playing"), or rejected
// with an AbortError (paused first); and a seek's stable state (HTML "seek" steps 14-15), `seeking` false after the last
// seek under way — an earlier one, aborted by a later one, ending there — and its cues brought up to the new position; and
// the same of an element `autoplay` starts.
const RESOLVE: &str = "!resolve";
const ABORT_PLAY: &str = "!abort";
const SEEK_STABLE: &str = "!stable";
const STARTED: &str = "!started";
// …and a seek's: its `seeking`, then — past its stable state — `timeupdate` and `seeked` (steps 11, 14-18), each in the
// task that queues the seek's events, the media data there as it is asked (nothing streams).
const SEEK: [&str; 4] = ["seeking", SEEK_STABLE, "timeupdate", "seeked"];
// …settled by the bindings (media.js `settlePlayPromises`): `PLAYED` resolved, else rejected — `ABORTED` with an
// AbortError, `NOT_SUPPORTED` with a NotSupportedError.
const ABORTED: u32 = 3;
fn settle_play(scope: &mut v8::PinScope<'_, '_>, el: v8::Local<'_, v8::Value>, how: u32) {
    let how = v8::Integer::new_from_unsigned(scope, how).into();
    crate::dom::call_host_step(scope, "settlePlayPromises", &[el, how]);
}
// (…an Event of no interface more, that does not bubble)
pub(crate) fn fire(scope: &mut v8::PinScope<'_, '_>, target: v8::Local<'_, v8::Value>, ty: &str) {
    let Some(ty) = v8::String::new(scope, ty) else { return };
    let no = v8::Boolean::new(scope, false).into();
    crate::dom::call_host_step(scope, "fireSimpleEvent", &[target, ty.into(), no]);
}

// What a media element's resource came to: a video's decoded (its size, duration, CORS-cross-origin taint and first
// frame), an audio's usable (not decoded: its duration its container's, `audio::duration`).
#[derive(Clone)]
pub(crate) enum MediaResource {
    Video { width: f64, height: f64, duration: f64, tainted: bool, frame: Option<crate::image_requests::Pixels> },
    Audio { duration: f64 },
}
// The dedicated media source failure steps: the error MEDIA_ERR_SRC_NOT_SUPPORTED (a failure counted, its MediaError a
// new one), the network state NO_SOURCE, no media data — no duration, no frame, no taint.
fn failure_steps(arena: &mut RealmArena, id: NodeId) {
    arena.video_frames.remove(&id);
    arena.media_arrived.remove(&id);
    let m = arena.media_mut(id);
    m.duration = f64::NAN;
    m.ready = HAVE_NOTHING;
    m.tainted = false;
    m.error = MEDIA_ERR_SRC_NOT_SUPPORTED;
    m.failures += 1;
    m.network = NETWORK_NO_SOURCE;
    m.delaying = false;
}
// A looping element's playback at the end of the resource (`reached_end`): the seek to its start — `seeking`, `timeupdate`,
// `seeked` — where it still plays there with its `loop` attribute, its position read at the end until this task, as a
// seek's new one is (Firefox; Chrome reads 0 from the first). Its playback goes on from the start: no `pause`, no
// `ended`. Its playback reaches the end as this task runs, where a browser's asynchronous seek gets there: one whose
// `loop` was removed since ends there as an element with none does — `timeupdate`, `pause`, its play promises rejected,
// `ended` — and one paused since stays.
fn loop_steps(arena: &mut RealmArena, id: NodeId) -> Vec<&'static str> {
    let looping = looping(arena, id);
    let m = arena.media_mut(id);
    if !m.at_end() {
        return Vec::new();
    }
    if !looping {
        return if std::mem::take(&mut m.playing) { vec!["timeupdate", "pause", ABORT_PLAY, "ended"] } else { Vec::new() };
    }
    if !m.playing {
        return Vec::new();
    }
    m.current_time = 0.0;
    m.seek();
    SEEK.to_vec()
}
// The resource's metadata (§4.8.11.5 "media data processing", §4.8.11.7): its duration — a video's decoded, an audio's
// its container's — a video's size and taint, HAVE_METADATA, and the seek to the default
// playback start position: the events it owes — a `durationchange` where the duration changed and a video's `resize`
// where it has a size (before `loadedmetadata`, as Chrome and Firefox fire them, `m1`), `loadedmetadata`, then the seek's
// `seeking`, `timeupdate`, `seeked`.
fn metadata_steps(arena: &mut RealmArena, id: NodeId) -> Vec<&'static str> {
    let Some(resource) = arena.media_arrived.get(&id).cloned() else { return Vec::new() };
    let m = arena.media_mut(id);
    let had = m.duration;
    let (duration, sized) = match resource {
        MediaResource::Video { width, height, duration, tainted, .. } => {
            m.video_size = [width as u32, height as u32];
            m.tainted = tainted;
            (duration, width > 0.0 && height > 0.0)
        }
        MediaResource::Audio { duration } => (duration, false),
    };
    m.duration = duration;
    m.ready = HAVE_METADATA;
    let start = std::mem::take(&mut m.default_start);
    let seeked = start > 0.0;
    if seeked {
        m.current_time = if duration.is_finite() { start.min(duration) } else { start };
        m.seek();
    }
    let mut events = Vec::new();
    if !same_number(had, duration) {
        events.push("durationchange");
    }
    if sized {
        events.push("resize");
    }
    events.push("loadedmetadata");
    if seeked {
        events.extend(SEEK);
    }
    events
}
// …and its data: a video's first frame what a canvas draws, `loadeddata`, the element delaying its document's load no
// more (after `loadeddata`, as HTML has it) — and all of it there (`enough_steps`: nothing streams), but for one whose text
// tracks load still, which has its current data alone until they have (`cues_changed`).
fn data_steps(arena: &mut RealmArena, id: NodeId) -> Vec<&'static str> {
    let Some(resource) = arena.media_arrived.remove(&id) else { return Vec::new() };
    let m = arena.media_mut(id);
    m.ready = HAVE_CURRENT_DATA;
    m.delaying = false;
    if let MediaResource::Video { frame: Some(frame), .. } = resource {
        arena.video_frames.insert(id, frame);
    }
    let mut events = vec!["loadeddata"];
    if arena.text_tracks_ready(id) {
        events.extend(enough_steps(arena, id));
    }
    events
}
// …HAVE_ENOUGH_DATA: the events it owes, `canplay`, then — not paused — `playing`, or where `autoplay` has it play, `play`
// and `playing` — and `canplaythrough`.
fn enough_steps(arena: &mut RealmArena, id: NodeId) -> Vec<&'static str> {
    if arena.media(id).ready != HAVE_CURRENT_DATA {
        return Vec::new();
    }
    let autoplay = arena.get(id).is_some_and(|n| n.plain_attr("autoplay").is_some()) && allowed_to_play(arena, id);
    let m = arena.media_mut(id);
    m.ready = HAVE_ENOUGH_DATA;
    let mut events = vec!["canplay"];
    if m.playing {
        events.extend(["playing", RESOLVE]);
    } else if autoplay {
        m.playing = true;
        if std::mem::take(&mut m.show_poster) {
            events.push(STARTED);
        }
        events.extend(["play", "playing", RESOLVE]);
    }
    events.push("canplaythrough");
    events
}

// …two numbers the same, NaN the same as NaN.
fn same_number(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

#[cfg(test)]
mod tests {
    use super::can_play_type;

    #[test]
    fn types_answer_as_the_table_says() {
        assert_eq!(can_play_type("video/mp4"), "maybe");
        assert_eq!(can_play_type(r#"video/mp4; codecs="avc1.42E01E, mp4a.40.2""#), "probably");
        assert_eq!(can_play_type("video/webm; codecs=vp8.0"), "probably");
        assert_eq!(can_play_type(r#"video/webm; codecs="vp8, theora""#), "");
        assert_eq!(can_play_type(r#"video/mp4; codecs="""#), "maybe");
        assert_eq!(can_play_type(r#"video/mp4; codecs="avc1,""#), "");
        assert_eq!(can_play_type("AUDIO/MPEG"), "probably");
        assert_eq!(can_play_type("audio/aac; codecs=mp4a"), "");
        assert_eq!(can_play_type("video/ogg"), "");
        assert_eq!(can_play_type("video"), "");
        // (…a quoted list whole, its `;` no parameter's end)
        assert_eq!(can_play_type(r#"video/mp4; codecs="avc1; mp4a""#), "");
        assert_eq!(can_play_type(r#"video/mp4; foo="a;codecs=xx"; codecs=avc1"#), "probably");
    }
}
