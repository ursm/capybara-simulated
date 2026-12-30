// An image element's image requests (HTML §4.8.4.3 "images processing model") — an `<img>`'s, an SVG `<image>`'s, an
// `<input type=image>`'s, a `<video>`'s for its poster frame — and "update the image data", the engine's: its current request
// and its pending one, each its current URL, its state (unavailable, completely available or broken: nothing here is partially
// available, a resource being decoded whole as it lands) and its image data — the decoded image's size, whether it taints a
// canvas it is drawn into, the EXIF turn the decode applied, its natural size and its bitmap, which a canvas draws and the
// painter paints — and the pixel density of its source; which instance of the algorithm was begun last, which alone takes effect
// at the stable state it awaits; the document's list of available images, which a source in it takes at once; the requests lazy
// loading puts off until they near the viewport; and the element task each response lands in — as far after its fetch as its
// server took — which delays its document's load (a load gate: bridge.entry.js `loadGateTask`), fires its `load` or `error` and
// settles the `decode()`s waiting on it (native-query-shadow.js `settleImageDecodes`). The request itself — a preload's, a
// controlling service worker's, the network's — is subresource_obtain.rs `obtain_image`'s. Kept per element in the arena
// (`RealmArena::images`), from its first update.

use std::sync::Arc;

use crate::dom::{NaturalSize, NodeId, RealmArena};
use crate::intersection::{Margin, NO_MARGIN};
use crate::subresource_obtain::Start;
use crate::svg_image::Vector;

// A request's state: nothing obtained yet (a fetch under way, or none made), the image whole, or no image.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Unavailable,
    Complete,
    Broken,
}

// An image request (HTML): its number — what a response for it, and its task, find it by — its current URL ('' for none),
// the pixel density of its source (a `2x` candidate's 2: what its natural size is divided by), its state, its image data,
// the CORS mode the list of available images keeps that data under with its URL once it is complete (none for a `blob:`
// URL's, whose bytes are its store's), and what its response came to, held for the task that applies it.
#[derive(Clone)]
struct Request {
    id: u32,
    url: String,
    // The realm whose document it was made in, and its CORS mode: one still to come is made again where its element is in
    // another document since, or its `crossorigin` in another state (`ImageRequest::again`).
    asked: (i32, Mode),
    density: f64,
    state: State,
    data: Option<Data>,
    key: Option<Mode>,
    landed: Option<Landed>,
    // Whether lazy loading put it off: its document's load waits for nothing of it (HTML; Chrome 159 and Firefox 162).
    lazy: bool,
    // Whether it has come to no image with nothing fetched — a policy blocks it, its scheme is none that fetches, its `blob:`
    // URL is gone: `complete` as it is made, ahead of its `error`'s task (Chrome 159 and Firefox 162, 2026-12-28).
    refused: bool,
    // Whether it is of a source a change of the environment selected (`react`), which fires no `error`.
    reacting: bool,
    // The load gate its response's task is (its realm, its number), which an abort of it lets go of (`drop_gates`).
    gate: Option<(i32, u32)>,
}
// A host fetch's entry to file as its response's task runs, and the steps it is filed by.
struct Filing {
    host: v8::Global<v8::Function>,
    entry: Entry,
}
enum Entry {
    // …an element's (subresource_obtain.rs `file_image`): the record the host answered with, its URL and its start on the
    // page's clock.
    Element { record: Option<v8::Global<v8::Object>>, src: String, start: Start },
    // …one CSS names': the one its response makes, and a network error's where it is aborted first.
    Named([v8::Global<v8::Value>; 2]),
}

impl Request {
    fn new(id: u32, url: String, density: f64) -> Request {
        Request { id, url, asked: (0, NO_CORS), density, state: State::Unavailable, data: None, key: None, landed: None, lazy: false, refused: false, reacting: false, gate: None }
    }
}

// What a response came to: an image — whose data may have no pixels: no area, or data corrupt past the header that gave
// its size; the request SUCCEEDED — or none.
#[derive(Clone)]
enum Landed {
    Image(Data),
    Broken,
}

// An image's data: its decoded size, the EXIF turn the decode applied, whether it taints a canvas it is drawn into, its
// natural size, until when the HTTP cache keeps its response fresh (seconds since the epoch, 0 for one it doesn't), and its
// decoded pixels — none for one with no pixels, nor for an SVG image until a canvas reads them (`source_pixels`), which is
// drawn from its document.
#[derive(Clone)]
pub(crate) struct Data {
    size: [u32; 2],
    orientation: u8,
    tainted: bool,
    natural: Option<NaturalSize>,
    fresh_until: f64,
    bitmap: Option<Bitmap>,
    vector: Option<Arc<Vector>>,
}
impl Data {
    fn has_pixels(&self) -> bool {
        self.bitmap.is_some() || self.vector.is_some()
    }
    // How much it takes, in bytes: its pixels, or an SVG image's source.
    fn weight(&self) -> usize {
        match (&self.bitmap, &self.vector) {
            (None, Some(vector)) => vector.source.len(),
            _ => self.size[0] as usize * self.size[1] as usize * 4,
        }
    }
    // …an SVG image's as its URL has it shown (svg_view.rs).
    fn viewed(self, url: &str) -> Data {
        let Some(vector) = self.vector.as_ref().and_then(|vector| vector.viewed(url)) else { return self };
        let (width, height) = vector.natural.concrete();
        Data { size: [width.round() as u32, height.round() as u32], natural: Some(vector.natural), vector: Some(vector), ..self }
    }
    // It decoded, its pixels copied out.
    fn bitmap(&self, scope: &mut v8::PinScope<'_, '_>) -> crate::image_decode::Bitmap {
        let [width, height] = self.size;
        let mut bytes = |pixels: &Pixels| {
            let view = pixels.view(scope);
            crate::blob_data::bytes_arg(scope, view).unwrap_or_default()
        };
        let rgba = self.bitmap.as_ref().map_or_else(Vec::new, |b| bytes(&b.srgb));
        crate::image_decode::Bitmap {
            rgba,
            display_p3: self.bitmap.as_ref().is_some_and(|b| b.display_p3),
            orientation: self.orientation,
            natural: self.natural.unwrap_or_else(|| NaturalSize::sized(f64::from(width), f64::from(height))),
            vector: self.vector.clone(),
            ..crate::image_decode::Bitmap::undrawable(width, height)
        }
    }
}

// A decoded image's pixels: its RGBA bytes in sRGB — and, for a wide-gamut source (Adobe RGB, CMYK), in Display P3 as
// well, which a P3 canvas draws — and the colour space drawImage converts it from.
#[derive(Clone)]
struct Bitmap {
    srgb: Pixels,
    p3: Option<Pixels>,
    display_p3: bool,
}
// …each the byte view it was given (the host's transfer, a decode's), held: the same array handed to every draw, never
// copied for one, and counted by the collector as any array is. (…and a video's decoded frame: media.rs)
#[derive(Clone)]
pub(crate) struct Pixels(v8::Global<v8::Object>);

impl Pixels {
    pub(crate) fn of(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<Pixels> {
        let view = v8::Local::<v8::ArrayBufferView>::try_from(value).ok()?;
        Some(Pixels(v8::Global::new(scope, v8::Local::<v8::Object>::from(view))))
    }
    pub(crate) fn view<'s>(&self, scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
        v8::Local::new(scope, &self.0).into()
    }
}

// …kept for a document to come: the memory of the view, held by no object of the page's that made it, which would keep all of
// that page.
#[derive(Clone)]
struct Held {
    store: v8::SharedRef<v8::BackingStore>,
    start: usize,
    len: usize,
}
impl Held {
    fn of(scope: &mut v8::PinScope<'_, '_>, pixels: &Pixels) -> Option<Held> {
        let view = v8::Local::<v8::ArrayBufferView>::try_from(pixels.view(scope)).ok()?;
        Some(Held { store: view.get_backing_store()?, start: view.byte_offset(), len: view.byte_length() })
    }
    fn pixels(&self, scope: &mut v8::PinScope<'_, '_>) -> Option<Pixels> {
        let buffer = v8::ArrayBuffer::with_backing_store(scope, &self.store);
        let view = v8::Uint8ClampedArray::new(scope, buffer, self.start, self.len)?;
        Pixels::of(scope, view.into())
    }
}

// An image element's requests: its current one, its pending one, the last instance of "update the image data" begun and
// the last whose stable state came, the number of the last request made, and whether it has loaded lazily — a load put
// off resumed, or a source taken from the list of available images — and so none later is put off, until it has no source
// (Chrome 159 and Firefox 162, where HTML puts off each; Firefox loads one that had none at once too, HTML's text kept
// there) — and whether the update awaiting its stable state asks again for what is coming (`outdates`).
#[derive(Clone)]
pub(crate) struct ImageRequest {
    current: Request,
    pending: Option<Request>,
    update: u32,
    stable: u32,
    made: u32,
    resumed: bool,
    again: bool,
}

impl Default for ImageRequest {
    fn default() -> ImageRequest {
        ImageRequest { current: Request::new(0, String::new(), 1.0), pending: None, update: 0, stable: 0, made: 0, resumed: false, again: false }
    }
}

impl ImageRequest {
    // The request numbered `id`, the current one or the pending one — none where it is neither any more (aborted).
    fn request_mut(&mut self, id: u32) -> Option<&mut Request> {
        if self.current.id == id {
            return Some(&mut self.current);
        }
        self.pending.as_mut().filter(|p| p.id == id)
    }
    fn request(&self, id: u32) -> Option<&Request> {
        [Some(&self.current), self.pending.as_ref()].into_iter().flatten().find(|r| r.id == id)
    }
    fn live(&self, id: u32) -> bool {
        self.request(id).is_some()
    }
    // Whether an update of its data is under way: a request pending, or an instance awaiting its stable state.
    fn updating(&self) -> bool {
        self.pending.is_some() || self.stable != self.update
    }
    // Whether a request of its still to come was made for another document than realm `now.0`'s, or under another CORS mode
    // than `now.1`: its element adopted since, or its `crossorigin` changed — which asks for the source again, though it is
    // the one coming and the state changes back before the stable state (Chrome 159 and Firefox 162, HTML making none for a
    // pending request of the same URL).
    fn outdates(&self, now: (i32, Mode)) -> bool {
        let coming = |r: &Request| r.state == State::Unavailable && !r.url.is_empty() && r.asked != now;
        coming(&self.current) || self.pending.as_ref().is_some_and(coming)
    }
    // A new request for `url` at `density`.
    fn make(&mut self, url: String, density: f64) -> Request {
        self.made += 1;
        Request::new(self.made, url, density)
    }
}

// The list of available images (HTML §4.8.4.3.2) of each realm's document, keyed by the URL and the CORS mode — and, a
// CORS one, the document's origin, which is the realm's: the image data of each request that completed, which a later
// "update the image data" for that key takes at once, whatever its response's caching said ("ignore higher-layer
// caching": Chrome reads a `no-store` image's size at once the second time, csim-bench img13 `i2`). The user agent may
// drop an entry at any time: past `AVAILABLE_IMAGES_BYTES` of decoded pixels, every one goes.
// (…by realm and mode, then URL: a lookup by a `str`, never a copy of a `data:` URL that may be megabytes)
pub(crate) type Mode = u8;
pub(crate) const NO_CORS: Mode = 0;
pub(crate) const ANONYMOUS: Mode = 1;
const USE_CREDENTIALS: Mode = 2;
#[derive(Default)]
pub(crate) struct AvailableImages {
    lists: std::collections::HashMap<(i32, Mode), std::collections::HashMap<String, Data>>,
    bytes: usize,
    shared: SharedImages,
}
const AVAILABLE_IMAGES_BYTES: usize = 256 << 20;

// The images of every document the session has had since its last reset that another of its origin takes at once, as HTML lets
// a user agent copy them from one's list to another's ("e.g. when the Document is created"): those whose response the HTTP cache keeps
// fresh, an element's and CSS's alike, by their document's origin and their CORS mode, then their URL. `complete`, with a
// size, as the next page's script or parser makes an `<img>` of one: Chrome 159 and Firefox 162 (2026-12-28), neither for what a
// `fetch()` brought, nor for one the cache is to revalidate. Every one let go of past `SHARED_IMAGES_BYTES`, and one
// that takes more by itself not kept.
#[derive(Default)]
struct SharedImages {
    images: std::collections::HashMap<(String, Mode), std::collections::HashMap<String, Shared>>,
    bytes: usize,
}
const SHARED_IMAGES_BYTES: usize = 64 << 20;
// …one of them: an element's, its data, the pixels apart — or CSS's, which nothing may have decoded: its bytes, whether they taint a canvas,
// and until when they are fresh.
enum Shared {
    Obtained { data: Data, pixels: Option<(Held, Option<Held>, bool)> },
    Encoded { bytes: Vec<u8>, tainted: bool, fresh_until: f64 },
}
impl Shared {
    fn obtained(scope: &mut v8::PinScope<'_, '_>, data: &Data) -> Shared {
        let pixels = data.bitmap.as_ref().and_then(|b| Some((Held::of(scope, &b.srgb)?, b.p3.as_ref().and_then(|p| Held::of(scope, p)), b.display_p3)));
        Shared::Obtained { data: Data { bitmap: None, ..data.clone() }, pixels }
    }
    fn fresh_until(&self) -> f64 {
        match self {
            Shared::Obtained { data, .. } => data.fresh_until,
            Shared::Encoded { fresh_until, .. } => *fresh_until,
        }
    }
    fn weight(&self) -> usize {
        match self {
            Shared::Obtained { data, .. } => data.weight(),
            Shared::Encoded { bytes, .. } => bytes.len(),
        }
    }
}
impl SharedImages {
    fn add(&mut self, origin: String, mode: Mode, url: String, image: Shared) {
        let weight = image.weight();
        if weight > SHARED_IMAGES_BYTES {
            return;
        }
        if self.bytes + weight > SHARED_IMAGES_BYTES {
            self.images.clear();
            self.bytes = 0;
        }
        self.bytes += weight;
        if let Some(old) = self.images.entry((origin, mode)).or_default().insert(url, image) {
            self.bytes -= old.weight();
        }
    }
    fn get(&self, origin: String, mode: Mode, url: &str) -> Option<&Shared> {
        self.images.get(&(origin, mode))?.get(url).filter(|image| image.fresh_until() > crate::http_cache::now())
    }
}

