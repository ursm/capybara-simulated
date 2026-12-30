// The external documents the page references a piece of (SVG 2 §5.6, §3.1: `sprite.svg#icon`), a `<use>` or a property's `url()` —
// a clip, a mask, a filter, a marker, a paint server, an `offset-path` (rendered.rs `note_css_documents`) — each by the URL it was
// fetched from: a document in an arena and with a style engine of its own (svg_image.rs `Styled`), so that its style sheets apply
// to what is in it and the page's do not (§5.6.1; Chrome, where Firefox has the page's do to a `<use>`'s). What an instance a
// `<use>` makes of it holds is the page's to fetch (`sprite_wants`): its `<image>`s, and the documents its own `<use>`s reference.
// Its text is set in the system's faces.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::dom::{NodeData, NodeId, RealmArena};
use crate::image_decode::Bitmap;
use crate::style::StyleEngine;
use crate::svg_geometry as geometry;
use crate::svg_image::{parsed, Styled};

// The image an `<image>` of a document shown apart from any page shows, and whether it taints a canvas.
#[derive(Clone)]
pub(crate) struct Held {
    pub(crate) bitmap: Arc<Bitmap>,
    pub(crate) tainted: bool,
}

// What a document knows of others: a page's, every one its `<use>`s lead to (`own`); one of those, the page's (`of`), and whether it
// was asked for with CORS — and one shown apart, its own images (`held`).
#[derive(Default)]
pub(crate) struct Sprites {
    own: Rc<Shelf>,
    of: Option<Weak<Shelf>>,
    cors: bool,
    pub(crate) held: Option<FxHashMap<NodeId, Held>>,
}
#[derive(Default)]
struct Shelf {
    documents: RefCell<FxHashMap<Asked, Rc<Sprite>>>,
    images: RefCell<FxHashMap<String, Held>>,
    // The page's `<use>`s of a document not obtained yet, or that leads on to others.
    users: RefCell<FxHashSet<NodeId>>,
    // The references being followed, none of which is in itself.
    followed: RefCell<Vec<Reference>>,
}
// A document as it is asked for: its URL, and whether with CORS. What a request of the one mode obtains is none of the other's, which
// a redirect may refuse and the server answer otherwise.
pub(crate) type Asked = (String, bool);
// A document's URL, and the fragment that names a piece of it.
type Reference = (String, Option<String>);
// What asks for a document, which says how: a `<use>`'s of its own origin alone; a filter's
// so, or a `data:` URL's (Filter Effects 1 §12 asks "same-origin"; Chrome and Firefox) — and any other resource's another
// origin's too that let it be read, asked for with CORS (CSS Masking 1 §5.1, SVG 2 §3.1; Chrome, Firefox its own origin's alone).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum AskedFor {
    Use,
    SameOrigin,
    Cors,
}
struct Sprite {
    source: String,
    // Whether anything in it may be fetched.
    leads_on: bool,
    // …made as it is asked of, for the viewport its viewport units are of, one for each place it is asked of at once — in the
    // instance of another it leads to: None for one that is no SVG document.
    made: RefCell<Vec<([f64; 2], Option<Styled>)>>,
}
impl Sprite {
    fn of(source: &str) -> Rc<Sprite> {
        let source = source.trim_start_matches('\u{feff}').to_owned();
        let leads_on = source.contains("image") || source.contains("use");
        Rc::new(Sprite { source, leads_on, made: RefCell::default() })
    }
}
impl Sprites {
    fn shelf(&self) -> Option<Rc<Shelf>> {
        match &self.of {
            Some(of) => of.upgrade(),
            None => Some(self.own.clone()),
        }
    }
}
struct Following<'a>(&'a Shelf);
impl Following<'_> {
    fn of(shelf: &Shelf, reference: Reference) -> Following<'_> {
        shelf.followed.borrow_mut().push(reference);
        Following(shelf)
    }
}
impl Drop for Following<'_> {
    fn drop(&mut self) {
        self.0.followed.borrow_mut().pop();
    }
}
impl Shelf {
    fn make(self: &Rc<Shelf>, sprite: &Sprite, (url, cors): &Asked, viewport: [f64; 2]) -> Option<Styled> {
        let images = self.images.borrow();
        let held = |href: &str| images.get(ada_url::Url::parse(href.trim(), Some(url)).ok()?.href()).cloned();
        // (…in a viewport of no size, which its media queries go by: Chrome and Firefox)
        let mut styled = Styled::showing(&parsed(&sprite.source)?, &[], [0.0; 2], held);
        styled.size_viewport_units(viewport);
        styled.arena.location.set_url(url);
        styled.arena.sprites.of = Some(Rc::downgrade(self));
        styled.arena.sprites.cors = *cors;
        Some(styled)
    }
}

// What an instance leads to: a document, or an image with its `crossorigin`.
pub(crate) enum Wanted {
    Document(String),
    Image(String, Option<String>),
}
#[derive(Default)]
struct Wants {
    all: Vec<Wanted>,
    // …of these pieces of documents.
    of: FxHashSet<Reference>,
}

