// What `getComputedStyle` reports: a property's RESOLVED value (CSSOM §9). For most properties that is the computed
// value the style engine serializes; for the ones whose resolved value is a USED value it is the box the last layout
// placed — a size, a margin, a padding, an inset, in px — and an origin resolves against that box's border box, and
// `transform` is the matrix the function list comes to on it, and a grid container's track listing is the tracks it is
// laid out with. A shorthand of any of those is its longhands' resolved values, serialized as the shorthand. One
// geometry: `getComputedStyle(el).width` and `getBoundingClientRect()` are two views of the same box.

use crate::dom::{NodeId, RealmArena};
use crate::geometry::{box_style, inline_by_display, is_boxless, used_value};
use crate::rendered::with_engine;
use crate::style::StyleEngine;
use crate::svg_geometry;
use style::properties::{ComputedValues, LonghandId, PropertyDeclarationId, PropertyId, ShorthandId};

// What a read answers: the value, none at all (no style, no such property, a used value that cannot be told), or that
// the property's resolved value is layout's and the layout has to be brought up to date first.
pub(crate) enum Resolved {
    Value(String),
    None,
    NeedsLayout,
}

// The longhands whose resolved value layout gives: the box's size, margins, padding and insets, in either spelling, the
// origins, `transform`, and the track listings. (A border's width is its computed value, which is the width the box is
// laid out with.)
fn layouts(longhand: LonghandId) -> bool {
    use LonghandId::*;
    used(longhand) || matches!(longhand, TransformOrigin | PerspectiveOrigin | Transform | GridTemplateColumns | GridTemplateRows)
}
// …of which these are the box's own used figures (geometry.rs `used_value`).
fn used(longhand: LonghandId) -> bool {
    use LonghandId::*;
    matches!(
        longhand,
        Width | Height | InlineSize | BlockSize
            | PaddingTop | PaddingRight | PaddingBottom | PaddingLeft
            | PaddingBlockStart | PaddingBlockEnd | PaddingInlineStart | PaddingInlineEnd
            | MarginTop | MarginRight | MarginBottom | MarginLeft
            | MarginBlockStart | MarginBlockEnd | MarginInlineStart | MarginInlineEnd
            | Top | Right | Bottom | Left
            | InsetBlockStart | InsetBlockEnd | InsetInlineStart | InsetInlineEnd
    )
}
// …and those whose COMPUTED value, where no used one stands, is reported in px where it is a length — and, for a box
// that has one, not as a percentage or a keyword it computes to (the used value it owes cannot be told then).
fn px_reportable(longhand: LonghandId) -> bool {
    use LonghandId::*;
    sized(longhand)
        || matches!(
            longhand,
            Width | Height | InlineSize | BlockSize
                | Top | Right | Bottom | Left | InsetBlockStart | InsetBlockEnd | InsetInlineStart | InsetInlineEnd
                | MarginTop | MarginRight | MarginBottom | MarginLeft
                | MarginBlockStart | MarginBlockEnd | MarginInlineStart | MarginInlineEnd
                | PaddingTop | PaddingRight | PaddingBottom | PaddingLeft
                | PaddingBlockStart | PaddingBlockEnd | PaddingInlineStart | PaddingInlineEnd
        )
}
// The ones whose keywords and percentages ARE their resolved value, box or not: `max-width: none` is `none` in Chrome
// whether the element is rendered or not — and the insets, whose used value layout answers for every positioned box,
// so that one reaching the computed value belongs to a static box, where the computed value is the resolved one.
fn keyword_resolves(longhand: LonghandId) -> bool {
    sized(longhand) || inset(longhand)
}
fn inset(longhand: LonghandId) -> bool {
    use LonghandId::*;
    matches!(longhand, Top | Right | Bottom | Left | InsetBlockStart | InsetBlockEnd | InsetInlineStart | InsetInlineEnd)
}
fn sized(longhand: LonghandId) -> bool {
    use LonghandId::*;
    matches!(longhand, MinWidth | MinHeight | MaxWidth | MaxHeight | MinInlineSize | MinBlockSize | MaxInlineSize | MaxBlockSize)
}

