// The images `content` shows (CSS Generated Content 3 §1.1): each in a box of its own — an anonymous inline replaced element
// among what else a `::before`, an `::after` or a `::marker` holds, `list-style-image`'s in a marker too (CSS Lists 3 §3.2)
// — and one alone on an element, whose contents it replaces: the element is a replaced one then, whatever it is
// (`NodeData::rendering_tag`), but one the UA draws (Chrome and Firefox).

use style::properties::ComputedValues;
use style::servo_arc::Arc;
use style::values::computed::Image;
use style::values::generics::counters::{GenericContent, GenericContentItem};

use crate::dom::{NaturalSize, NodeData, NodeId, RealmArena, IMAGE};
use crate::image_requests::{Mode, NO_CORS};

// The tag HTML's rendering rules know such a box by.
pub(crate) const TAG: &str = "::image";

// An image of a generated box: which of its `content`'s items, or the `list-style-image` of its marker's item.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Item {
    Content(usize),
    ListStyle,
}
// What a generated box holds: its text, and the images in it, each by where in the text it stands.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Contents {
    pub(crate) text: Vec<u16>,
    pub(crate) images: Vec<(usize, Item)>,
}
impl Contents {
    pub(crate) fn text(text: Vec<u16>) -> Contents {
        Contents { text, images: Vec::new() }
    }
    // The marker of a `list-style-image`: "an anonymous inline replaced element …, followed by a text sequence consisting of a
    // single space".
    pub(crate) fn list_image() -> Contents {
        Contents { text: vec![0x20], images: vec![(0, Item::ListStyle)] }
    }
    pub(crate) fn write(&mut self, text: &str) {
        self.text.extend(text.encode_utf16());
    }
    pub(crate) fn image(&mut self, item: usize) {
        self.images.push((self.text.len(), Item::Content(item)));
    }
}
// The box of such an image as the walk made it: the style the image is a value of, and its own — what it inherits from the
// generated box, `around`.
pub(crate) struct ImageBox {
    pub(crate) item: Item,
    pub(crate) of: Arc<ComputedValues>,
    pub(crate) around: Arc<ComputedValues>,
    pub(crate) style: Arc<ComputedValues>,
}

// The one image that is all of `style`'s `content`, its alternative text apart.
fn sole_image(style: &ComputedValues) -> Option<&Image> {
    let GenericContent::Items(content) = &style.get_counters().content else { return None };
    match &content.items[..content.alt_start.min(content.items.len())] {
        [GenericContentItem::Image(image)] => Some(image),
        _ => None,
    }
}
// Whether an element of `style` shows an image in place of its contents: not one of no box of its own, nor one the UA draws —
// a control, an option of one, a `<fieldset>`, a canvas, a frame, an `<svg>` (Chrome and Firefox; a `<video>` is replaced, as the text has any element: Chrome).
pub(crate) fn replaces(node: &NodeData, style: &ComputedValues) -> bool {
    const DRAWN: [&str; 19] = [
        "button", "input", "select", "option", "optgroup", "textarea", "fieldset", "meter", "progress", "canvas", "svg", "iframe", "frame", "frameset", "object", "embed", "audio", "br", "wbr",
    ];
    sole_image(style).is_some() && !style.get_box().clone_display().is_contents() && node.ns == web_atoms::ns!(html) && !DRAWN.contains(&&*node.local_name)
}

