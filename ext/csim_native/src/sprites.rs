// The external documents of the page's `<use>`s (SVG 2 §5.6, §3.1: `sprite.svg#icon`), each by the URL it was fetched from
// (subresources.rs `use_reference`: the page's own origin's alone) — a document in an arena and with a style engine of its own
// (svg_image.rs `Styled`), so that its style sheets apply to what is in it and the page's do not (§5.6.1; Chrome, where
// Firefox has the page's do). It loads nothing: an `<image>` in it draws nothing, a `<use>` in it of a third document
// neither, and its text is set in the system's faces.

use std::cell::RefCell;

use crate::dom::{NodeData, NodeId, RealmArena};
use crate::style::StyleEngine;
use crate::svg_image::{parsed, Styled};

#[derive(Default)]
pub(crate) struct Sprites(rustc_hash::FxHashMap<String, Sprite>);
struct Sprite {
    source: String,
    // …made as it is first asked of, for a viewport of the page's: none for one that is no SVG document.
    made: RefCell<Option<([f64; 2], Option<Styled>)>>,
}

impl RealmArena {
    // The external document `url`, which `el` fetched, obtained `bytes`: what is drawn of it drawn anew.
    pub(crate) fn sprite_obtained(&mut self, el: Option<NodeId>, url: String, bytes: &[u8]) {
        let source = String::from_utf8_lossy(bytes).trim_start_matches('\u{feff}').to_owned();
        self.sprites.0.insert(url, Sprite { source, made: RefCell::default() });
        if let Some(el) = el {
            self.replaced_resized(el);
        }
    }
    // What `ask` answers of the element the `<use>` `id` references in another document — its root, for a URL of no fragment
    // (SVG 2 §5.6; Chrome, where Firefox draws nothing) — with that document's arena and engine: None for a reference to
    // nothing, or to a document not obtained.
    pub(crate) fn in_sprite<R>(&self, id: NodeId, n: &NodeData, ask: impl Fn(&RealmArena, &StyleEngine, NodeId) -> Option<R>) -> Option<R> {
        let sprites = &self.realm_state(n.realm)?.sprites.0;
        if sprites.is_empty() {
            return None;
        }
        let href = n.svg_href()?.trim();
        let (document, fragment) = href.split_once('#').map_or((href, None), |(document, fragment)| (document, Some(fragment)));
        if document.is_empty() {
            return None;
        }
        let doc = self.shadow_including_root(id);
        let own = self.document_url(doc, false);
        let base = crate::url_ops::base_element_url(self, doc, &own, None).and_then(|(_, base)| base);
        let url = ada_url::Url::parse(document, Some(base.as_deref().unwrap_or(&own))).ok()?;
        let sprite = sprites.get(url.href())?;
        let viewport = self.window_viewport.size();
        let mut made = sprite.made.borrow_mut();
        let (_, styled) = match &mut *made {
            Some(made) if made.0 == viewport => made,
            made => made.insert((viewport, parsed(&sprite.source).map(|document| Styled::of(&document, &[], viewport)))),
        };
        styled.as_mut()?.with_faces(|arena, engine, root| {
            let target = match fragment {
                Some(fragment) => crate::svg_geometry::referenced(arena, root, &format!("#{fragment}"))?,
                None => root,
            };
            ask(arena, engine, target)
        })
    }
}