// The resolved value of `name` on `id` — or on its `pseudo`-element — as `getComputedStyle` reports it. `laid_out` says
// the layout is up to date; where it is not and the property is one layout answers, the answer is to lay it out first.
pub(crate) fn resolved_value(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, pseudo: Option<&str>, name: &str, laid_out: bool, now: f64) -> Resolved {
    let Ok(property) = PropertyId::parse_enabled_for_all_content(name) else { return Resolved::None };
    if !laid_out && arena.smil.awaits_look(id) {
        return Resolved::NeedsLayout;
    }
    let any = |of: &dyn Fn(LonghandId) -> bool| match property.as_shorthand() {
        Ok(shorthand) => shorthand.longhands().any(of),
        Err(PropertyDeclarationId::Longhand(longhand)) => of(longhand),
        Err(_) => false,
    };
    if !any(&layouts) && !(any(&crate::anchors::is_position_try_property) && is_anchored(engine, arena, id, pseudo, now)) {
        let Some(value) = engine.property_value(arena, id, &property, pseudo, now) else { return Resolved::None };
        if pseudo.is_none() && property == PropertyId::NonCustom(LonghandId::LineHeight.into()) {
            let own = value.strip_suffix("px").and_then(|own| own.parse::<f64>().ok());
            let least = own.and_then(|own| field_line_height(engine, arena, id, now).filter(|&least| own < least));
            if let Some(least) = least {
                return Resolved::Value(px_text(least));
            }
        }
        return Resolved::Value(value);
    }
    let Some(style) = engine.computed_style(arena, id, pseudo, now) else { return Resolved::None };
    // (…a box only where the element is rendered: one that is not has none, whatever the last layout left it)
    let rendered = pseudo.is_some() || crate::rendered::rendered(engine, arena, id, true, false, None, now);
    let boxed = if rendered { box_of(arena, id, pseudo) } else { None };
    // (…and a `::before` / `::after` that renders with no slot made for its box yet is laid out first, which makes one —
    // dom.rs `link_generated` — where its element renders: the walk enters no other, and makes it none)
    let unmade = !laid_out
        && boxed.is_none()
        && match generated_index(pseudo) {
            Some(which) => crate::walk::generates(arena, id, which),
            None => is_first_letter(pseudo) && engine.first_letter_style(id).is_some(),
        }
        && crate::rendered::rendered(engine, arena, id, true, false, None, now);
    if unmade {
        return Resolved::NeedsLayout;
    }
    // (…and what an `<svg>` holds undrawn, in a `<defs>` or a `<clipPath>`, has a reference box)
    let referred = boxed.or_else(|| (pseudo.is_none() && svg_geometry::unseen_box_in(arena, id).is_some()).then_some(id));
    let reader = Reader { engine, arena, id, style: &style, boxed, referred };
    let needs_layout = (rendered || referred.is_some())
        && any(&|longhand| reader.needs_layout(longhand));
    if needs_layout && !laid_out {
        return Resolved::NeedsLayout;
    }
    let value = match property.as_shorthand() {
        Ok(shorthand) => reader.shorthand(shorthand),
        Err(PropertyDeclarationId::Longhand(longhand)) => reader.longhand(longhand),
        Err(_) => None,
    };
    value.map_or(Resolved::None, Resolved::Value)
}

// The least a text field's `line-height` comes to, in px without its zoom: what `normal` does (HTML §15.5.3: "the used value of the
// 'line-height' property must be a length value that is no smaller than what the used value would be for 'line-height: normal'";
// Firefox). None for any other element.
fn field_line_height(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, now: f64) -> Option<f64> {
    arena.get(id).filter(|n| n.is_html_named("input") && n.input_has(crate::input_types::FREE_TEXT))?;
    let style = engine.computed_style(arena, id, None, now)?;
    let normal = crate::style_fonts::normal_line_height(&arena.faces, style.get_font())?;
    Some(f64::from(style.effective_zoom.unzoom(normal.px())))
}

// Whether `id` — or its `pseudo`-element — is a box an anchor places, whose computed values themselves the layout has a say
// in (anchors.rs).
pub(crate) fn is_anchored(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, pseudo: Option<&str>, now: f64) -> bool {
    use style::computed_values::position::T as Position;
    let positioned = engine.computed_style(arena, id, pseudo, now).is_some_and(|s| matches!(s.get_box().clone_position(), Position::Absolute | Position::Fixed));
    positioned && box_of(arena, id, pseudo).and_then(|b| crate::style::cascaded_style(arena, b)).is_some_and(|s| crate::anchors::is_anchored(&s))
}