impl AvailableImages {
    fn get(&self, realm: i32, mode: Mode, url: &str) -> Option<&Data> {
        self.lists.get(&(realm, mode))?.get(url)
    }
    fn add(&mut self, realm: i32, mode: Mode, url: String, data: Data) {
        let size = data.weight();
        if self.bytes + size > AVAILABLE_IMAGES_BYTES {
            self.lists.clear();
            self.bytes = 0;
        }
        self.bytes += size;
        if let Some(old) = self.lists.entry((realm, mode)).or_default().insert(url, data) {
            self.bytes -= old.weight();
        }
    }
    fn forget_realm(&mut self, realm: i32) {
        self.lists.retain(|&(r, _), _| r != realm);
        self.bytes = self.lists.values().flat_map(|l| l.values()).map(Data::weight).sum();
    }
}

// An image coming: what is being obtained — a service worker asked for it, the host fetching it, or its response's task
// still to run — for the requests `loads`, the elements' of realm `realm`'s document that asked for its URL under the same
// CORS mode meanwhile (`join`): many images of one URL are one request, whatever its response's caching says and their own
// referrer policies, and one Resource Timing entry (Chrome 159 and Firefox 162, 2026-12-28). Its URL none where no other
// joins it: one that comes from no network. `landed` what it came to, and when its task is due on the event loop's clock.
// `filing` the entry its host fetch files then, as the first of those tasks runs.
struct Coming {
    realm: i32,
    mode: Mode,
    url: Option<String>,
    loads: Vec<Load>,
    landed: Option<(Landed, f64)>,
    filing: Option<Filing>,
    // …and whether an image CSS names is this one too, which keeps it coming with no image element waiting for it any more
    // (Chrome 159 and Firefox 162: one request, the element's entry, 2026-12-28).
    css: bool,
    // …the load gate its landing for CSS alone is the task of (`queue_css_landing`).
    gate: Option<u32>,
}
// A request of an element's: the element, held (one whose image is coming is kept from being collected), and its number.
struct Load {
    node: NodeId,
    _held: v8::Global<v8::Value>,
    id: u32,
}
impl Load {
    fn new(scope: &mut v8::PinScope<'_, '_>, node: NodeId, id: u32) -> Load {
        let element = crate::dom::node_value(scope, Some(node));
        Load { node, _held: v8::Global::new(scope, element), id }
    }
}
// Every image coming, by number, and the one another request for a URL joins.
#[derive(Default)]
pub(crate) struct ComingImages {
    made: u32,
    all: rustc_hash::FxHashMap<u32, Coming>,
    by_url: std::collections::HashMap<(i32, Mode), std::collections::HashMap<String, u32>>,
}
impl ComingImages {
    fn at(&self, realm: i32, mode: Mode, url: &str) -> Option<u32> {
        self.by_url.get(&(realm, mode))?.get(url).copied()
    }
    // …where it has landed, its tasks still to run.
    fn landed_at(&self, realm: i32, mode: Mode, url: &str) -> Option<u32> {
        self.at(realm, mode, url).filter(|id| self.all.get(id).is_some_and(|c| c.landed.is_some()))
    }
    fn add(&mut self, coming: Coming) -> u32 {
        self.made += 1;
        if let Some(url) = &coming.url {
            self.by_url.entry((coming.realm, coming.mode)).or_default().insert(url.clone(), self.made);
        }
        self.all.insert(self.made, coming);
        self.made
    }
    // …the one numbered `id` coming no more, handed back.
    fn remove(&mut self, id: u32) -> Option<Coming> {
        let coming = self.all.remove(&id)?;
        // (…unless one begun since, none waiting for this one any more, took its place)
        if let (Some(url), Some(images)) = (&coming.url, self.by_url.get_mut(&(coming.realm, coming.mode))) {
            if images.get(url) == Some(&id) {
                images.remove(url);
            }
        }
        Some(coming)
    }
    fn forget_realm(&mut self, realm: i32) {
        self.all.retain(|_, c| c.realm != realm);
        self.by_url.retain(|&(r, _), _| r != realm);
    }
}

// An image's fetch the host makes on a thread of its own (subresource_obtain.rs `image_from_network`): the realm that
// began it — whose document's load it delays, and which takes its result — the image coming it obtains (`Coming`), its URL
// and when it began on the page's clock (its Resource Timing entry's start), until the host hands the result back
// (`imageFetchLand`).
pub(crate) struct HostFetch {
    realm: i32,
    coming: u32,
    src: String,
    start: Start,
}

impl RealmArena {
    // What an image element's current request says of it as an image source (canvas_image.rs): whether it is broken,
    // its size, whether it is tainted and whether it has decoded pixels — none while an update of its data is under way
    // (a new request pending, or awaiting the stable state that makes it): not fully decodable, drawn as nothing (WPT
    // 2d.drawImage.incomplete.reload / .removedsrc / .emptysrc, 2d.pattern.image.incomplete.*).
    pub(crate) fn image_source_facts(&self, id: NodeId) -> (bool, [u32; 2], bool, bool) {
        self.image(id).filter(|r| !r.updating()).map_or((false, [0, 0], false, false), |r| {
            let data = r.current.data.as_ref();
            (r.current.state == State::Broken, data.map_or([0, 0], |d| d.size), data.is_some_and(|d| d.tainted), data.is_some_and(Data::has_pixels))
        })
    }
    // Whether a canvas is tainted by what is drawn through the `<feImage>` `id`: one that references another origin's
    // resource, whatever its `crossorigin` says and whatever came of its fetch (Chrome and Firefox: Filter Effects 1 §15.1 has
    // one fetched without CORS alone).
    pub(crate) fn fe_image_taints(&self, id: NodeId) -> bool {
        self.image(id).is_some_and(|r| {
            let elsewhere = ada_url::Url::parse(&r.current.url, None).is_ok_and(|url| url.protocol().starts_with("http") && url.origin() != self.location.origin());
            elsewhere || r.current.data.as_ref().is_some_and(|data| data.tainted)
        })
    }
    // The document of the SVG image an image element shows, as `image_source_facts` finds it.
    pub(crate) fn image_vector(&self, id: NodeId) -> Option<Arc<Vector>> {
        self.image(id).filter(|r| !r.updating())?.current.data.as_ref()?.vector.clone()
    }
    // Whether `id` shows an image: an `<object>` or an `<embed>` whose resource is one (`show_plugin_image`).
    pub(crate) fn shows_image(&self, id: NodeId) -> bool {
        self.image(id).is_some_and(|r| r.current.data.is_some())
    }
    fn image(&self, id: NodeId) -> Option<&ImageRequest> {
        self.images.get(&id)
    }
    fn image_mut(&mut self, id: NodeId) -> &mut ImageRequest {
        self.images.entry(id).or_default()
    }
    // Whether `id`'s image is coming: its current request made for a URL, nothing obtained yet, or one to be made at the
    // stable state an update awaits — what keeps a sized `<img>` replaced while it loads (walk.rs `fallback_text`).
    pub(crate) fn image_pending(&self, id: NodeId) -> bool {
        self.image(id).is_some_and(|r| {
            r.current.state == State::Unavailable && (!r.current.url.is_empty() || r.stable != r.update)
        })
    }
    // …the pixel density its current request's source has (1 for none, or for a `0x` one, as in Firefox 162; infinite, of a source size of 0).
    pub(crate) fn image_density(&self, id: NodeId) -> f64 {
        self.image(id).map(|r| r.current.density).filter(|&d| d > 0.0).unwrap_or(1.0)
    }
    // …one CSS names, its bytes as they came.
    pub(crate) fn css_image_shared(&mut self, realm: i32, (mode, tainted): (Mode, bool), url: &str, bytes: &[u8], fresh_until: f64) {
        if fresh_until > 0.0 {
            self.share_image(realm, mode, url.to_owned(), Shared::Encoded { bytes: bytes.to_vec(), tainted, fresh_until });
        }
    }
    fn share_image(&mut self, realm: i32, mode: Mode, url: String, image: Shared) {
        if let Some(origin) = self.sharing_origin(realm) {
            self.available_images.shared.add(origin, mode, url, image);
        }
    }
    // The origin realm `realm`'s document shares its images by: none for an opaque one, no document's that comes after.
    fn sharing_origin(&self, realm: i32) -> Option<String> {
        self.realm_state(realm)?.location.known_origin_key().filter(|key| !crate::realm_location::is_opaque_origin_key(key)).map(str::to_owned)
    }
    // …those let go of, the session reset.
    pub(crate) fn forget_shared_images(&mut self) {
        self.available_images.shared = SharedImages::default();
    }
    // …realm `realm`'s fetches and list of available images forgotten with its nodes: a node id a later page reuses is no
    // image of theirs, and its realm's document delays nothing any more.
    pub(crate) fn forget_image_fetches_of(&mut self, realm: i32) {
        self.image_fetches.retain(|_, f| f.realm != realm);
        self.available_images.forget_realm(realm);
        self.coming_images.forget_realm(realm);
    }
    // Whether realm `realm`'s images delay its document's load event (HTML: an image's fetch in progress does): a live
    // request the host is fetching on a thread of its own, but one lazy loading put off — or an image CSS names. (…its
    // response's task, once it has one, is a load gate)
    pub(crate) fn images_delay_load(&self, realm: i32) -> bool {
        let eager = |&(node, load): &(NodeId, u32)| self.image(node).and_then(|r| r.request(load)).is_some_and(|r| !r.lazy);
        let named = |coming: u32| self.coming_images.all.get(&coming).is_some_and(|c| c.css);
        self.image_fetches.values().any(|f| f.realm == realm && (named(f.coming) || self.waiting_for(f.coming).any(|l| eager(&l))))
    }
    // The requests the image coming numbered `coming` is for still: of an element there is, aborted by no later one.
    fn waiting_for(&self, coming: u32) -> impl Iterator<Item = (NodeId, u32)> + '_ {
        let loads = self.coming_images.all.get(&coming).map_or(&[][..], |c| &c.loads);
        loads.iter().map(|l| (l.node, l.id)).filter(|&(node, load)| self.get(node).is_some() && self.image_request_live(node, load))
    }
    // …and whether anything waits for it still: such a request, or an image CSS names.
    pub(crate) fn image_awaited(&self, coming: u32) -> bool {
        self.waiting_for(coming).next().is_some() || self.coming_images.all.get(&coming).is_some_and(|c| c.css)
    }
    // …and the one request `load` of `id`'s, for `url`, is among those of.
    fn coming_of(&self, id: NodeId, load: &Request) -> Option<u32> {
        let coming = self.coming_images.at(load.asked.0, load.asked.1, &load.url)?;
        self.coming_images.all.get(&coming)?.loads.iter().any(|l| l.node == id && l.id == load.id).then_some(coming)
    }
    // Whether request `load` is `id`'s current or pending one (no later one aborted it).
    pub(crate) fn image_request_live(&self, id: NodeId, load: u32) -> bool {
        self.image(id).is_some_and(|r| r.live(load))
    }
    // The current request's image data become `data` (none: no image), its natural size laid out by it — and what the
    // element shows moved, its box laid out again before an event a listener reads its size in, in the realm whose tree
    // it is in. (…a video's its poster frame, whose size it lays out while it shows that: media.rs `video_natural_size`)
    fn show(&mut self, id: NodeId, data: Option<&Data>) {
        if self.get(id).is_some_and(|n| n.is_html_named("video")) {
            return self.replaced_resized(id);
        }
        self.set_natural_size(id, data.and_then(|d| d.natural));
        if let Some(cid) = self.get(id).map(|n| n.realm) {
            self.enter(cid).note_shown_changed(1);
        }
    }
    // The size of the poster frame of the video `id` (HTML §4.8.12): the image its `poster` obtained — none for one with no
    // pixels, or none.
    pub(crate) fn poster_size(&self, id: NodeId) -> Option<[f64; 2]> {
        let data = self.image(id)?.current.data.as_ref()?;
        (data.has_pixels() && !data.size.contains(&0)).then(|| data.size.map(f64::from))
    }
    // The EXIF turn its decode applied, which `imageOrientation: "flipY"` undoes (0 for no image).
    pub(crate) fn image_orientation(&self, id: NodeId) -> u8 {
        self.image(id).and_then(|r| r.current.data.as_ref()).map_or(0, |d| d.orientation)
    }
    // Its NATURAL size: its size over its source's pixel density.
    pub(crate) fn image_natural_size(&self, id: NodeId) -> [u32; 2] {
        self.image(id).and_then(|r| r.current.data.as_ref()).map_or([0, 0], |data| {
            let size = NaturalSize::sized(f64::from(data.size[0]), f64::from(data.size[1])).over(self.image_density(id));
            [size.width, size.height].map(|v| v.unwrap_or(0.0).trunc() as u32)
        })
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "imageUpdate", update_op);
    crate::dom::register(scope, ns, "imageFetchesStop", fetches_stop);
    crate::dom::register(scope, ns, "imageSize", size_op);
    crate::dom::register(scope, ns, "imageNaturalSize", natural_size_op);
    crate::dom::register(scope, ns, "imageComplete", complete_op);
    crate::dom::register(scope, ns, "imageDecodes", decodes_op);
    crate::dom::register(scope, ns, "imageDecodeUrl", decode_url);
    crate::dom::register(scope, ns, "imageUrl", url);
    crate::dom::register(scope, ns, "lazyLoadsPending", lazy_pending);
    crate::dom::register(scope, ns, "imageFetchRealm", fetch_realm);
    crate::dom::register(scope, ns, "imageFetchAwaited", fetch_awaited);
    crate::dom::register(scope, ns, "imagesAwaitStable", await_stable);
    crate::dom::register(scope, ns, "imageFetchLand", fetch_land);
    crate::dom::register(scope, ns, "imageLazyResume", lazy_resume);
    crate::dom::register(scope, ns, "imagesReact", react_op);
    crate::dom::register(scope, ns, "takePictureImages", take_picture_images);
}