impl NodeData {
    // The images of a generated box, first to last: each is linked to the one before it.
    pub(crate) fn image_boxes<'a>(&'a self, arena: &'a RealmArena) -> impl Iterator<Item = NodeId> + 'a {
        let next = |n: &NodeData| n.pseudo_box(IMAGE).filter(|&at| arena.get(at).is_some());
        std::iter::successors(next(self), move |&at| next(arena.get(at)?))
    }
}
impl RealmArena {
    // The image the box `id` shows, an element's or a generated box's, as `read` reads it.
    pub(crate) fn content_image<R>(&self, id: NodeId, read: impl FnOnce(&Image) -> Option<R>) -> Option<R> {
        let boxes = self.content_images.borrow();
        let Some(image) = boxes.get(&id) else { return read(sole_image(&*crate::style::primary_style(self, id)?)?) };
        match image.item {
            Item::ListStyle => read(&image.of.get_list().list_style_image),
            Item::Content(at) => match &image.of.get_counters().content {
                GenericContent::Items(content) => match content.items.get(at)? {
                    GenericContentItem::Image(image) => read(image),
                    _ => None,
                },
                _ => None,
            },
        }
    }
    // …its natural size: None for one that has not come, or is no image.
    pub(crate) fn content_image_size(&self, id: NodeId) -> Option<NaturalSize> {
        self.content_image(id, |image| crate::paint::natural_size(self, image))
    }
    // …the size of it that sizes its box, by the `zoom` of that: none for a gradient.
    pub(crate) fn content_image_box(&self, id: NodeId) -> Option<NaturalSize> {
        let natural = self.content_image(id, |image| crate::paint::content_size(self, image))?;
        Some(natural.zoomed(self.content_image_zoom(id)))
    }
    fn content_image_zoom(&self, id: NodeId) -> f64 {
        let zoom = |style: &ComputedValues| f64::from(style.effective_zoom.value());
        match self.content_images.borrow().get(&id) {
            Some(image) => zoom(&image.style),
            None => crate::style::primary_style(self, id).map_or(1.0, |style| zoom(&style)),
        }
    }
    // The size of the box of a `list-style-image`: its own, by a default object size of 0.4em square — Firefox's, and about
    // Chrome's, half the font's ascent; CSS Lists 3 §3.3 has "1em square", which makes the item's line taller than in either.
    pub(crate) fn list_image_size(&self, id: NodeId) -> Option<[f64; 2]> {
        let em = self.content_images.borrow().get(&id).filter(|image| image.item == Item::ListStyle).map(|image| image.style.get_font().font_size.computed_size().px())?;
        Some(self.content_image_size(id)?.zoomed(self.content_image_zoom(id)).sized_in([0.4 * f64::from(em); 2]))
    }
    // How tall the box of an image in an outside marker is: one of a ratio alone goes by the width of the marker, which is
    // its text's, and adds nothing to the line.
    pub(crate) fn marker_image_height(&self, id: NodeId) -> f64 {
        let content = || {
            let natural = self.content_image_box(id)?;
            (natural.width.is_some() || natural.height.is_some() || natural.ratio().is_none()).then(|| natural.concrete().1)
        };
        self.list_image_size(id).map(|[_, h]| h).or_else(content).unwrap_or(0.0)
    }
    // The image `url` names obtained under the CORS mode `mode`, as `keep` keeps it among the painter's: what waited for it to know its size laid out
    // again.
    pub(crate) fn css_image_obtained(&mut self, mode: Mode, url: String, keep: impl FnOnce(&mut crate::paint::Pictures, String)) {
        let images = self.css_images.get_mut();
        let waiting = images.waiting[usize::from(mode != NO_CORS)].remove(&url).unwrap_or_default();
        // (…a mask's of a document it names a piece of that one's too: sprites.rs)
        let document = (mode != NO_CORS).then(|| url.split_once('#').map(|(document, _)| (document.to_owned(), true))).flatten();
        keep(&mut images.pictures, url.clone());
        let source = document.and_then(|document| Some((document, images.pictures.source(mode, &url)?)));
        self.restyled_by_image(waiting);
        self.paint_timing.look_again();
        if let Some((document, source)) = source {
            self.sprite_obtained(document, &source);
        }
    }
    // What `ids` are laid out and drawn by has come.
    pub(crate) fn restyled_by_image(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        for id in ids {
            if self.get(id).is_some() {
                self.note_restyled(id);
                self.note_state_changed();
            }
        }
    }
}