// The custom properties a resolved-value declaration lists after its longhands: every one `id` — or its `pseudo`-element
// — has a computed value for, its own, inherited, or a registered one's initial value, in the style engine's order (the
// inheriting ones first): what stylo's computed map holds, which Firefox lists in that order (Chrome lists one declared
// `initial` too, which the map drops). How many there are, None for an element the engine does not style…
pub(crate) fn custom_property_count(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, pseudo: Option<&str>, now: f64) -> Option<usize> {
    let style = engine.computed_style(arena, id, pseudo, now)?;
    let custom = style.custom_properties();
    Some(custom.inherited.len() + custom.non_inherited.len())
}
// …and the `index`th's name.
pub(crate) fn custom_property_name(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, pseudo: Option<&str>, index: usize, now: f64) -> Option<String> {
    let style = engine.computed_style(arena, id, pseudo, now)?;
    let (name, _) = style.custom_properties().property_at(index)?;
    Some(format!("--{name}"))
}

// The node whose box a read measures: the element's, or the one its pseudo-element generates (`generated_index`; none
// for another, which no box holds).
pub(crate) fn box_of(arena: &RealmArena, id: NodeId, pseudo: Option<&str>) -> Option<NodeId> {
    match pseudo {
        None => Some(id),
        // (…a `::first-letter`'s of the element that holds the text)
        Some(_) if is_first_letter(pseudo) => {
            let letters = arena.first_letters.borrow();
            letters.iter().filter(|(_, letter)| letter.block == id).map(|(&at, _)| at).find(|&at| crate::geometry::has_box(arena, at))
        }
        Some(name) if name.starts_with("view-transition") => arena.transition_box(id, &crate::style::pseudo_named(name)),
        Some(_) => arena.get(id)?.pseudo_box(generated_index(pseudo)?).filter(|&b| arena.get(b).is_some()),
    }
}
// Which generated box a pseudo-element is: `::before`, `::after`, a customizable select's, a `<details>`'s — none for any other.
fn generated_index(pseudo: Option<&str>) -> Option<usize> {
    match pseudo.map(str::to_ascii_lowercase).as_deref() {
        Some("before") => Some(crate::dom::BEFORE),
        Some("after") => Some(crate::dom::AFTER),
        Some("checkmark") => Some(crate::dom::CHECKMARK),
        Some("picker-icon") => Some(crate::dom::PICKER_ICON),
        Some("picker(select)") => Some(crate::dom::PICKER),
        Some("details-content") => Some(crate::dom::DETAILS_CONTENT),
        _ => None,
    }
}

fn is_first_letter(pseudo: Option<&str>) -> bool {
    pseudo.is_some_and(|name| name.eq_ignore_ascii_case("first-letter"))
}

struct Reader<'a> {
    engine: &'a StyleEngine,
    arena: &'a RealmArena,
    id: NodeId,
    style: &'a ComputedValues,
    boxed: Option<NodeId>,
    // …and the one its reference box is asked of.
    referred: Option<NodeId>,
}