impl RealmArena {
    // A change of `picture`'s `<source>`s — one inserted, one removed, one's `srcset`, `sizes`, `media` or `type` set,
    // changed or removed — is a relevant mutation of each `<img>` child it was or is a previous sibling of (HTML "update
    // the image data"; Firefox — Chrome updates every one): each from the earliest of `from` on — the source inserted or
    // changed, the sibling after one removed — owed its update, in tree order.
    pub(crate) fn owe_picture_images(&mut self, picture: NodeId, from: &[Option<NodeId>]) {
        let Some(p) = self.get(picture).filter(|p| p.is_html_named("picture")) else { return };
        let Some(start) = p.children.iter().position(|c| from.contains(&Some(*c))) else { return };
        let siblings = p.children[start..].to_vec();
        self.owe_images(&siblings);
    }
    // …as a change of `parent`'s children has it, which `added` some and `removed` others, before `next`: from a `<source>`
    // inserted, and from the sibling after one removed — and an `<img>`'s own insertion into a `<picture>`, or its removal from
    // one, is a relevant mutation too.
    pub(crate) fn owe_images_of_change(&mut self, parent: NodeId, added: &[NodeId], removed: &[NodeId], next: Option<NodeId>) {
        if !self.get(parent).is_some_and(|p| p.is_html_named("picture")) {
            return;
        }
        let source = |n: &NodeId| self.get(*n).is_some_and(|d| d.is_html_named("source"));
        let inserted = added.iter().copied().find(source);
        let after_removed = next.filter(|_| removed.first().is_some_and(source));
        self.owe_picture_images(parent, &[inserted, after_removed]);
        self.owe_images(added);
        self.owe_images(removed);
    }
    fn owe_images(&mut self, nodes: &[NodeId]) {
        for &img in nodes {
            if self.get(img).is_some_and(|n| n.is_html_named("img")) && !self.picture_images_owed.contains(&img) {
                self.picture_images_owed.push(img);
            }
        }
    }
}
// __dom.takePictureImages() -> the `<img>`s owed "update the image data" by a change of their `<picture>`'s `<source>`s
// (`owe_picture_images`) or their move into or out of one (`owe_images_of_change`), taken.
fn take_picture_images(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let owed = std::mem::take(&mut crate::dom::dom(scope).arena.picture_images_owed);
    rv.set(crate::dom::nodes_value(scope, cid, &owed));
}