impl RealmArena {
    // Whether it is that of an external document.
    pub(crate) fn is_sprite(&self) -> bool {
        self.sprites.of.is_some()
    }
    // …as which document it was asked for.
    pub(crate) fn asked_as(&self) -> Asked {
        (self.location.href().to_owned(), self.sprites.cors)
    }
    // The external document `asked` for obtained: what is drawn of it drawn anew.
    pub(crate) fn sprite_obtained(&mut self, asked: Asked, source: &str) {
        let naming = self.css_images.get_mut().naming.remove(&asked).unwrap_or_default();
        self.sprites.own.documents.borrow_mut().insert(asked, Sprite::of(source));
        self.restyled_by_image(naming);
        self.sprites_changed();
    }
    // Whether the external document `asked` for was obtained.
    pub(crate) fn has_document(&self, asked: &Asked) -> bool {
        self.sprites.own.documents.borrow().contains_key(asked)
    }
    // …and an `<image>` in one, `url`.
    pub(crate) fn sprite_image_obtained(&mut self, url: String, bytes: &[u8]) {
        let crate::image_decode::Decoded::Bitmap(bitmap) = crate::image_decode::decode(bytes, None) else { return };
        let tainted = ada_url::Url::parse(&url, None).is_ok_and(|url| url.protocol().starts_with("http") && url.origin() != self.location.origin());
        let bitmap = bitmap.viewed(&url);
        self.sprites.own.images.borrow_mut().insert(url, Held { bitmap: bitmap.into(), tainted });
        for sprite in self.sprites.own.documents.borrow().values().filter(|sprite| sprite.leads_on) {
            sprite.made.borrow_mut().clear();
        }
        self.sprites_changed();
    }
    fn sprites_changed(&mut self) {
        for id in self.sprite_users() {
            self.replaced_resized(id);
        }
    }
    // The page's `<use>`s that what is obtained may change, or lead on.
    pub(crate) fn sprite_users(&self) -> Vec<NodeId> {
        let mut users = self.sprites.own.users.borrow_mut();
        users.retain(|&id| self.get(id).is_some());
        let mut users: Vec<NodeId> = users.iter().copied().collect();
        users.sort_by_key(|id| id.to_f64() as u64);
        users
    }
    // Whether all there is to fetch for the page's `<use>` `id` is the document `url`, obtained already.
    pub(crate) fn sprite_leads_nowhere(&self, id: NodeId, url: &str) -> bool {
        let settled = self.sprites.own.documents.borrow().get(&(url.to_owned(), false)).is_some_and(|sprite| !sprite.leads_on);
        if settled {
            self.sprites.own.users.borrow_mut().remove(&id);
        }
        settled
    }
    // What the instance of the page's `<use>` `id` needs: the document it references, the
    // `<image>`s in it, whatever they are hidden by, and what the `<use>`s in it need alike (Chrome; Firefox fetches the
    // documents of every `<use>` in a document it obtained). Not those of a pattern's or a mask's, nor a `<feImage>`'s (Firefox;
    // Chrome fetches them, and draws nothing of them).
    pub(crate) fn sprite_wants(&self, id: NodeId) -> Vec<Wanted> {
        let mut wants = Wants::default();
        self.gather_wants(id, &mut wants, &mut FxHashSet::default());
        let mut users = self.sprites.own.users.borrow_mut();
        if wants.all.is_empty() { users.remove(&id) } else { users.insert(id) };
        wants.all
    }
    // …those of `id` and all it holds, `seen` the elements of its document referenced already.
    fn gather_wants(&self, id: NodeId, wants: &mut Wants, seen: &mut FxHashSet<NodeId>) {
        let Some(n) = self.get(id).filter(|n| geometry::is_svg(n)) else { return };
        match &*n.local_name {
            "image" => {
                if let Some(url) = self.reference_url(id, n).filter(|url| url.protocol() != "data:") {
                    wants.all.push(Wanted::Image(url.href().to_owned(), n.plain_attr("crossorigin").map(str::to_owned)));
                }
            }
            "use" => match geometry::use_target(self, id, n) {
                Some(target) => {
                    if self.is_sprite() && seen.insert(target) {
                        self.gather_wants(target, wants, seen);
                    }
                }
                None => {
                    let Some(reference) = self.sprite_reference(id, n).filter(|reference| !wants.of.contains(reference)) else { return };
                    wants.all.push(Wanted::Document(reference.0.clone()));
                    wants.of.insert(reference);
                    self.in_sprite_styled(id, n, true, |styled, target| styled.arena.gather_wants(target, wants, &mut FxHashSet::default()));
                }
            },
            _ => {}
        }
        for &child in n.children.iter() {
            crate::deep_stack::on_deep_stack(|| self.gather_wants(child, wants, seen));
        }
    }
    // The URL the `href` of `id` is, None where it is empty or a fragment alone.
    fn reference_url(&self, id: NodeId, n: &NodeData) -> Option<ada_url::Url> {
        let href = n.svg_href().map(str::trim).filter(|href| !href.is_empty() && !href.starts_with('#'))?;
        let doc = self.shadow_including_root(id);
        let fallback = self.document_url(doc, true);
        let base = crate::url_ops::base_element_url(self, doc, &fallback, None).and_then(|(_, base)| base);
        ada_url::Url::parse(href, Some(base.as_deref().unwrap_or(&fallback))).ok()
    }
    // …the piece of a document the `<use>` `id` references.
    fn sprite_reference(&self, id: NodeId, n: &NodeData) -> Option<Reference> {
        let mut url = self.reference_url(id, n)?;
        let fragment = url.has_hash().then(|| url.hash().trim_start_matches('#').to_owned());
        url.set_hash(None);
        Some((url.href().to_owned(), fragment))
    }
    // What `ask` answers of the element the `<use>` `id` references in another document — its root, for a URL of no fragment
    // (SVG 2 §5.6; Chrome, where Firefox draws nothing) — with that document's arena and engine: None for a reference to
    // nothing, or to a document not obtained.
    pub(crate) fn in_sprite<R>(&self, id: NodeId, n: &NodeData, ask: impl Fn(&RealmArena, &StyleEngine, NodeId) -> Option<R>) -> Option<R> {
        self.in_sprite_styled(id, n, false, |styled, target| styled.with_faces(|arena, engine, _| ask(arena, engine, target)))?
    }
    // …of the document itself, where it `leads_on` if that is asked.
    fn in_sprite_styled<R>(&self, id: NodeId, n: &NodeData, leads_on: bool, ask: impl FnOnce(&mut Styled, NodeId) -> R) -> Option<R> {
        let shelf = self.shelf_of(n)?;
        if shelf.documents.borrow().is_empty() {
            return None;
        }
        self.in_document(&shelf, self.sprite_reference(id, n)?, AskedFor::Use, leads_on, ask)
    }
    // …and of the one a property of `from`'s names by `document` and `fragment`, `asked` for so: a `data:` URL's document is there
    // as it is named.
    pub(crate) fn in_named_document<R>(&self, from: NodeId, (document, fragment): (&str, &str), asked: AskedFor, ask: impl Fn(&RealmArena, &StyleEngine, NodeId) -> Option<R>) -> Option<R> {
        let shelf = self.shelf_of(self.get(from)?)?;
        let key = (document.to_owned(), asked == AskedFor::Cors);
        if document.starts_with("data:") && !shelf.documents.borrow().contains_key(&key) {
            let (_, bytes) = crate::data_url::process(document).filter(|(mime, _)| crate::mime::is_xml(mime))?;
            shelf.documents.borrow_mut().insert(key, Sprite::of(&String::from_utf8_lossy(&bytes)));
        }
        let reference = (document.to_owned(), Some(fragment.to_owned()));
        self.in_document(&shelf, reference, asked, false, |styled, target| styled.with_faces(|arena, engine, _| ask(arena, engine, target)))?
    }
    fn shelf_of(&self, n: &NodeData) -> Option<Rc<Shelf>> {
        self.realm_state(n.realm)?.sprites.shelf()
    }
    fn in_document<R>(&self, shelf: &Rc<Shelf>, reference: Reference, asked: AskedFor, leads_on: bool, ask: impl FnOnce(&mut Styled, NodeId) -> R) -> Option<R> {
        if shelf.followed.borrow().contains(&reference) || (asked == AskedFor::Use && reference.0.starts_with("data:")) {
            return None;
        }
        let key = (reference.0.clone(), asked == AskedFor::Cors);
        let sprite = shelf.documents.borrow().get(&key).filter(|sprite| sprite.leads_on || !leads_on)?.clone();
        // (…what a `<use>` shows is the page's, and of its viewport; any other resource of one of no size: Chrome and Firefox)
        let viewport = if asked == AskedFor::Use { self.window_viewport.size() } else { [0.0; 2] };
        let spare = {
            let mut made = sprite.made.borrow_mut();
            made.retain(|(of, _)| *of == viewport || *of == [0.0; 2]);
            made.iter().position(|(of, _)| *of == viewport).map(|at| made.swap_remove(at).1)
        };
        let mut styled = spare.unwrap_or_else(|| shelf.make(&sprite, &key, viewport));
        let target = styled.as_ref().and_then(|styled| match &reference.1 {
            Some(fragment) => geometry::referenced(&styled.arena, styled.root, &format!("#{fragment}")),
            None => Some(styled.root),
        });
        let answer = styled.as_mut().zip(target).map(|(styled, target)| {
            let _following = Following::of(shelf, reference);
            ask(styled, target)
        });
        sprite.made.borrow_mut().push((viewport, styled));
        answer
    }
}