impl Reader<'_> {
    // A shorthand: its longhands' resolved values, serialized as the shorthand — none where any has none.
    fn shorthand(&self, shorthand: ShorthandId) -> Option<String> {
        self.engine.serialize_shorthand(shorthand, |longhand| {
            // (…a `grid-template`'s tracks as they are listed, Chrome's and Firefox's, but where none are: their sizes then,
            // the implicit ones', as its longhands have them)
            if shorthand == ShorthandId::GridTemplate {
                let computed = self.engine.longhand_value(self.arena, self.id, self.style, PropertyDeclarationId::Longhand(longhand));
                if computed != "none" {
                    return Some(computed);
                }
            }
            self.longhand(longhand).filter(|v| !v.is_empty())
        })
    }

    fn longhand(&self, longhand: LonghandId) -> Option<String> {
        let computed = self.engine.longhand_value(self.arena, self.id, self.style, PropertyDeclarationId::Longhand(longhand));
        if !layouts(longhand) {
            return Some(computed);
        }
        match longhand {
            LonghandId::TransformOrigin | LonghandId::PerspectiveOrigin => return Some(self.origin(longhand, computed)),
            LonghandId::Transform => return Some(self.transform(computed)),
            LonghandId::GridTemplateColumns | LonghandId::GridTemplateRows => return Some(self.track_listing(longhand, computed)),
            _ => {}
        }
        if used(longhand) && !self.skips_used(longhand) {
            if let Some(px) = self.boxed.and_then(|b| used_value(self.arena, b, longhand.name())) {
                return Some(px_text(px));
            }
        }
        if px_reportable(longhand) {
            return self.unused(longhand, computed);
        }
        Some(computed)
    }

    // Whether the layout has to be up to date to tell `longhand` of a rendered element: what its style alone tells — a
    // static box's insets, a used size a non-replaced inline box does not have, a transform with no percentage to
    // resolve against its box, an origin with no box to resolve against — is told with nothing laid out (a page that
    // dirties its layout and reads one of those every frame would otherwise lay itself out every frame).
    fn needs_layout(&self, longhand: LonghandId) -> bool {
        if !layouts(longhand) {
            return crate::anchors::is_position_try_property(longhand);
        }
        match longhand {
            LonghandId::Transform => {
                !self.style.get_box().transform.0.is_empty()
                    && self.engine.longhand_value(self.arena, self.id, self.style, PropertyDeclarationId::Longhand(longhand)).contains('%')
            }
            LonghandId::TransformOrigin | LonghandId::PerspectiveOrigin => self.referred.is_some_and(|b| !self.boxless_origin(b)),
            LonghandId::GridTemplateColumns | LonghandId::GridTemplateRows => {
                self.boxed.is_some() && self.style.get_box().clone_display().inside() == style::values::specified::box_::DisplayInside::Grid
            }
            _ if inset(longhand) => self.style.get_box().clone_position() != style::computed_values::position::T::Static,
            _ => used(longhand) && !self.skips_used(longhand),
        }
    }

    // Does the box owe no used value of `longhand`? A non-replaced INLINE box has no used width or height, nor a ruby's
    // base or annotation — they do not apply to it — and a `display: contents` element no box at all: both report the computed
    // value, as a browser does (`display: inline; width: 10em` is `160px`). An inline box's margins and padding do apply, and
    // are used.
    fn skips_used(&self, longhand: LonghandId) -> bool {
        use LonghandId::*;
        if !matches!(longhand, Width | Height | InlineSize | BlockSize) {
            return false;
        }
        let Some(b) = self.boxed else { return true };
        let Some(style) = box_style(self.arena, b) else { return true };
        // (…but one HTML lays out as a block container whatever its display: a button, a fieldset or the legend of one)
        let as_block = || self.arena.get(b).is_some_and(|n| matches!(n.rendering_tag(), "button" | "fieldset")) || crate::geometry::rendered_legend(self.arena, b);
        let ruby_part = crate::walk::is_ruby_internal(style.get_box().clone_display().inside()) && !as_block();
        ruby_part || is_boxless(self.arena, b, &style) || inline_by_display(self.arena, b, &style)
    }

    // Whether the box has a used size at all: a rendered one does, which owes a used value where a property applies.
    fn has_used_box(&self) -> bool {
        self.boxed.is_some_and(|b| used_value(self.arena, b, "width").is_some())
    }

    // A size, margin, padding or inset with no used value: its computed value where that is a length (`max-width:
    // 30em` is `480px` with or without a box) — and where it is a percentage, a keyword or a math function of one, that
    // value only for an element with NO box, or one the property has no used value for; a rendered box owes the used
    // value, which cannot be told, and reads as none.
    fn unused(&self, longhand: LonghandId, computed: String) -> Option<String> {
        let text = decimal_px(computed.trim());
        if is_px(&text) {
            return Some(text);
        }
        if text.parse::<f64>().is_ok_and(|n| n == 0.0) {
            return Some("0px".to_owned());
        }
        let keyword = matches!(text.to_ascii_lowercase().as_str(), "auto" | "none" | "min-content" | "max-content" | "fit-content");
        let percentage = text.strip_suffix('%').is_some_and(|n| n.parse::<f64>().is_ok());
        if keyword || percentage {
            let owes = !keyword_resolves(longhand) && !self.skips_used(longhand) && self.has_used_box();
            return (!owes).then(|| text.to_ascii_lowercase());
        }
        if !text.contains('(') {
            return None;
        }
        let owes = !keyword_resolves(longhand) && !self.skips_used(longhand) && self.has_used_box();
        (!owes).then_some(text)
    }

    // The zoom the style's lengths carry, which a resolved value is reported without: in the element's own coordinate space
    // (CSS Viewport 1 §5) — stylo zooms a transform's lengths and an origin's as it computes them.
    fn zoom(&self) -> f64 {
        self.style.effective_zoom.value() as f64
    }
    // A `<position>`-valued origin as the px its offsets land on against the element's BORDER box (Chrome:
    // `transform-origin: center` on a 100x20 box is `50px 10px`, with `padding: 10px; border: 5px` `65px 25px`), a zero
    // z not reported. A non-replaced inline box, which `transform` does not apply to, resolves against nothing — `0px
    // 0px` in Chrome — and an element with no box to resolve a percentage against reports its computed offsets.
    fn origin(&self, longhand: LonghandId, computed: String) -> String {
        use style::values::computed::LengthPercentage;
        let (x, y, z): (&LengthPercentage, &LengthPercentage, f64) = match longhand {
            LonghandId::TransformOrigin => {
                let o = &self.style.get_box().transform_origin;
                (&o.horizontal, &o.vertical, f64::from(o.depth.px()))
            }
            _ => {
                let o = &self.style.get_box().perspective_origin;
                (&o.horizontal, &o.vertical, 0.0)
            }
        };
        let basis = self.origin_box();
        let resolve = |lp: &LengthPercentage, extent: Option<f64>| match extent {
            Some(e) => Some(f64::from(lp.resolve(style::values::computed::Length::new(e as f32)).px())),
            None => (!lp.has_percentage()).then(|| f64::from(lp.resolve(style::values::computed::Length::new(0.0)).px())),
        };
        let (Some(px), Some(py)) = (resolve(x, basis.map(|b| b[0])), resolve(y, basis.map(|b| b[1]))) else {
            // (…a zero z dropped, as a resolved one is: the computed `50% 50% 0px` reads `50% 50%`)
            return computed.strip_suffix(" 0px").map_or(computed.clone(), str::to_owned);
        };
        let zoom = self.zoom();
        let mut out = format!("{} {}", px_text(px / zoom), px_text(py / zoom));
        if z != 0.0 {
            out = format!("{out} {}", px_text(z / zoom));
        }
        out
    }
    // The box an origin resolves against, `[width, height]`: the border box, a non-replaced inline's none.
    fn origin_box(&self) -> Option<[f64; 2]> {
        let b = self.referred?;
        if self.boxless_origin(b) { Some([0.0; 2]) } else { self.reference_box(b) }
    }
    // Whether an origin is of a non-replaced inline box, which is told without a layout.
    fn boxless_origin(&self, b: NodeId) -> bool {
        svg_geometry::outer_svg(self.arena, b).is_none() && box_style(self.arena, b).is_some_and(|style| inline_by_display(self.arena, b, &style))
    }
    // The size of the element's reference box (css-transforms-1 §7): the box its transform goes by, or the
    // `transform-box` of one inside an `<svg>` — its `perspective-origin`'s too, as in Firefox; Chrome has that of its CSS
    // box, and resolves a CSS box's percentages against its border box whatever its `transform-box` is, though it draws by
    // that.
    fn reference_box(&self, b: NodeId) -> Option<[f64; 2]> {
        match svg_geometry::outer_svg(self.arena, b) {
            Some(outer) => svg_geometry::reference_size(self.arena, b, outer, self.style).map(|size| size.map(|v| v * self.zoom())),
            None => crate::geometry::reference_box(self.arena, b, self.style).map(|[_, _, w, h]| [w, h]),
        }
    }

    // `transform` as the matrix its function list composes to on the element's reference box, written the way a browser
    // writes one (`matrix()`, or `matrix3d()` for a 3D one) — `none` for none, and the computed list itself where a
    // percentage in it has no box to resolve against.
    fn transform(&self, computed: String) -> String {
        let transform = &self.style.get_box().transform;
        if transform.0.is_empty() {
            return "none".to_owned();
        }
        let [w, h] = if computed.contains('%') {
            match self.referred.and_then(|b| self.reference_box(b)) {
                Some(size) => size,
                None => return computed,
            }
        } else {
            [0.0, 0.0]
        };
        use style::values::computed::Length;
        let reference = euclid::default::Rect::new(euclid::default::Point2D::origin(), euclid::default::Size2D::new(Length::new(w as f32), Length::new(h as f32)));
        match transform.to_transform_3d_matrix_f64(Some(&reference)) {
            Ok((m, _)) => {
                // (…in the element's own coordinate space, its zoom undone: the matrix conjugated by the zoom's scale — its
                // translation divided by it, its perspective row multiplied — Chrome's and Firefox's `translateX(10px)`
                // under `zoom: 2` is `matrix(1, 0, 0, 1, 10, 0)`)
                let zoom = self.zoom();
                let mut m = m.to_array();
                for k in [12, 13, 14] {
                    m[k] /= zoom;
                }
                for k in [3, 7, 11] {
                    m[k] *= zoom;
                }
                serialize_matrix(&m)
            }
            Err(_) => computed,
        }
    }
}