fn element(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<NodeId> {
    crate::node_handle::nid_of(scope, value)
}

// Which of the image elements an element is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Img,
    SvgImage,
    InputImage,
    // (…a video, for its poster frame)
    Poster,
}
fn kind_of(n: &crate::dom::NodeData) -> Option<Kind> {
    if n.is_html_named("img") {
        Some(Kind::Img)
    } else if n.is_html_named("input") && n.plain_attr("type").is_some_and(|t| t.eq_ignore_ascii_case("image")) {
        Some(Kind::InputImage)
    } else if is_svg_image(n) {
        Some(Kind::SvgImage)
    } else if n.is_html_named("video") {
        Some(Kind::Poster)
    } else {
        None
    }
}
// An SVG `<image>`, or a filter's `<feImage>`, which has its image as one does.
pub(crate) fn is_svg_image(n: &crate::dom::NodeData) -> bool {
    n.kind == crate::dom::NodeKind::Element && n.ns == web_atoms::ns!(svg) && matches!(&*n.local_name, "image" | "feImage")
}
// Whether an element is one of the image elements — a video where it has a `poster`.
pub(crate) fn is_image_element(n: &crate::dom::NodeData) -> bool {
    kind_of(n).is_some_and(|kind| kind != Kind::Poster || n.plain_attr("poster").is_some())
}
// Whether an `<img>` "uses srcset or picture": it has a `srcset`, or its parent is a `<picture>`.
pub(crate) fn uses_srcset_or_picture(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.plain_attr("srcset").is_some())
        || arena.parent_of(id).and_then(|p| arena.get(p)).is_some_and(|p| p.is_html_named("picture"))
}
// The source the element's own attribute names, as the first steps of "update the image data" take it: an `<img>`'s
// `src` where it uses no `srcset` or `<picture>` (none where it does), an SVG `<image>`'s `href` — its XLink one where it
// has none (SVG 2: an empty `href` still wins, as in Chrome and Firefox) — an `<input type=image>`'s `src`, a video's `poster`.
fn own_source(arena: &RealmArena, id: NodeId, kind: Kind) -> Option<String> {
    let n = arena.get(id)?;
    match kind {
        Kind::Img => n.plain_attr("src").filter(|_| !uses_srcset_or_picture(arena, id)).map(str::to_owned),
        // (…a `<feImage>`'s of an element of its document none: the painter draws that, svg_paint.rs `fe_image`)
        Kind::SvgImage => n.svg_href().filter(|href| &*n.local_name == "image" || crate::svg_geometry::own_fragment(arena, id, href).is_none()).map(str::to_owned),
        Kind::InputImage => n.plain_attr("src").map(str::to_owned),
        Kind::Poster => n.plain_attr("poster").map(str::to_owned),
    }
}
// …and "selecting an image source" at the stable state: an `<img>`'s picture's selected `<source>`'s candidates, or its
// own `srcset`'s, over its `src` (image_source.rs `select`, a `media` and a `sizes` judged on its realm's viewport) — with
// the pixel density of the one chosen — an image's preload's `<link>`'s `imagesrcset`'s — the others' own.
pub(crate) fn select_source(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> Option<(String, f64)> {
    if let Some(kind) = crate::dom::realm(scope, cid).get(id).and_then(kind_of).filter(|kind| *kind != Kind::Img) {
        return own_source(crate::dom::realm(scope, cid), id, kind).map(|s| (s, 1.0));
    }
    // (…again once a face its `sizes` was measured without, an `lh`'s, is told)
    let (selected, stood_in) = select_as_told(scope, cid, id)?;
    if !stood_in {
        return selected;
    }
    crate::font_resolve::teach_style_faces_of(scope, id);
    select_as_told(scope, cid, id)?.0
}
// …an `<img>`'s, by the faces told so far, and whether its source size may be a stand-in's for one that is not.
fn select_as_told(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> Option<(Option<(String, f64)>, bool)> {
    let viewport = crate::viewport::of(scope, cid).map(|v| v as f32);
    let d = crate::dom::dom(scope);
    let screen = crate::style::Screen { viewport: (viewport[0], viewport[1]), touch: d.touch_input };
    let arena = d.arena.enter_known(cid)?;
    let engine = d.styles.get(&cid);
    let stood_in = std::cell::Cell::new(false);
    let source_size = |sizes: &str| {
        let size = crate::style::source_size(engine, arena, screen, sizes);
        stood_in.set(arena.faces.with(|faces| !faces.metrics_missing().is_empty()));
        size
    };
    let selected = crate::image_source::select(arena, id, &|media| crate::style::media_matches(engine, arena, screen, media), &source_size);
    Some((selected, stood_in.get()))
}

// What a caller of "update the image data" says of it: its stable state has come already (the parser's images: the
// parser performs a microtask checkpoint before a script runs); it is the update the parser's insertion runs, whose
// request is made under the referrer policy noted as the parser inserted the image (url_ops.rs
// `note_parsed_request_policies`) where its fetch starts at once — any other update's, and a lazy one's, under its
// document's as its fetch starts.
const STABLE: u32 = 1;
const PARSED: u32 = 2;
const RESUMED: u32 = 4;
const MADE: u32 = 8;

// __dom.imageUpdate(el, flags, host) — HTML "update the image data" for the image element `el` of the calling realm's
// document, a fully active one (any other loads nothing: a DOMParser's, `createHTMLDocument`'s, template contents', one
// navigated away from — Chrome: a DOMParser document's image has no size, whatever sets its source), `flags` `STABLE`
// where its stable state has come, `PARSED` for the parser's and `RESUMED` for no update, but the fetch lazy loading put off
// made now (HTML: its `loading` turned eager), `MADE` for an element just made with its attributes, by a fragment's parse or
// a clone, `host` the steps its request is made by (subresource-host.js):
//   - an `<img>` that names no source of its own and uses no `srcset` or `<picture>` drops what it has at once — its
//     requests aborted, the current one broken with no URL: Chrome and Firefox read `complete` and a 0 `naturalWidth`
//     right after `src` is emptied or removed (csim-bench img13 `i5`) — as a video does whose `poster` is;
//   - a source of its own in the list of available images is taken at once: the current request completely available
//     with that entry's data, its URL set and its `load` fired as an element task (`take_available`) — an `<img>`'s just made
//     (`MADE`) in a `<picture>` or with a `srcset` too, where that is the source it selects: `complete` right after an
//     `innerHTML` or a `cloneNode()`, where HTML awaits the stable state (Chrome 159 and Firefox 162, 2026-12-28; the two part
//     on a `<source>`'s, and on an element made before its source was set);
//   - one of that list the document's Content Security Policy has come to refuse is broken at once, its `error` an element
//     task's queued now (Chrome 159 and Firefox 162, 2026-12-29: `complete`, and its `error` ahead of a timer set next);
//   - else the stable state is awaited (a microtask), where only the last instance begun takes effect (`stable_state`).
fn update_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = element(scope, args.get(0)) else { return };
    let flags = args.get(1).uint32_value(scope).unwrap_or(0);
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(2)) else { return };
    let cid = crate::dom::realm_id(scope);
    let Some(doc) = crate::dom::node_document(scope, id) else { return };
    let arena = crate::dom::realm(scope, cid);
    if !arena.document_fully_active(doc) {
        return;
    }
    if flags & PARSED == 0 {
        arena.request_policies.remove(&id);
    }
    if flags & RESUMED != 0 {
        // (…but one an update begun since is to replace, which has its own made at the stable state)
        let put_off = arena.lazy_images.iter().any(|&(el, _)| el == id);
        let Some(r) = arena.images.get_mut(&id).filter(|_| put_off) else { return };
        r.resumed = true;
        if r.stable == r.update {
            resume(scope, cid, id, host);
        }
        return;
    }
    let Some(kind) = arena.get(id).and_then(kind_of) else { return };
    let now = (cid, cors_mode(arena, id));
    if let Some(r) = arena.images.get_mut(&id).filter(|r| r.outdates(now)) {
        r.again = true;
    }
    if flags & MADE != 0 && take_own_available(scope, cid, id, doc, host) {
        return;
    }
    let arena = crate::dom::realm(scope, cid);
    let source = own_source(arena, id, kind);
    let url = source.as_deref().filter(|s| !s.is_empty()).and_then(|s| arena.parse_document_url(doc, s));
    if matches!(kind, Kind::Img | Kind::Poster) && source.as_deref().is_none_or(str::is_empty) && !uses_srcset_or_picture(arena, id) {
        // (…one that never had a source has nothing to drop, nor an `error` to fire: it stays as it was made)
        if arena.image(id).is_none() && source.is_none() {
            return;
        }
        abort_all(scope, cid, id, State::Broken);
        crate::dom::realm(scope, cid).image_mut(id).resumed = false;
    } else if let Some(url) = &url {
        let mode = cors_mode(arena, id);
        if let Some(data) = available(scope, cid, mode, url.href(), host) {
            take_available(scope, cid, id, url.href().to_owned(), 1.0, mode, data);
            return;
        }
    }
    let refused = url.as_ref().is_some_and(|url| lists_one_refused(crate::dom::realm(scope, cid), cid, id, url.href()));
    let r = crate::dom::realm(scope, cid).image_mut(id);
    r.update += 1;
    let update = r.update;
    if flags & STABLE != 0 || refused {
        stable_state(scope, cid, id, update, host);
        return;
    }
    // (…the violation of a policy that blocks it this script's, as Firefox and WPT have it — Chrome's of no script)
    let place = crate::csp::asking_place(scope, cid, url.as_ref().map(|u| u.href()), "image");
    let place = crate::csp::place_value(scope, place);
    let el = crate::dom::node_value(scope, Some(id));
    let (n, host, realm) = (v8::Integer::new_from_unsigned(scope, update).into(), host.into(), v8::Integer::new(scope, cid).into());
    let data = v8::Array::new_with_elements(scope, &[el, n, host, realm, place]);
    let Some(step) = v8::Function::builder(run_stable_state).data(data.into()).build(scope) else { return };
    crate::dom::call_host_step(scope, "queueMicrotask", &[step.into()]);
}
// The image data of `url` in the list of available images of realm `cid`'s document, under the CORS mode `mode` — what an
// image CSS names obtained in it too, whatever its response's caching said, and what another document of its origin has, or had
// before it (`SharedImages`), where no service worker controls this one, which is to be asked for it (Chrome 159 and
// Firefox 162, 2026-12-28; an entry of it is Chrome's alone). None where the document's Content Security Policy refuses the
// image, which the request made for it reports.
fn available(scope: &mut v8::PinScope<'_, '_>, cid: i32, mode: Mode, url: &str, host: v8::Local<'_, v8::Function>) -> Option<Data> {
    let data = loaded(scope, cid, mode, url, host)?;
    crate::csp::image_shared(scope, cid, url).then_some(data)
}
// …whether it is in the list, and refused.
fn lists_one_refused(arena: &RealmArena, cid: i32, id: NodeId, url: &str) -> bool {
    !arena.csp.is_empty() && arena.available_images.get(cid, cors_mode(arena, id), url).is_some() && crate::csp::image_refused(arena, url)
}
fn loaded(scope: &mut v8::PinScope<'_, '_>, cid: i32, mode: Mode, url: &str, host: v8::Local<'_, v8::Function>) -> Option<Data> {
    let arena = crate::dom::realm(scope, cid);
    if let Some(data) = arena.available_images.get(cid, mode, url) {
        return Some(data.clone());
    }
    let shared = arena.css_images.get_mut().pictures.shared(url, mode);
    let data = match shared {
        Some((bitmap, tainted)) => data_of(scope, bitmap, tainted),
        None => {
            let origin = arena.sharing_origin(cid)?;
            arena.available_images.shared.get(origin.clone(), mode, url)?;
            if crate::subresource_obtain::controlled(scope, host).unwrap_or(true) {
                return None;
            }
            match crate::dom::realm(scope, cid).available_images.shared.get(origin, mode, url)? {
                Shared::Obtained { data, pixels } => {
                    let (data, pixels) = (data.clone(), pixels.clone());
                    let bitmap = pixels.and_then(|(srgb, p3, display_p3)| {
                        Some(Bitmap { srgb: srgb.pixels(scope)?, p3: p3.and_then(|p| p.pixels(scope)), display_p3 })
                    });
                    Data { bitmap, ..data }
                }
                Shared::Encoded { bytes, tainted, .. } => {
                    let tainted = *tainted;
                    let bitmap = crate::subresource_obtain::decode_image(bytes)?;
                    data_of(scope, bitmap, tainted)
                }
            }
        }
    };
    crate::dom::realm(scope, cid).available_images.add(cid, mode, url.to_owned(), data.clone());
    Some(data)
}
// The image `url` obtained under the CORS mode `mode` for realm `realm`'s document: in its list of available images — and there
// for the documents of its origin that come after, where it is fresh.
fn obtained(scope: &mut v8::PinScope<'_, '_>, realm: i32, mode: Mode, url: String, data: Data) {
    if data.fresh_until > 0.0 {
        let shared = Shared::obtained(scope, &data);
        crate::dom::dom(scope).arena.share_image(realm, mode, url.clone(), shared);
    }
    crate::dom::dom(scope).arena.available_images.add(realm, mode, url, data);
}
// The image at `url`, whose bytes are `bytes`, which realm `cid`'s document is of (media_document.rs) in that list, for the
// `<img>` it is shown in: its natural size, none where they are no image.
pub(crate) fn image_of_document(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, bytes: &[u8]) -> Option<[u32; 2]> {
    let bitmap = crate::subresource_obtain::decode_image(bytes)?;
    let data = data_of(scope, bitmap, false);
    let size = data.size;
    obtained(scope, cid, NO_CORS, url.to_owned(), data);
    Some(size)
}
// The CORS mode of the request of an image CSS names (subresource_plan.rs), as an image element's `crossorigin` has it.
pub(crate) fn css_mode(kind: u32) -> Mode {
    if kind == crate::subresource_plan::J_CSS_MASK { ANONYMOUS } else { NO_CORS }
}
// Whether the image `url` CSS names in realm `cid`'s document, its request's CORS mode `mode`, is the one an image element of
// the document has, or the one it has coming, shown as that lands — but where the document's Content Security Policy has
// come to refuse it.
pub(crate) fn share_with_css(scope: &mut v8::PinScope<'_, '_>, cid: i32, mode: Mode, url: &str) -> bool {
    let arena = crate::dom::realm(scope, cid);
    let data = arena.available_images.get(cid, mode, url).cloned();
    let coming = arena.coming_images.at(cid, mode, url).filter(|&coming| arena.image_awaited(coming));
    if data.is_none() && coming.is_none() || !crate::csp::image_shared(scope, cid, url) {
        return false;
    }
    if let Some(data) = data {
        show_in_css(scope, cid, mode, url.to_owned(), &data);
    } else if let Some(coming) = coming.and_then(|coming| crate::dom::realm(scope, cid).coming_images.all.get_mut(&coming)) {
        coming.css = true;
    }
    true
}
fn show_in_css(scope: &mut v8::PinScope<'_, '_>, cid: i32, mode: Mode, url: String, data: &Data) {
    let bitmap = data.bitmap(scope);
    crate::dom::realm(scope, cid).css_image_obtained(mode, url, |pictures, url| pictures.had(mode, url, bitmap));
}
// …the `src` of the `<img>` `id` in document `doc`, which uses a `srcset` or a `<picture>`, taken from the list of available
// images where it is there and is the source it selects: whether it was.
fn take_own_available(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, doc: NodeId, host: v8::Local<'_, v8::Function>) -> bool {
    let arena = crate::dom::realm(scope, cid);
    if !uses_srcset_or_picture(arena, id) {
        return false;
    }
    let mode = cors_mode(arena, id);
    let href = |arena: &mut RealmArena, source: &str| arena.parse_document_url(doc, source).map(|u| u.href().to_owned());
    let src = arena.get(id).and_then(|n| n.plain_attr("src")).filter(|s| !s.is_empty()).map(str::to_owned);
    let Some(url) = src.and_then(|src| href(arena, &src)) else { return false };
    let Some(data) = loaded(scope, cid, mode, &url, host) else { return false };
    let Some((selected, density)) = select_source(scope, cid, id) else { return false };
    let arena = crate::dom::realm(scope, cid);
    if href(arena, &selected).as_ref() != Some(&url) || !crate::csp::image_shared(scope, cid, &url) {
        return false;
    }
    take_available(scope, cid, id, url, density, mode, data);
    true
}
// (…the microtask: the stable state come)
fn run_stable_state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(data) = v8::Local::<v8::Array>::try_from(args.data()) else { return };
    let [el, n, host, realm, place] = [0, 1, 2, 3, 4].map(|i| data.get_index(scope, i).unwrap_or_else(|| v8::undefined(scope).into()));
    let (Some(id), Ok(host)) = (element(scope, el), v8::Local::<v8::Function>::try_from(host)) else { return };
    let (update, cid) = (n.uint32_value(scope).unwrap_or(0), realm.int32_value(scope).unwrap_or(0));
    let place = crate::csp::place_of(scope, place);
    crate::csp::asked_from(crate::dom::realm(scope, cid), place);
    stable_state(scope, cid, id, update, host);
    crate::csp::asked_from(crate::dom::realm(scope, cid), None);
}
// The element's CORS mode, as the list of available images keys it: its `crossorigin` state (subresource_plan.rs
// `crossorigin_of`).
fn cors_mode(arena: &RealmArena, id: NodeId) -> Mode {
    cors_state(arena.get(id).and_then(|n| crate::subresource_plan::crossorigin_of(n, crate::subresource_judge::J_IMAGE)))
}
pub(crate) fn cors_state(crossorigin: Option<&str>) -> Mode {
    match crossorigin {
        None => NO_CORS,
        Some(m) if m.eq_ignore_ascii_case("use-credentials") => USE_CREDENTIALS,
        Some(_) => ANONYMOUS,
    }
}
// …and what the list has the element's image of `url` under: none for a `blob:` URL's, which the list keeps none of.
fn list_key(arena: &RealmArena, id: NodeId, url: &str) -> Option<Mode> {
    (!url.starts_with("blob:")).then(|| cors_mode(arena, id))
}
// The element's current request replaced by `request`, its pending one aborted and none pending: what it shows its
// data, and the `decode()`s waiting on the one it replaces rejected (the current request changed), but those of the image
// `request` has at hand, selected again: Chrome 159 and Firefox 162 resolve them, and reject those of the same URL still
// to be fetched — the one it replaces handed back, which "update the image data" aborts too but where it replaces one that
// has no image (step 20: its response comes to nothing).
fn replace_current(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, request: Request) -> Request {
    let arena = crate::dom::realm(scope, cid);
    let r = arena.image_mut(id);
    let shown = r.current.data.is_some() || request.data.is_some();
    let old = std::mem::replace(&mut r.current, request);
    let pending = r.pending.take();
    let data = r.current.data.clone();
    let kept = data.as_ref().map_or_else(String::new, |_| r.current.url.clone());
    if shown {
        arena.show(id, data.as_ref());
    }
    abort(scope, cid, id, pending);
    let el = crate::dom::node_value(scope, Some(id));
    settle_decodes(scope, el, false, &kept);
    old
}
// …`aborted` aborted (HTML "abort the image request": their data forgotten, their fetches aborted, their tasks dropped):
// a service worker's `fetch` event that is to answer one told (subresource_obtain.rs `drop_image_request`).
fn abort(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, aborted: Option<Request>) {
    if let Some(r) = aborted {
        drop_request(scope, cid, id, &r, true);
    }
}
// …`dropped` let go of, a service worker's event that is to answer it told where `told`.
fn drop_request(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, dropped: &Request, told: bool) {
    drop_awaited(scope, cid, id, dropped, told);
    let_go(scope, cid, id, dropped);
}
// …what `dropped` of `id`'s waited for obtained no more, where nothing else waits for it.
fn drop_awaited(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, dropped: &Request, told: bool) {
    let arena = crate::dom::realm(scope, cid);
    let Some(coming) = arena.coming_of(id, dropped).filter(|&coming| arena.waiting_for(coming).next().is_none()) else { return };
    if !arena.image_awaited(coming) {
        let was = arena.coming_images.remove(coming);
        abort_fetch(scope, cid, coming, was);
        crate::subresource_obtain::drop_image_request(scope, cid, coming, told);
        return;
    }
    // (…and where it has landed already and is CSS's alone now, its landing queued by no element's task)
    let now = arena.event_loop.now();
    let due = arena.coming_images.all.get(&coming).filter(|c| c.css).and_then(|c| c.landed.as_ref()).map(|&(_, due)| due);
    if let Some(due) = due {
        queue_css_landing(scope, coming, (due - now).max(0.0));
    }
}
// …the fetch of the image coming numbered `coming`, `was`, aborted: the host's told (Browser#image_fetch_abort), the time it is
// by — and the entry of one the network had filed, a network error's (Fetch "fetch response handover": Chrome 159 and Firefox 162, 2026-12-28).
fn abort_fetch(scope: &mut v8::PinScope<'_, '_>, cid: i32, coming: u32, was: Option<Coming>) {
    let el = was.as_ref().and_then(|c| c.loads.first()).map(|l| l.node);
    let realm = was.as_ref().map_or(cid, |c| c.realm);
    // (…one whose response is in, but as late as its server took)
    if let Some(gate) = was.as_ref().and_then(|c| c.gate) {
        crate::load_gates::drop_gate(scope, realm, gate);
    }
    let landing = match was.and_then(|c| c.filing).map(|f| f.entry) {
        Some(Entry::Named([_, cancelled])) => return crate::subresource_obtain::file_cancelled(scope, realm, cancelled),
        Some(Entry::Element { src, start, .. }) => Some((src, start)),
        None => None,
    };
    let arena = &mut crate::dom::dom(scope).arena;
    let fetch = arena.image_fetches.iter().find(|(_, f)| f.coming == coming).map(|(&id, _)| id);
    let begun = fetch.and_then(|id| arena.image_fetches.remove(&id)).map(|f| (f.src, f.start));
    if let Some(id) = fetch {
        let now = crate::dom::realm(scope, cid).event_loop.now();
        let (id, now) = (v8::Integer::new_from_unsigned(scope, id).into(), v8::Number::new(scope, now).into());
        crate::dom::call_host_step(scope, "imageFetchAborted", &[id, now]);
    }
    // (…in the timeline of the document it was made for, which its element may have left since)
    if let (Some(el), Some((src, start))) = (el, begun.or(landing)) {
        let entry = v8::Local::<v8::Value>::from(crate::subresource_obtain::image_entry(scope, el, &src, start, None));
        let entry = v8::Global::new(scope, entry);
        crate::subresource_obtain::file_cancelled(scope, realm, entry);
    }
}
// …the load gate of `dropped`'s response let go of: a fetch aborted, or come to nothing, delays its document's load no
// more, which is asked about again — and the fetch lazy loading put off, made no more.
fn let_go(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, dropped: &Request) {
    let arena = crate::dom::realm(scope, cid);
    arena.lazy_images.retain(|&put_off| put_off != (id, dropped.id));
    // (…that of the document it was made in, which the element may have left since)
    let fetching = (!dropped.url.is_empty()).then_some(dropped.asked.0);
    if let Some((realm, gate)) = dropped.gate {
        crate::load_gates::drop_gate(scope, realm, gate);
    }
    if dropped.gate.is_some() || dropped.state == State::Unavailable && !dropped.url.is_empty() {
        ask_load(scope, dropped.gate.map(|(realm, _)| realm).or(fetching).unwrap_or(cid));
    }
}
// …what is coming of the image `id` aborted: its pending request, or a current one with nothing obtained yet.
fn drop_coming(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) {
    let r = crate::dom::realm(scope, cid).image_mut(id);
    let coming = if r.current.state == State::Unavailable {
        let none = r.make(String::new(), 1.0);
        Some(std::mem::replace(&mut r.current, none))
    } else {
        r.pending.take()
    };
    abort(scope, cid, id, coming);
}
// …realm `cid`'s document's load asked about again, on a task (bridge.entry.js `realmHooks.loadBlockerSettled`).
fn ask_load(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let Some(context) = crate::dom::dom(scope).realm_contexts.get(&cid).cloned() else { return };
    let context = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context);
    crate::dom::call_host_step(scope, "loadBlockerSettled", &[]);
}
// …one of no URL and no image data, `state`: an `<img>`'s broken (HTML), an SVG `<image>`'s or an `<input type=image>`'s
// with no source none at all — nothing to draw, nothing broken (Chrome and Firefox: no pattern of one, no exception).
fn abort_all(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, state: State) {
    let made = crate::dom::realm(scope, cid).image_mut(id).make(String::new(), 1.0);
    let old = replace_current(scope, cid, id, Request { state, ..made });
    abort(scope, cid, id, Some(old));
}
// …and the list of available images' entry for `url` taken (HTML "update the image data" step 8), its source's density
// `density`: a new current request completely available with its data, its URL `url` at once — where HTML sets it in the
// task, Chrome and Firefox read it right after the `src` is set (csim-bench img13 `i2`, rv `mut`) — and an element task
// queued that fires `load`.
fn take_available(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, url: String, density: f64, mode: Mode, data: Data) {
    let arena = crate::dom::realm(scope, cid);
    let lazy = arena.get(id).is_some_and(loads_lazily);
    let r = arena.image_mut(id);
    r.resumed |= lazy;
    r.update += 1;
    r.stable = r.update;
    let data = data.viewed(&url);
    let made = r.make(url, density);
    let load = made.id;
    let old = replace_current(scope, cid, id, Request { state: State::Complete, data: Some(data), key: Some(mode), ..made });
    abort(scope, cid, id, Some(old));
    queue_task(scope, id, load, Task::Available, 0.0);
}

// "Update the image data"'s synchronous section, at the stable state, for instance `update` — nothing where a later one
// was begun since: the source selected (`select_source`) — none, the requests aborted and the current one broken, its
// `error` fired as an element task where the element has a `src` (Chrome 159 and Firefox 162; HTML's where "it uses srcset or
// picture" too); one that parses to no URL the same, its URL the source (Chrome); one the pending request is for already,
// nothing more; one in the list of available images taken at once (`take_available`) — then a new request, the current one
// where the current one has no image (unavailable or broken), else the pending one, the current one shown meanwhile (Firefox:
// `naturalWidth` and `currentSrc` the old image's until the new one's `load`, where Chrome drops it at once, `i3`) — and made
// (subresource_obtain.rs `obtain_image`).
fn stable_state(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, update: u32, host: v8::Local<'_, v8::Function>) {
    let arena = crate::dom::realm(scope, cid);
    if arena.image(id).is_none_or(|r| r.update != update) || arena.get(id).is_none() {
        return;
    }
    let r = arena.image_mut(id);
    r.stable = update;
    let again = std::mem::take(&mut r.again);
    take_source(scope, cid, id, host, (again, false));
}
// …the source the element selects taken — `again` where what is coming of it is outdated, `reacting` where it is a change of
// the environment that has it selected (`react`).
fn take_source(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, host: v8::Local<'_, v8::Function>, (again, reacting): (bool, bool)) {
    let Some(doc) = crate::dom::node_document(scope, id) else { return };
    if !crate::dom::realm(scope, cid).document_fully_active(doc) {
        // (…what its document was fetching for it dropped, where it was adopted with an update awaited; one with none goes on
        // to land, as in Firefox 162, where Chrome 159 drops it too)
        if again {
            drop_coming(scope, cid, id);
        }
        return;
    }
    let selected = select_source(scope, cid, id);
    let arena = crate::dom::realm(scope, cid);
    let Some((source, density)) = selected.filter(|(s, _)| !s.is_empty()) else {
        let img = arena.get(id).and_then(kind_of) == Some(Kind::Img);
        let fires = img && !reacting && arena.get(id).is_some_and(|n| n.plain_attr("src").is_some());
        abort_all(scope, cid, id, if img { State::Broken } else { State::Unavailable });
        if fires {
            let load = crate::dom::realm(scope, cid).image_mut(id).current.id;
            queue_task(scope, id, load, Task::Error, 0.0);
        }
        return;
    };
    let Some(url) = arena.parse_document_url(doc, &source).map(|u| u.href().to_owned()) else {
        if reacting {
            return;
        }
        abort_all(scope, cid, id, State::Broken);
        let r = crate::dom::realm(scope, cid).image_mut(id);
        r.current.url = source;
        let load = r.current.id;
        queue_task(scope, id, load, Task::Error, 0.0);
        return;
    };
    if reacting && arena.image(id).is_some_and(|r| r.current.url == url && r.current.state != State::Unavailable) {
        return keep_shown(scope, cid, id, density);
    }
    let key = list_key(arena, id, &url);
    let available = key.and_then(|mode| Some((mode, available(scope, cid, mode, &url, host)?)));
    let arena = crate::dom::realm(scope, cid);
    let asked = (cid, cors_mode(arena, id));
    let r = arena.image_mut(id);
    // (…nor one the current request is coming from still — as HTML has it for one partially available, a resource here
    // being nothing until it is whole: a parsed image re-appended fetches it once)
    // …where it is not outdated (`outdates`)
    let coming = r.current.state == State::Unavailable && r.current.url == url && r.pending.is_none();
    let same = if coming { Some(&mut r.current) } else { r.pending.as_mut().filter(|p| p.url == url) };
    if let Some(request) = same.filter(|_| !again) {
        request.density = density;
        // (…one a lazy image put off, now in a document whose scripts don't run: its fetch made now)
        if !lazy(arena, id, doc) {
            resume(scope, cid, id, host);
        }
        return;
    }
    if let Some((mode, data)) = available {
        take_available(scope, cid, id, url, density, mode, data);
        return;
    }
    let mut request = r.make(url.clone(), density);
    request.key = key;
    request.asked = asked;
    request.reacting = reacting;
    let load = request.id;
    if r.current.state == State::Complete {
        let old = r.pending.replace(request);
        abort(scope, cid, id, old);
    } else {
        // (…step 20, which aborts no fetch: the network's is all the same, Chrome 159 and Firefox 162, but no worker is told)
        let old = replace_current(scope, cid, id, request);
        drop_request(scope, cid, id, &old, false);
    }
    // HTML "will lazy load element steps": an `<img loading=lazy>`'s fetch put off until it intersects the viewport
    // (`imageLazyResume`), delaying its document's load by nothing meanwhile — Chrome and Firefox fire a page's `load`
    // with one below the fold still unloaded, Chrome fetching nothing of it (csim-bench img13 `i9`).
    // …its request then made under its document's referrer policy as the fetch starts, at resumption — not the one
    // noted as the parser inserted it (Fetch takes the request's policy container from its client as it fetches: a
    // `<meta name="referrer">` the parser or a script inserts meanwhile is its policy, as Firefox has it; Chrome keeps the
    // policy of its update, csim-bench lazy `a2` / `b3`).
    let arena = crate::dom::realm(scope, cid);
    if lazy(arena, id, doc) {
        arena.lazy_images.push((id, load));
        if let Some(request) = arena.image_mut(id).request_mut(load) {
            request.lazy = true;
        }
        arena.request_policies.remove(&id);
        return;
    }
    crate::subresource_obtain::obtain_image(scope, host, cid, id, doc, url, load);
}
// HTML "react to environment changes": the source each `<img>` of the calling realm's document that uses `srcset` or
// `<picture>` selects now taken, in the synchronous section's place at the rendering update's media queries (its `media` and
// its `sizes` ask what they do: `GEN_MEDIA`) — or, `sized`, of those whose `sizes` is `auto`, once laid out, their widths
// having changed. One whose update awaits its stable state, or whose load is put off, selects then.
// (…as Chrome 159 and Firefox 162 do, measured 2026-12-30: one with a request pending selects all the same, where HTML
// returns; one that selects no source any more has no image, where HTML keeps the old; one of the same image under another
// density fires no `load`; and an image that can't be had takes the place of the old one — with no `error`, as in HTML and
// Chrome. The old one is shown until the new one is in, as in HTML and Firefox)
// __dom.imagesReact(sized, host)
fn react_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let sized = args.get(0).is_true();
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(1)) else { return };
    let cid = crate::dom::realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let mut images: Vec<NodeId> = if sized {
        let mut auto = std::mem::take(&mut arena.auto_sized_images);
        auto.retain(|&(el, _)| arena.get(el).is_some() && crate::image_source::allows_auto_sizes(arena, el));
        let width = |el| crate::geometry::rendered_box(arena, el).map_or(0.0, |b| b[2]);
        let moved = auto.iter_mut().filter(|(el, _)| arena.get(*el).is_some_and(|n| n.realm == cid));
        let moved = moved.filter_map(|(el, was)| (std::mem::replace(was, width(*el)) != width(*el)).then_some(*el)).collect();
        arena.auto_sized_images = auto;
        moved
    } else {
        let media = arena.generations.get(crate::dom::GEN_MEDIA);
        arena.images_media = media;
        arena.responsive_images(cid).collect()
    };
    // (…in the order they were made in, one in no tree among them)
    images.sort_unstable_by_key(|id| (id.idx, id.generation));
    for id in images {
        react(scope, cid, id, host);
    }
}
fn react(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, host: v8::Local<'_, v8::Function>) {
    let arena = crate::dom::realm(scope, cid);
    let selects_later = arena.image(id).is_none_or(|r| r.stable != r.update) || arena.lazy_images.iter().any(|&(el, _)| el == id);
    if !selects_later {
        take_source(scope, cid, id, host, (false, true));
    }
}
// …the image shown kept, its source's density `density` now: what was pending for another source aborted.
fn keep_shown(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, density: f64) {
    let arena = crate::dom::realm(scope, cid);
    let r = arena.image_mut(id);
    let pending = r.pending.take();
    if std::mem::replace(&mut r.current.density, density) != density {
        let data = r.current.data.clone();
        arena.show(id, data.as_ref());
    }
    abort(scope, cid, id, pending);
}
impl RealmArena {
    // The images of realm `cid`'s document that use `srcset` or `<picture>`.
    fn responsive_images(&self, cid: i32) -> impl Iterator<Item = NodeId> + '_ {
        let here = move |id: &NodeId| self.get(*id).is_some_and(|n| n.realm == cid && n.is_html_named("img"));
        self.images.keys().copied().filter(here).filter(|&id| uses_srcset_or_picture(self, id))
    }
    // Whether one of them has the environment it selected its source by changed since (`react_op`).
    pub(crate) fn images_react_due(&self, cid: i32) -> bool {
        let moved = self.realm_state(cid).is_some_and(|s| s.images_media != s.generations.get(crate::dom::GEN_MEDIA));
        moved && self.responsive_images(cid).next().is_some()
    }
}
// HTML's "will lazy load element steps" of an `<img>` in document `doc`: its `loading` in the Lazy state, but where that
// document's scripts don't run — and where one put off has been resumed (`ImageRequest::resumed`).
fn lazy(arena: &RealmArena, id: NodeId, doc: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.is_html_named("img") && loads_lazily(n)) && arena.scripting_enabled(doc) && !arena.image(id).is_some_and(|r| r.resumed)
}
// …an `<img>`'s or an `<iframe>`'s `loading`: ASCII case-insensitively `lazy`.
pub(crate) fn loads_lazily(n: &crate::dom::NodeData) -> bool {
    n.plain_attr("loading").is_some_and(lazy_state)
}
pub(crate) fn lazy_state(loading: &str) -> bool {
    loading.eq_ignore_ascii_case("lazy")
}
// The lazy load resumption steps of the element's request put off, if it has one: its fetch made — of the source it
// selects now, laid out, in the viewport as it is, where it has several (HTML's where its `sizes` is `auto` alone; Chrome 159 and
// Firefox 162 react to a viewport resized since), else the one it had.
fn resume(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, host: v8::Local<'_, v8::Function>) {
    let arena = crate::dom::realm(scope, cid);
    let Some(at) = arena.lazy_images.iter().position(|&(el, _)| el == id) else { return };
    let (_, load) = arena.lazy_images.remove(at);
    arena.image_mut(id).resumed = true;
    if crate::image_source::allows_auto_sizes(arena, id) {
        let width = crate::geometry::rendered_box(arena, id).map_or(0.0, |b| b[2]);
        arena.auto_sized_images.retain(|&(el, _)| el != id);
        arena.auto_sized_images.push((id, width));
    }
    let reselected = if uses_srcset_or_picture(arena, id) { select_source(scope, cid, id) } else { None };
    if let (Some((source, density)), Some(doc)) = (reselected, crate::dom::node_document(scope, id)) {
        let arena = crate::dom::realm(scope, cid);
        let url = arena.parse_document_url(doc, &source).map(|u| u.href().to_owned());
        let key = url.as_deref().and_then(|url| list_key(arena, id, url));
        if let (Some(url), Some(request)) = (url, arena.images.get_mut(&id).and_then(|r| r.request_mut(load))) {
            request.url = url;
            request.density = density;
            request.key = key;
        }
    }
    let arena = crate::dom::realm(scope, cid);
    let Some((url, density, key)) = arena.image(id).and_then(|r| r.request(load)).map(|r| (r.url.clone(), r.density, r.key)) else { return };
    // (…one the list of available images has since taken from it, as another update would: nothing fetched again, and
    // `complete` as `loading` turns eager — Chrome 159 and Firefox 162, where HTML's steps go on to the fetch)
    let available = key.and_then(|mode| Some((mode, available(scope, cid, mode, &url, host)?)));
    if let Some((mode, data)) = available {
        take_available(scope, cid, id, url, density, mode, data);
        return;
    }
    let Some(doc) = crate::dom::node_document(scope, id) else { return };
    crate::subresource_obtain::obtain_image(scope, host, cid, id, doc, url, load);
}
// The margin a lazy image's or frame's intersection with the viewport is taken with (HTML's "lazy load scroll margin", the
// user agent's to choose): Chrome's on a fast connection.
const LAZY_SCROLL_MARGIN: f64 = 1250.0;