impl Reader<'_> {
    // `grid-template-columns` / `grid-template-rows` of an element that generates a grid container box (CSS Grid 2
    // §7.2.6): every track it is laid out with, the implicit ones too, as its used size in px, with the template's line
    // names at the lines of the explicit grid — its repeats written out, a collapsed `auto-fit` track 0px — and `none`
    // where the axis has no track at all; a subgrid's axis `subgrid` and its own line names at each of its lines. Any
    // other element's — one with no box, or a box that is no grid container — is its computed value.
    fn track_listing(&self, longhand: LonghandId, computed: String) -> String {
        // (…a grid container now: the last layout's tracks are none of an element that has stopped being one since)
        let grid = self.style.get_box().clone_display().inside() == style::values::specified::box_::DisplayInside::Grid;
        let Some((b, tracks)) = self.boxed.filter(|_| grid).and_then(|b| Some((b, self.arena.grid_tracks.get(&b)?))) else { return computed };
        let pos = self.style.get_position();
        let (axis, template) = match longhand {
            LonghandId::GridTemplateRows => (&tracks.axes[1], &pos.grid_template_rows),
            _ => (&tracks.axes[0], &pos.grid_template_columns),
        };
        if let Some(lines) = axis.subgrid {
            return subgrid_listing(template, lines).unwrap_or(computed);
        }
        if axis.sizes.is_empty() {
            return "none".to_owned();
        }
        let last = axis.origin + axis.sizes.len() as i32;
        let lines = template_lines(template, axis.copies, usize::try_from(last).unwrap_or(0));
        let zoom = crate::geometry::zoom_of(self.arena, b);
        let mut out = Vec::with_capacity(axis.sizes.len() * 2 + 1);
        for line in axis.origin..=last {
            let names = usize::try_from(line).ok().and_then(|at| lines.get(at)).filter(|names| !names.is_empty());
            if let Some(names) = names {
                out.push(line_names(names));
            }
            if let Some(&size) = axis.sizes.get((line - axis.origin) as usize) {
                out.push(px_text(size / zoom));
            }
        }
        out.join(" ")
    }
}
// The names of each line of the explicit grid `template` declares, its auto repeat `copies` times, up to line `until` at
// least: each line's names the template writes before it and the ones every repeat writes there, in that order (CSS Grid
// 2 §7.2.6: "Adjacent line names collapsed into a single bracketed set"). Empty for a template with no track list.
fn template_lines(template: &style::values::computed::GridTemplateComponent, copies: usize, until: usize) -> Vec<Vec<&style::values::CustomIdent>> {
    use style::values::generics::grid::{GenericGridTemplateComponent as Template, RepeatCount, TrackListValue};
    let Template::TrackList(list) = template else { return Vec::new() };
    // (…the lines before the one being named, and its names so far)
    let mut lines = Vec::new();
    let mut line = Vec::new();
    // (…and the tracks before the next value as the layout counts them, its auto repeat as one copy: walk/grid.rs `template`)
    let mut tracks = 0;
    for (k, names) in list.line_names.iter().enumerate() {
        line.extend(names.iter());
        if lines.len() > until {
            break;
        }
        match list.values.get(k) {
            None => break,
            Some(TrackListValue::TrackSize(_)) => {
                lines.push(std::mem::take(&mut line));
                tracks += 1;
            }
            Some(TrackListValue::TrackRepeat(repeat)) => {
                let body = repeat.track_sizes.len();
                let n = match repeat.count {
                    RepeatCount::Number(n) => crate::layout::grid::repeat_copies(n, tracks, body),
                    RepeatCount::AutoFill | RepeatCount::AutoFit => copies,
                };
                tracks += if matches!(repeat.count, RepeatCount::Number(_)) { n * body } else { body };
                // (…as many copies as reach the line asked: `repeat(10000, 1px)` names no more lines than the grid has)
                for _ in 0..n.min(until.saturating_sub(lines.len()) / body.max(1) + 1) {
                    for at in 0..body {
                        line.extend(repeat.line_names.get(at).map_or(&[][..], |names| &names[..]));
                        lines.push(std::mem::take(&mut line));
                    }
                    line.extend(repeat.line_names.get(body).map_or(&[][..], |names| &names[..]));
                }
            }
        }
    }
    lines.push(line);
    lines
}
// `[a b]`.
fn line_names(names: &[&style::values::CustomIdent]) -> String {
    use style_traits::ToCss;
    let idents: Vec<String> = names.iter().map(|name| name.to_css_string()).collect();
    format!("[{}]", idents.join(" "))
}
// A subgrid's axis of `lines` lines (§7.2.6.2): `subgrid`, then each line's names as its template gives them — its
// `repeat(auto-fill, …)` as many times as fit the lines its other names leave — an empty set for a line it names none,
// the trailing ones too. None for a template that is no `subgrid`.
fn subgrid_listing(template: &style::values::computed::GridTemplateComponent, lines: usize) -> Option<String> {
    use style::values::generics::grid::{GenericGridTemplateComponent as Template, GenericLineNameListValue as Value, RepeatCount};
    let Template::Subgrid(list) = template else { return None };
    let mut sets: Vec<&[style::values::CustomIdent]> = Vec::with_capacity(lines);
    for value in list.line_names.iter() {
        match value {
            Value::LineNames(names) => sets.push(names),
            Value::Repeat(repeat) => {
                let body = repeat.line_names.len().max(1);
                let n = match repeat.count {
                    RepeatCount::Number(n) => usize::try_from(n).unwrap_or(0),
                    RepeatCount::AutoFill | RepeatCount::AutoFit => lines.saturating_sub(list.expanded_line_names_length) / body,
                };
                for _ in 0..n.min(lines / body + 1) {
                    sets.extend(repeat.line_names.iter().map(|names| &names[..]));
                }
            }
        }
        if sets.len() >= lines {
            break;
        }
    }
    sets.resize(lines, &[]);
    let names = sets.iter().map(|names| line_names(&names.iter().collect::<Vec<_>>()));
    Some(std::iter::once("subgrid".to_owned()).chain(names).collect::<Vec<_>>().join(" "))
}

// A px figure as a resolved value writes it, in six SIGNIFICANT digits as Chrome's and Firefox's (`10.5px`, `994.667px`,
// `123457px`) — and as a number prints in script past 1e21, in exponent form (an infinite `calc()` clamped to the largest
// f32 is `3.40282e+38px`).
fn px_text(px: f64) -> String {
    let rounded = round_component(px);
    if rounded == 0.0 {
        return "0px".to_owned();
    }
    if rounded.abs() < 1e21 {
        return format!("{rounded}px");
    }
    let sci = format!("{rounded:e}");
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
    format!("{mantissa}e{}{exponent}px", if exponent.starts_with('-') { "" } else { "+" })
}
fn is_px(text: &str) -> bool {
    text.strip_suffix("px").is_some_and(|n| !n.is_empty() && !n.contains(['e', 'E']) && n.parse::<f64>().is_ok())
}
// A px length written with an exponent (`1e-9px`) in the decimal form a browser reports (`0.000000001px`); anything
// else as it is.
fn decimal_px(text: &str) -> String {
    let Some(n) = text.strip_suffix("px").filter(|n| n.contains(['e', 'E'])).and_then(|n| n.parse::<f64>().ok()) else {
        return text.to_owned();
    };
    if n.abs() < 1.0 {
        let fixed = format!("{n:.20}");
        let fixed = fixed.trim_end_matches('0').trim_end_matches('.');
        format!("{fixed}px")
    } else {
        format!("{}px", n.round() as i128)
    }
}