impl RealmArena {
    // Whether an image of realm `cid`'s document had its source selected by its laid-out width.
    fn auto_sized(&self, cid: i32) -> bool {
        self.auto_sized_images.iter().any(|&(el, _)| self.get(el).is_some_and(|n| n.realm == cid))
    }
    // Whether an image or a frame of realm `of`'s document — or, None, of any document's, a frame's among them — has a load
    // its lazy loading put off.
    pub(crate) fn lazy_pending(&self, of: Option<i32>) -> bool {
        let images = self.lazy_images.iter().map(|&(el, _)| el);
        images.chain(self.frame_navigations.put_off()).any(|el| self.get(el).is_some_and(|n| of.is_none_or(|cid| n.realm == cid)))
    }
}
// Those of `loads` in realm `cid`'s document the lazy load intersection observer loads now, its layout current: each that
// intersects the viewport, it and every scrollport on the way up to it grown by `LAZY_SCROLL_MARGIN`.
// (…the observer's root the top-level viewport: a frame's none while its container, or one of its ancestors' up the frame
// tree, is that far from its document's viewport — Chrome and Firefox, rv `lazy2`)
pub(crate) fn lazy_due(scope: &mut v8::PinScope<'_, '_>, cid: i32, loads: Vec<NodeId>) -> Vec<NodeId> {
    let margin = [Margin { value: LAZY_SCROLL_MARGIN, percent: false }; 4];
    let kept = Default::default();
    let mut due = loads;
    let arena = crate::dom::realm(scope, cid);
    due.retain(|&el| arena.get(el).is_some_and(|n| n.realm == cid));
    due.retain(|&el| crate::intersection::observe_in_top_viewport(scope, el, &NO_MARGIN, &margin, &[0.0], &kept).is_some_and(|(seen, _)| seen.intersection.is_some()));
    due
}
// __dom.lazyLoadsPending() -> whether one of the calling realm's document has (`lazy_pending`), or an image of it whose
// `sizes` is `auto` may have another width: what the rendering update asks before it lays out to resume one (dom-nodes.js
// `resumeLazyLoads`).
fn lazy_pending(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    rv.set_bool(arena.lazy_pending(Some(cid)) || arena.auto_sized(cid));
}
// __dom.imageLazyResume(host) — at the rendering update, its layout current: the lazy load intersection observer's steps
// for the calling realm's lazy images — each due now (`lazy_due`) its fetch made (`resume`); one gone, or whose request a
// later one aborted, forgotten.
fn lazy_resume(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let cid = crate::dom::realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let mut lazy = std::mem::take(&mut arena.lazy_images);
    lazy.retain(|&(el, load)| arena.get(el).is_some() && arena.image(el).is_some_and(|r| r.live(load)));
    let waiting = lazy.iter().map(|&(el, _)| el).collect();
    arena.lazy_images = lazy;
    for el in lazy_due(scope, cid, waiting) {
        resume(scope, cid, el, host);
    }
}

// What an element task of an image's carries out (`run_task`): a request's response landed — its data shown, its `load`
// or its `error` fired — an entry of the list of available images taken (its URL set, its `load` fired), a source that
// failed before any request (its `error`), or a request whose document's abort cancelled its fetch (broken, no event).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Task {
    Landed = 0,
    Available = 1,
    Error = 2,
    Cancelled = 3,
}

// Request `load` of the element `id` — current or pending — landed with what its response came to, its element task
// queued `due` ms from now: whether it was live still (no later request aborted it).
fn land(scope: &mut v8::PinScope<'_, '_>, id: NodeId, load: u32, landed: Landed, due: f64) -> bool {
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(r) = arena.images.get_mut(&id) else { return false };
    let current = r.current.id == load;
    let Some(request) = r.request_mut(load) else { return false };
    // (…a broken current request's `decode()`s rejected as it is known, ahead of its `error`: Chrome and Firefox, `i7`)
    let rejects = current && matches!(landed, Landed::Broken);
    request.landed = Some(landed);
    if rejects {
        let el = crate::dom::node_value(scope, Some(id));
        settle_decodes(scope, el, false, "");
    }
    let gate = queue_task(scope, id, load, Task::Landed, due);
    let arena = &mut crate::dom::dom(scope).arena;
    let cid = arena.get(id).map_or(0, |n| n.realm);
    if let Some(request) = arena.images.get_mut(&id).and_then(|r| r.request_mut(load)) {
        request.gate = gate.map(|g| (cid, g));
    }
    true
}
// The image coming numbered `coming` landed for every request waiting for it, each its element task queued `due` ms from
// now — and, until they run, for those that join it.
fn land_coming(scope: &mut v8::PinScope<'_, '_>, coming: u32, landed: Landed, due: f64) {
    let arena = &mut crate::dom::dom(scope).arena;
    let waiting: Vec<(NodeId, u32)> = arena.waiting_for(coming).collect();
    let at = arena.event_loop.now() + due;
    if matches!(landed, Landed::Broken) && arena.coming_images.all.get(&coming).is_some_and(|c| c.url.is_none()) {
        for (node, load) in &waiting {
            if let Some(request) = arena.images.get_mut(node).and_then(|r| r.request_mut(*load)) {
                request.refused = true;
            }
        }
    }
    match arena.coming_images.all.get_mut(&coming).filter(|c| c.url.is_some() && (c.css || !waiting.is_empty())) {
        Some(c) => c.landed = Some((landed.clone(), at)),
        None => drop(arena.coming_images.remove(coming)),
    }
    if waiting.is_empty() && arena.coming_images.all.contains_key(&coming) {
        queue_css_landing(scope, coming, due);
    }
    for (node, load) in waiting {
        land(scope, node, load, landed.clone(), due);
    }
}
// …for CSS alone, no image element waiting for it any more: the task of its landing queued `due` ms from now, but for an
// element's that comes to wait for it meanwhile, whose own may be the first — its document's load waiting for it, as for an
// element's (`queue_task`): the document that names it, whose `<img>` may have gone into another since.
fn queue_css_landing(scope: &mut v8::PinScope<'_, '_>, coming: u32, due: f64) {
    let arena = &crate::dom::dom(scope).arena;
    let Some(realm) = arena.coming_images.all.get(&coming).map(|c| c.realm) else { return };
    let Some(context) = crate::dom::dom(scope).realm_contexts.get(&realm).cloned() else { return };
    let context = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context);
    let data = v8::Integer::new_from_unsigned(scope, coming).into();
    let Some(step) = v8::Function::builder(run_css_landing).data(data).build(scope) else { return };
    let (none, due) = (v8::null(scope).into(), v8::Number::new(scope, due).into());
    let gate = crate::dom::call_host_step(scope, "loadGateTask", &[none, step.into(), due]).and_then(|gate| gate.uint32_value(scope));
    if let Some(c) = crate::dom::dom(scope).arena.coming_images.all.get_mut(&coming) {
        c.gate = gate;
    }
}
// …`image` (none for none) of a slow server's, which CSS alone names, coming: landing `took` ms after its request began, its entry
// (`entries`: `Entry::Named`) filed then — an element that asks for it meanwhile waiting for this one (Chrome 159 and
// Firefox 162: one request, one entry, 2026-12-29).
pub(crate) fn css_image_coming(
    scope: &mut v8::PinScope<'_, '_>,
    host: v8::Local<'_, v8::Function>,
    (realm, mode, url): (i32, Mode, String),
    image: Option<crate::image_decode::Bitmap>,
    (tainted, fresh_until): (bool, f64),
    entries: Option<[v8::Global<v8::Value>; 2]>,
    took: f64,
) {
    let landed = image.map_or(Landed::Broken, |b| Landed::Image(Data { fresh_until, ..data_of(scope, b, tainted) }));
    let host = v8::Global::new(scope, host);
    let filing = entries.map(|entries| Filing { host, entry: Entry::Named(entries) });
    let arena = &mut crate::dom::dom(scope).arena;
    let landed = Some((landed, arena.event_loop.now() + took));
    let coming = arena.coming_images.add(Coming { realm, mode, url: Some(url), loads: Vec::new(), landed, filing, css: true, gate: None });
    queue_css_landing(scope, coming, took);
}
fn run_css_landing(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let coming = args.data().uint32_value(scope).unwrap_or(0);
    let _ = settle_coming(scope, coming);
}
// The image coming numbered `coming`, which has landed, coming no more, as the first task of its landing runs: its entry
// filed, and what it came to in the list of available images and in what CSS shows — or broken, which another request asks
// for again.
fn settle_coming(scope: &mut v8::PinScope<'_, '_>, coming: u32) -> Result<(), crate::font_files::Terminated> {
    let Some(Coming { realm, mode, url: Some(url), loads, landed, filing, css, .. }) = crate::dom::dom(scope).arena.coming_images.remove(coming) else { return Ok(()) };
    if let Some(Filing { host, entry }) = filing {
        let host = v8::Local::new(scope, host);
        match (entry, loads.first()) {
            (Entry::Named([arrived, _]), _) => crate::subresource_obtain::file_described(scope, host, arrived)?,
            (Entry::Element { record, src, start }, Some(load)) => {
                let record = record.map(|r| v8::Local::new(scope, r));
                crate::subresource_obtain::file_image(scope, host, load.node, &src, start, record)?;
            }
            (Entry::Element { .. }, None) => {}
        }
    }
    if let Some((Landed::Image(data), _)) = landed {
        if css {
            show_in_css(scope, realm, mode, url.clone(), &data);
        }
        obtained(scope, realm, mode, url, data);
    }
    Ok(())
}
// …with an image decoded here (`decoded`: none for none), `tainted` its response's CORS-cross-origin, `due` ms from now.
pub(crate) fn land_decoded(scope: &mut v8::PinScope<'_, '_>, coming: u32, decoded: Option<crate::image_decode::Bitmap>, tainted: bool, due: f64) {
    if !crate::dom::dom(scope).arena.image_awaited(coming) {
        return;
    }
    let landed = match decoded {
        None => Landed::Broken,
        Some(b) => Landed::Image(data_of(scope, b, tainted)),
    };
    land_coming(scope, coming, landed, due);
}
fn data_of(scope: &mut v8::PinScope<'_, '_>, b: crate::image_decode::Bitmap, tainted: bool) -> Data {
    let bitmap = if b.rgba.is_empty() {
        None
    } else {
        let srgb = crate::dom::u8_clamped_array(scope, b.rgba);
        let p3 = b.rgba_p3.map(|p| crate::dom::u8_clamped_array(scope, p));
        Pixels::of(scope, srgb).map(|srgb| Bitmap { srgb, p3: p3.and_then(|p| Pixels::of(scope, p)), display_p3: b.display_p3 })
    };
    Data { size: [b.width, b.height], orientation: b.orientation, tainted, natural: Some(b.natural), fresh_until: 0.0, bitmap, vector: b.vector }
}
// The image an `<object>` or an `<embed>` shows (plugins.rs) become `image`, none for none: no request of the element's, but
// kept as one's data, which the painter draws.
pub(crate) fn show_plugin_image(scope: &mut v8::PinScope<'_, '_>, id: NodeId, image: Option<crate::image_decode::Bitmap>) {
    let Some(image) = image else {
        crate::dom::dom(scope).arena.images.remove(&id);
        return;
    };
    let data = data_of(scope, image, false);
    let request = crate::dom::dom(scope).arena.image_mut(id);
    (request.current.state, request.current.data) = (State::Complete, Some(data));
}
// What the host decoder's record `r` (a host load's) came to: `{width, height, pixels[, pixelsP3, colorSpace], natural,
// orientation, tainted}` for an image, `{svg, …}` for an SVG one, its document, `{noPixels, …}` for one with none — no area (an SVG whose width or height is 0), or
// data corrupt past the header that gave its size — and null, `{broken}` (no image in what was fetched) or `{unsupported}`
// (a scheme the host fetches nothing of: Chrome's `error`) for none.
fn landed_of(scope: &mut v8::PinScope<'_, '_>, r: Option<v8::Local<'_, v8::Object>>) -> Landed {
    use crate::dom::member;
    fn field<'s>(scope: &mut v8::PinScope<'s, '_>, r: Option<v8::Local<'_, v8::Object>>, k: &str) -> Option<v8::Local<'s, v8::Value>> {
        r.and_then(|r| member(scope, r, k))
    }
    // (…a flag by its truthiness, as the record's producers' JS reads it)
    let flag = |scope: &mut v8::PinScope<'_, '_>, k: &str| field(scope, r, k).is_some_and(|v| v.boolean_value(scope));
    let number = |scope: &mut v8::PinScope<'_, '_>, k: &str| field(scope, r, k).and_then(|v| v.uint32_value(scope)).unwrap_or(0);
    let pixels = field(scope, r, "pixels");
    let no_pixels = flag(scope, "noPixels");
    let svg = field(scope, r, "svg").filter(|v| v.is_string()).map(|v| v.to_rust_string_lossy(scope));
    let image = r.is_some() && !flag(scope, "broken") && !flag(scope, "unsupported") && (no_pixels || pixels.is_some() || svg.is_some());
    if image {
        let display_p3 = field(scope, r, "colorSpace").is_some_and(|v| v.to_rust_string_lossy(scope) == "display-p3");
        let p3 = field(scope, r, "pixelsP3");
        let bitmap = pixels
            .filter(|_| !no_pixels)
            .and_then(|p| Pixels::of(scope, p))
            .map(|srgb| Bitmap { srgb, p3: p3.and_then(|p| Pixels::of(scope, p)), display_p3 });
        // (…an Array of the host's, a Float64Array of a decode's: read by index either way)
        let natural = field(scope, r, "natural").and_then(|n| v8::Local::<v8::Object>::try_from(n).ok()).map(|n| {
            let [w, h, vw, vh] = [0, 1, 2, 3].map(|k| n.get_index(scope, k).and_then(|v| v.number_value(scope)).filter(|v| v.is_finite()));
            NaturalSize { width: w, height: h, view_box: vw.zip(vh) }
        });
        let vector = svg.zip(natural).map(|(source, natural)| Vector::of(source, natural));
        let size = [number(scope, "width"), number(scope, "height")];
        let fresh_until = field(scope, r, "freshUntil").and_then(|v| v.number_value(scope)).unwrap_or(0.0);
        Landed::Image(Data { size, orientation: number(scope, "orientation") as u8, tainted: flag(scope, "tainted"), natural, fresh_until, bitmap, vector })
    } else {
        Landed::Broken
    }
}