// A 4x4 (CSS `matrix3d()` order) as `getComputedStyle` writes it: `matrix(a, b, c, d, e, f)` where it is a 2D affine —
// decided on the components ROUNDED, so a `rotateX(90deg) rotateX(-90deg)` whose off-axis terms are 1e-17 reads
// `matrix(1, 0, 0, 1, 0, 0)`, as Chrome's does — else `matrix3d()` of all sixteen.
pub(crate) fn serialize_matrix(m: &[f64; 16]) -> String {
    let r = m.map(round_component);
    let two_d = r[2] == 0.0 && r[3] == 0.0 && r[6] == 0.0 && r[7] == 0.0 && r[8] == 0.0 && r[9] == 0.0 && r[11] == 0.0 && r[14] == 0.0 && r[10] == 1.0 && r[15] == 1.0;
    let text = r.map(format_component);
    if two_d {
        format!("matrix({}, {}, {}, {}, {}, {})", text[0], text[1], text[4], text[5], text[12], text[13])
    } else {
        format!("matrix3d({})", text.join(", "))
    }
}
// Six SIGNIFICANT digits, which is what a browser reports (`Math.sqrt(2)` is `1.41421`); floating-point noise below
// 1e-6 is zero (`cos(90deg)` prints `0`).
fn round_component(n: f64) -> f64 {
    if !n.is_finite() || n.abs() < 1e-6 {
        return 0.0;
    }
    let r: f64 = format!("{n:.5e}").parse().unwrap_or(0.0);
    if r == 0.0 { 0.0 } else { r }
}
// …printed as a browser prints it: in EXPONENTIAL form once the decimal exponent leaves [-4, 6) — `perspective(20000px)`
// reports `-5e-05` — its exponent signed and at least two digits, as `%g` writes it.
fn format_component(r: f64) -> String {
    if r == 0.0 {
        return "0".to_owned();
    }
    let exp = r.abs().log10().floor() as i32;
    if (-4..6).contains(&exp) {
        return format!("{r}");
    }
    let sci = format!("{r:.5e}");
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
    let mantissa = if mantissa.contains('.') { mantissa.trim_end_matches('0').trim_end_matches('.') } else { mantissa };
    let (sign, digits) = match exponent.strip_prefix('-') {
        Some(d) => ('-', d),
        None => ('+', exponent),
    };
    format!("{mantissa}e{sign}{digits:0>2}")
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "resolvedValue", resolved_value_op);
    crate::dom::register(scope, ns, "customPropertyCount", custom_property_count_op);
    crate::dom::register(scope, ns, "customPropertyName", custom_property_name_op);
}

// What `read` answers of the calling realm's style — None where it has no engine — read again once the faces a font metric
// was computed without are told (font_resolve.rs `teach_style_faces`), and once the document is laid out for a container
// it asked.
pub(crate) fn settled_read<R>(scope: &mut v8::PinScope<'_, '_>, read: impl Fn(&mut StyleEngine, &RealmArena, f64) -> R) -> Option<R> {
    let mut answer = with_engine(scope, &read);
    let cid = crate::dom::realm_id(scope);
    if crate::container_queries::settle_read(scope, cid) {
        answer = with_engine(scope, &read);
    }
    if crate::font_resolve::teach_style_faces(scope, cid) {
        answer = with_engine(scope, &read);
    }
    answer
}

// __dom.resolvedValue(nid, pseudo, name, laidOut) -> the resolved value (`resolved_value`): a string; null where
// the layout has to be brought up to date first; undefined where there is none, or the realm has no engine.
fn resolved_value_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let pseudo = (!args.get(1).is_null_or_undefined()).then(|| args.get(1).to_rust_string_lossy(scope));
    let name = args.get(2).to_rust_string_lossy(scope);
    let laid_out = args.get(3).is_true();
    let value = settled_read(scope, |engine, arena, now| {
        let value = resolved_value(engine, arena, id, pseudo.as_deref(), &name, laid_out, now);
        engine.read_animations_around(arena, id);
        value
    });
    match value {
        Some(Resolved::Value(v)) => {
            if let Some(s) = v8::String::new(scope, &v) {
                rv.set(s.into());
            }
        }
        Some(Resolved::NeedsLayout) => rv.set_null(),
        Some(Resolved::None) | None => {}
    }
}

// __dom.customPropertyCount(nid, pseudo) -> how many custom properties its resolved style lists
// (`custom_property_count`); undefined where the engine does not style it, or the realm has no engine.
fn custom_property_count_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let pseudo = (!args.get(1).is_null_or_undefined()).then(|| args.get(1).to_rust_string_lossy(scope));
    if let Some(count) = with_engine(scope, |engine, arena, now| custom_property_count(engine, arena, id, pseudo.as_deref(), now)).flatten() {
        rv.set_uint32(count as u32);
    }
}

// __dom.customPropertyName(nid, pseudo, index) -> the `index`th of those's name (`custom_property_name`); undefined
// past the last.
fn custom_property_name_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let pseudo = (!args.get(1).is_null_or_undefined()).then(|| args.get(1).to_rust_string_lossy(scope));
    let index = args.get(2).uint32_value(scope).unwrap_or(0) as usize;
    let name = with_engine(scope, |engine, arena, now| custom_property_name(engine, arena, id, pseudo.as_deref(), index, now)).flatten();
    if let Some(s) = name.and_then(|n| v8::String::new(scope, &n)) {
        rv.set(s.into());
    }
}