// An element task of the image `id`'s for request `load` queued `due` ms from now (HTML "queue an element task on the DOM
// manipulation task source"), its document's load waiting for it (a load gate, whose due a visit steps the event loop to:
// frame_navigation.rs `loadDueIn`).
// …its gate's number (none for a plain task: a lazily loaded one's, and a cancelled one's, its document's abort delaying the load
// by none of its fetches).
fn queue_task(scope: &mut v8::PinScope<'_, '_>, id: NodeId, load: u32, task: Task, due: f64) -> Option<u32> {
    let el = crate::dom::node_value(scope, Some(id));
    let (n, t) = (v8::Integer::new_from_unsigned(scope, load).into(), v8::Integer::new_from_unsigned(scope, task as u32).into());
    let data = v8::Array::new_with_elements(scope, &[el, n, t]);
    let step = v8::Function::builder(run_task).data(data.into()).build(scope)?;
    let lazy = crate::dom::dom(scope).arena.image(id).and_then(|r| r.request(load)).is_some_and(|r| r.lazy);
    if lazy || task == Task::Cancelled {
        crate::timers::queue_task_in(scope, step, due);
        return None;
    }
    let due = v8::Number::new(scope, due.max(0.0)).into();
    crate::dom::call_host_step(scope, "loadGateTask", &[el, step.into(), due])?.uint32_value(scope)
}
fn run_task(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(data) = v8::Local::<v8::Array>::try_from(args.data()) else { return };
    let [el, n, t] = [0, 1, 2].map(|i| data.get_index(scope, i).unwrap_or_else(|| v8::undefined(scope).into()));
    let Some(id) = element(scope, el) else { return };
    let load = n.uint32_value(scope).unwrap_or(0);
    let t = t.uint32_value(scope).unwrap_or(0);
    let Some(task) = [Task::Landed, Task::Available, Task::Error, Task::Cancelled].into_iter().find(|&k| k as u32 == t) else { return };
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(r) = arena.images.get_mut(&id).filter(|r| r.live(load)) else { return };
    let quiet = r.request(load).is_some_and(|r| r.reacting);
    let loaded = match task {
        Task::Available => true,
        Task::Error => false,
        Task::Cancelled => {
            if r.pending.as_ref().is_some_and(|p| p.id == load) {
                r.pending = None;
            } else {
                r.current.state = State::Broken;
            }
            settle_decodes(scope, el, false, "");
            return;
        }
        Task::Landed => {
            // (…a pending one upgraded to the current request: the old one's data dropped for its)
            if r.pending.as_ref().is_some_and(|p| p.id == load) {
                r.current = r.pending.take().expect("a pending request found above");
            }
            let Some(landed) = r.current.landed.take() else { return };
            let (asked, url) = (r.current.key.map(|mode| (r.current.asked.0, mode)), r.current.url.clone());
            // (…by the first of its requests whose task runs: an earlier one may have been given up since)
            if let Some(coming) = asked.and_then(|(realm, mode)| arena.coming_images.landed_at(realm, mode, &url)) {
                if settle_coming(scope, coming).is_err() {
                    return;
                }
            }
            let arena = &mut crate::dom::dom(scope).arena;
            let Some(r) = arena.images.get_mut(&id).filter(|r| r.current.id == load) else { return };
            let data = match landed {
                Landed::Image(data) => {
                    r.current.state = State::Complete;
                    Some(data.viewed(&url))
                }
                Landed::Broken => {
                    r.current.state = State::Broken;
                    None
                }
            };
            r.current.data = data.clone();
            if let Some(mode) = r.current.key {
                let url = r.current.url.clone();
                let realm = arena.get(id).map_or(0, |n| n.realm);
                // (…of its document's now, where it was adopted since)
                if let Some(data) = &data {
                    obtained(scope, realm, mode, url, data.clone());
                }
            }
            let arena = &mut crate::dom::dom(scope).arena;
            arena.show(id, data.as_ref());
            data.is_some()
        }
    };
    // (…a poster frame's no event of its video's: HTML's steps fire none; nor a `<feImage>`'s, which is none of SVG 2's
    // "structurally external elements": Chrome 159, where Firefox 162 fires them)
    let n = crate::dom::dom(scope).arena.get(id);
    if n.is_some_and(|n| kind_of(n) == Some(Kind::Poster) || &*n.local_name == "feImage") {
        return;
    }
    settle_decodes(scope, el, loaded, "");
    if quiet && !loaded {
        return;
    }
    let ty = v8::String::new(scope, if loaded { "load" } else { "error" }).map_or_else(|| v8::undefined(scope).into(), Into::into);
    let no = v8::Boolean::new(scope, false).into();
    crate::dom::call_host_step(scope, "fireSimpleEvent", &[el, ty, no]);
}
// (…the `decode()`s waiting on the element's current request: resolved where it loaded, rejected where it did not — but
// those of the image of the URL `kept`, '' for none, which wait on)
fn settle_decodes(scope: &mut v8::PinScope<'_, '_>, el: v8::Local<'_, v8::Value>, loaded: bool, kept: &str) {
    let loaded = v8::Boolean::new(scope, loaded).into();
    let kept = v8::String::new(scope, kept).map_or_else(|| v8::undefined(scope).into(), Into::into);
    crate::dom::call_host_step(scope, "settleImageDecodes", &[el, loaded, kept]);
}

// __dom.imageFetchesStop() -> how many requests of the calling realm's document's images its abort cancelled (HTML "abort
// a document": "cancel any instance of the fetch algorithm in the context of document, discarding any tasks queued for
// them") — each the host is fetching, or a service worker is asked for, or whose response's task is still to run — its response landing into nothing,
// delaying the load no more, broken on an element task with no event, as Firefox has it, where Chrome fires `error`. An
// instance whose stable state has not come has made no request yet: it goes on to its `load` or its `error` as it would —
// Chrome and Firefox, with a real image, for an `src` set, a node inserted or a `document.write` in the same task as the
// `stop()` (rvfn x_real_*, 2026-11-06). (…and what its `<use>`s, its links and its media elements fetch:
// subresource_obtain.rs `landings_stop`)
fn fetches_stop(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let arena = &mut crate::dom::dom(scope).arena;
    let mut coming: Vec<u32> = arena.coming_images.all.iter().filter(|(_, c)| c.realm == cid).map(|(&id, _)| id).collect();
    coming.sort_unstable();
    let unanswered = coming.iter().filter(|id| arena.coming_images.all.get(id).is_some_and(|c| c.landed.is_none()));
    let mut stopped: Vec<(NodeId, u32)> = unanswered.flat_map(|&id| arena.waiting_for(id)).collect();
    for id in coming {
        let was = crate::dom::dom(scope).arena.coming_images.remove(id);
        abort_fetch(scope, cid, id, was);
        crate::subresource_obtain::drop_image_request(scope, cid, id, true);
    }
    let arena = &mut crate::dom::dom(scope).arena;
    let ours: Vec<NodeId> = arena.images.keys().copied().filter(|&id| arena.get(id).is_some_and(|n| n.realm == cid)).collect();
    for id in ours {
        let Some(r) = arena.images.get_mut(&id) else { continue };
        for request in std::iter::once(&mut r.current).chain(r.pending.as_mut()) {
            if request.landed.take().is_some() {
                stopped.push((id, request.id));
            }
        }
    }
    stopped.retain(|&(id, load)| arena.image_request_live(id, load));
    let uses = crate::subresource_obtain::landings_stop(scope, cid);
    rv.set_uint32((stopped.len() + uses) as u32);
    for (id, load) in stopped {
        queue_task(scope, id, load, Task::Cancelled, 0.0);
    }
}

impl crate::dom::RealmArena {
    // HTML's `complete` of the image element `id`: no `src` and no `srcset`, or no `srcset` and an empty `src`, or the current
    // request completely available or broken with none pending — and no instance of "update the image data" awaiting its
    // stable state, which makes the request that is pending: false at once after an `src` is set (WPT
    // the-img-element/img.complete "async pending request test"; Chrome and Firefox, csim-bench img13 `i3`).
    fn image_complete(&self, id: NodeId) -> bool {
        let sourceless = self.get(id).is_some_and(|n| n.plain_attr("srcset").is_none() && n.plain_attr("src").is_none_or(str::is_empty));
        sourceless
            || self.image(id).is_some_and(|r| r.stable == r.update && r.pending.as_ref().map_or(r.current.refused || r.current.state != State::Unavailable, |p| p.refused))
    }
}
// __dom.imageComplete(img) -> `image_complete`, or the image it shows is the one an update awaited selects again (moved into a
// `<picture>`, say): HTML's `complete` asks about no update, and Chrome 159 has it so; Firefox 162 only for one `innerHTML`
// makes. True too of one with nothing coming in a document not fully active, which loads none — a DOMParser's, template
// contents', a removed frame's, whose fetches went with it — where HTML's request is unavailable (Chrome 159 and Firefox
// 162, 2026-12-28).
fn complete_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = element(scope, args.get(0)) else { return rv.set_bool(false) };
    let complete = crate::dom::dom(scope).arena.image_complete(id) || selects_the_shown_again(scope, id) || nothing_comes(scope, id);
    rv.set_bool(complete);
}
fn nothing_comes(scope: &mut v8::PinScope<'_, '_>, id: NodeId) -> bool {
    let doc = crate::dom::node_document(scope, id);
    let arena = &crate::dom::dom(scope).arena;
    let comes = |r: &Request| arena.coming_of(id, r).is_some();
    if arena.image(id).is_some_and(|r| comes(&r.current) || r.pending.as_ref().is_some_and(comes)) {
        return false;
    }
    !doc.is_some_and(|doc| arena.document_fully_active(doc))
}
fn selects_the_shown_again(scope: &mut v8::PinScope<'_, '_>, id: NodeId) -> bool {
    let arena = &crate::dom::dom(scope).arena;
    let shown = arena.image(id).filter(|r| r.pending.is_none() && r.current.state == State::Complete).map(|r| (r.current.url.clone(), r.current.key));
    let Some((shown, key)) = shown.filter(|_| uses_srcset_or_picture(arena, id)) else { return false };
    let (Some(cid), Some(doc)) = (arena.get(id).map(|n| n.realm), crate::dom::node_document(scope, id)) else { return false };
    let Some((source, _)) = select_source(scope, cid, id) else { return false };
    let arena = crate::dom::realm(scope, cid);
    arena.parse_document_url(doc, &source).is_some_and(|url| url.href() == shown && list_key(arena, id, &shown) == key)
}
// __dom.imageNaturalSize(img, vertical) -> its `naturalWidth`, `naturalHeight` (`image_natural_size`).
fn natural_size_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let axis = usize::from(args.get(1).is_true());
    let size = element(scope, args.get(0)).map_or([0, 0], |id| crate::dom::dom(scope).arena.image_natural_size(id));
    rv.set_uint32(size[axis]);
}
// __dom.imageSize(img, vertical) -> the `width` / `height` member of an `<img>`, an `<input type=image>` (HTML §4.8.4.4; 0 for
// an input of another type, which has no image): an image being rendered its content box's, else the attribute's where it
// has one, else the image's. Chrome: `<img width=100 style="width:30px; padding:5px">` reads 30, the same one under `display:
// none` 100. (…not rendered, its bitmap's: Chrome and Firefox read a `2x` image's 100 there, its `naturalWidth` 50)
fn size_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_uint32(0);
    let Some(id) = element(scope, args.get(0)) else { return };
    let axis = usize::from(args.get(1).is_true());
    let arena = &crate::dom::dom(scope).arena;
    let Some(n) = arena.get(id).filter(|n| !n.is_html_named("input") || n.input_type() == "image") else { return };
    let cid = n.realm;
    // (…whether it is rendered read of its document styled as it stands: a sheet written since is fed first)
    if crate::sheet_feed::styled_realm(scope, cid).is_err() {
        return;
    }
    if crate::rendered::rendered_in(scope, cid, id, true, false) == Some(true) {
        if crate::walk_ops::lay_out_realm(scope, cid).is_err() {
            return;
        }
        if let Some(size) = crate::geometry::content_size(crate::dom::realm(scope, cid), id) {
            return rv.set_double((size[axis] + 0.5).floor());
        }
    }
    let arena = &crate::dom::dom(scope).arena;
    let attribute = arena.get(id).and_then(|n| n.plain_attr(["width", "height"][axis]));
    rv.set_double(match attribute {
        Some(written) => crate::reflect::reflected(Some(written), crate::reflect::UNSIGNED, 0.0, 0.0, 0.0),
        None => arena.image(id).and_then(|r| r.current.data.as_ref()).map_or(0.0, |data| f64::from(data.size[axis])),
    });
}
// __dom.imageDecodes(img) -> what HTML's `decode()` finds as its checks come: false, to reject, where the document is not
// fully active, or the current request is broken, or none was ever made (Chrome and Firefox: an `Image` with no source,
// csim-bench img13 `i7`); true, to resolve, where it is completely available, none pending; null where it is to land. (…a
// request whose response came to no image broken as that is known, ahead of the task that says so: rejected before its
// `error`, `i7`)
fn decodes_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(false);
    let Some(id) = element(scope, args.get(0)) else { return };
    let Some(doc) = crate::dom::node_document(scope, id) else { return };
    let arena = &crate::dom::dom(scope).arena;
    let Some(request) = arena.image(id).filter(|r| r.update > 0 && arena.document_fully_active(doc)) else { return };
    let refused = request.pending.as_ref().is_some_and(|p| p.refused);
    if refused || request.current.state == State::Broken || matches!(request.current.landed, Some(Landed::Broken)) {
        return;
    }
    if arena.image_complete(id) {
        rv.set_bool(true);
    } else {
        rv.set_null();
    }
}
// __dom.imageDecodeUrl(img) -> the URL of the image a `decode()` called now is of: its own source's, where the update that
// is to fetch it awaits its stable state (Chrome and Firefox begin that at once, a `srcset`'s or a `<picture>`'s not), else
// its current request's — '' for none.
fn decode_url(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_empty_string();
    let Some(id) = element(scope, args.get(0)) else { return };
    let Some(doc) = crate::dom::node_document(scope, id) else { return };
    let arena = &mut crate::dom::dom(scope).arena;
    let Some((current, awaits)) = arena.image(id).map(|r| (r.current.url.clone(), r.stable != r.update)) else { return };
    let source = awaits.then(|| own_source(arena, id, Kind::Img)).flatten();
    let url = source.and_then(|src| arena.parse_document_url(doc, &src)).map_or(current, |url| url.href().to_owned());
    if let Some(url) = v8::String::new(scope, &url) {
        rv.set(url.into());
    }
}
// What a draw or a pattern reads of an image element's decoded bitmap: its pixels, its Display P3 ones, whether the first
// are Display P3 values. An SVG image's are drawn the first time.
pub(crate) fn source_pixels<'s>(scope: &mut v8::PinScope<'s, '_>, id: NodeId) -> Option<(v8::Local<'s, v8::Value>, v8::Local<'s, v8::Value>, bool)> {
    let data = crate::dom::dom(scope).arena.image(id)?.current.data.as_ref()?;
    let b = match (&data.bitmap, data.vector.clone()) {
        (Some(bitmap), _) => bitmap.clone(),
        (None, Some(vector)) => {
            let pixels = vector.whole(scope, [1.0; 2])?.rgba.clone();
            let pixels = crate::dom::u8_clamped_array(scope, pixels);
            let bitmap = Bitmap { srgb: Pixels::of(scope, pixels)?, p3: None, display_p3: false };
            crate::dom::dom(scope).arena.images.get_mut(&id)?.current.data.as_mut()?.bitmap = Some(bitmap.clone());
            bitmap
        }
        _ => return None,
    };
    let p3 = match &b.p3 {
        Some(p) => p.view(scope),
        None => v8::null(scope).into(),
    };
    Some((b.srgb.view(scope), p3, b.display_p3))
}
// __dom.imageUrl(img) -> the current request's current URL — '' for none, and for one lazy loading puts off, which HTML
// gives its URL as the update selects it (Chrome 159 and Firefox 162, 2026-12-28): what `currentSrc` reads.
fn url(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = element(scope, args.get(0));
    let arena = &crate::dom::dom(scope).arena;
    let shown = id.and_then(|id| Some((id, &arena.image(id)?.current)));
    let url = shown.filter(|(id, r)| !r.lazy || !arena.lazy_images.contains(&(*id, r.id))).map(|(_, r)| r.url.clone()).unwrap_or_default();
    rv.set(v8::String::new(scope, &url).map_or_else(|| v8::undefined(scope).into(), Into::into));
}

// The image coming numbered `coming`, of `src`, begun at `start` on the page's clock, answered by the host with the record
// `r` (subresource_obtain.rs `image_from_network`, `imageFetchLand`): landed (`land_coming`) as far after it began as its
// server took — its sleeps (`slept`, which the host counts as a script fetch's: Browser#image_fetch_start), virtual ms on
// the event loop's clock from `began` (its flight's, for one that joined another document's: none of it before now) — a load
// gate whose due a visit steps to, its entry filed as it lands (`file_image`; at once for one due now). Nothing lands of one no
// request waits for any more.
pub(crate) fn land_fetched(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, coming: u32, src: &str, start: Start, r: Option<v8::Local<'_, v8::Object>>) -> Result<(), crate::font_files::Terminated> {
    let arena = &mut crate::dom::dom(scope).arena;
    if !arena.image_awaited(coming) {
        arena.coming_images.remove(coming);
        return Ok(());
    }
    let Some(el) = arena.coming_images.all.get(&coming).and_then(|c| c.loads.first()).map(|l| l.node) else { return Ok(()) };
    let clock = arena.event_loop.now();
    let began = r.and_then(|o| crate::dom::member(scope, o, "began")).and_then(|v| v.number_value(scope)).unwrap_or(clock);
    let slept = r.and_then(|o| crate::dom::member(scope, o, "slept")).and_then(|v| v.number_value(scope)).filter(|v| v.is_finite()).unwrap_or(0.0);
    let due = (began + slept - clock).max(0.0);
    if due <= 0.0 {
        crate::subresource_obtain::file_image(scope, host, el, src, start, r)?;
    } else {
        let (host, record) = (v8::Global::new(scope, host), r.map(|r| v8::Global::new(scope, r)));
        if let Some(c) = crate::dom::dom(scope).arena.coming_images.all.get_mut(&coming) {
            c.filing = Some(Filing { host, entry: Entry::Element { record, src: src.to_owned(), start } });
        }
    }
    let landed = landed_of(scope, r);
    land_coming(scope, coming, landed, due);
    Ok(())
}

// Request `load` of the image `node`'s, of realm `realm`'s document, for `url`: an image coming, numbered — which another
// request for the URL joins where it comes from the network (`network`).
pub(crate) fn begin_coming(scope: &mut v8::PinScope<'_, '_>, realm: i32, node: NodeId, load: u32, url: &str, network: bool) -> u32 {
    let loads = vec![Load::new(scope, node, load)];
    let arena = &mut crate::dom::dom(scope).arena;
    let mode = cors_mode(arena, node);
    arena.coming_images.add(Coming { realm, mode, url: network.then(|| url.to_owned()), loads, landed: None, filing: None, css: false, gate: None })
}
// Whether request `load` of the image `node`'s for `url` joins one its document, realm `realm`'s, has coming, which another
// image waits for still: landing with it, or as what it came to does.
pub(crate) fn join(scope: &mut v8::PinScope<'_, '_>, realm: i32, node: NodeId, load: u32, url: &str) -> bool {
    let arena = &crate::dom::dom(scope).arena;
    let Some(coming) = arena.coming_images.at(realm, cors_mode(arena, node), url).filter(|&coming| arena.image_awaited(coming)) else { return false };
    let joined = Load::new(scope, node, load);
    let arena = &mut crate::dom::dom(scope).arena;
    let now = arena.event_loop.now();
    let Some(c) = arena.coming_images.all.get_mut(&coming) else { return false };
    c.loads.push(joined);
    if let Some((landed, due)) = c.landed.clone() {
        land(scope, node, load, landed, (due - now).max(0.0));
    }
    true
}

// The host fetches the image coming numbered `coming` — of realm `realm`'s making — on a thread of its own, as host
// request `id`, `src` begun at `start` on the page's clock (`HostFetch`), its result handed back to the realm that began
// it (`imageFetchLand`).
pub(crate) fn begin_host_fetch(scope: &mut v8::PinScope<'_, '_>, realm: i32, id: u32, coming: u32, src: &str, start: Start) {
    crate::dom::dom(scope).arena.image_fetches.insert(id, HostFetch { realm, coming, src: src.to_owned(), start });
}
// __dom.imageFetchLand(id, r, host) -> whether the host's request `id` was one the calling realm began (the host offers it
// to each realm in turn): its record `r` landed (`land_fetched`).
fn fetch_land(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = crate::dom::realm_id(scope);
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(2)) else { return rv.set_bool(false) };
    let arena = &mut crate::dom::dom(scope).arena;
    if arena.image_fetches.get(&id).is_none_or(|f| f.realm != cid) {
        return rv.set_bool(false);
    }
    let HostFetch { coming, src, start, .. } = arena.image_fetches.remove(&id).expect("a fetch found above");
    rv.set_bool(true);
    let r = v8::Local::<v8::Object>::try_from(args.get(1)).ok();
    let _ = land_fetched(scope, host, coming, &src, start, r);
}
// __dom.imagesAwaitStable() -> whether an image of the calling realm's document awaits the stable state that makes its
// request, which is then to delay the document's load: what a load let go before then waits for (bridge.entry.js
// `framesRemoved`).
fn await_stable(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    rv.set_bool(arena.images.iter().any(|(&id, r)| r.stable != r.update && arena.get(id).is_some_and(|n| n.realm == cid)));
}
// __dom.imageFetchAwaited(id) -> whether anything waits still for what the host's request `id` obtains: false once its image
// was aborted, or its page left.
fn fetch_awaited(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let arena = &crate::dom::dom(scope).arena;
    rv.set_bool(arena.image_fetches.get(&id).is_some_and(|f| arena.image_awaited(f.coming)));
}
// __dom.imageFetchRealm(id) -> the realm that began the host's request `id` — the one to hand its result to — or -1 for
// none (a request of a realm gone, or of a page left).
fn fetch_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    rv.set_int32(crate::dom::dom(scope).arena.image_fetches.get(&id).map_or(-1, |f| f.realm));
}
