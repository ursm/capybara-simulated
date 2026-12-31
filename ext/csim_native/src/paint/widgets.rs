// What a form control draws besides its text: its frame, where the page gave it none of its own (CSS UI 4 §7.2: "the
// element's native appearance"), and the widget inside it — a tick, a dot, an arrow, a track and its thumb, the fields of a
// date — which HTML leaves to the user agent: Chrome's look, measured on a desktop's light theme.

use style::computed_values::box_sizing::T as BoxSizing;
use style::computed_values::overflow_x::T as Overflow;
use style::computed_value_flags::ComputedValueFlags;
use style::properties::ComputedValues;
use style::values::computed::{Appearance, Length, LengthPercentage, MaxSize, Resize, Size};
use style::values::generics::color::ColorOrAuto;

use super::edges::{Piece, Rounded};
use super::text::ascent;
use super::{font_of, Cmd, Font, Owner, Painter};
use crate::canvas_path::{line_rings, Ring};
use crate::canvas_state::Color;
use crate::dom::{NodeId, RealmArena};
use crate::input_value::Attrs;
use crate::style::StyleEngine;
use crate::temporal_fields::Part;

// The colours of a control: its lines and its faces, and of a disabled one, whose are fainter; and the accent.
const LINE: [u8; 3] = [118; 3];
const FACE: [u8; 3] = [239; 3];
const FAINT: f64 = 0.3;
const ACCENT: [u8; 3] = [0, 117, 255];
// How thick the bar of a range, a progress bar or a meter is, and how wide a range's thumb, in px.
const BAR: f64 = 8.0;
const THUMB: f64 = 16.0;
// The side of a checkbox and a radio button as their figures below are.
const TICK_BOX: f64 = 13.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    // A box to write in, or a list box.
    Field,
    Button,
    // A `<select>` that drops down, its arrow at the end of it.
    DropDown,
    Checkbox,
    Radio,
    Range,
    Progress,
    Meter,
    Color,
    File,
    // A date or time field.
    Temporal,
}
// A control's widget: its kind, and whether what the control draws in place of its background and borders is its own.
#[derive(Clone, Copy, Debug)]
pub(super) struct Widget {
    kind: Kind,
    pub(super) framed: bool,
}
// The widget of `el`, of style `s`: None for an element that is no control, and for one of no native appearance
// (`appearance: none`), but a file input, which HTML gives none, and a date field, whose fields are its contents.
pub(super) fn widget(arena: &RealmArena, el: NodeId, s: &ComputedValues) -> Option<Widget> {
    let n = arena.get(el).filter(|n| n.is_html())?;
    let kind = match &*n.local_name {
        "input" => match n.input_type() {
            "hidden" | "image" => return None,
            "checkbox" => Kind::Checkbox,
            "radio" => Kind::Radio,
            "range" => Kind::Range,
            "color" => Kind::Color,
            "file" => Kind::File,
            "submit" | "reset" | "button" => Kind::Button,
            "date" | "datetime-local" | "month" | "week" | "time" => Kind::Temporal,
            _ => Kind::Field,
        },
        "button" => Kind::Button,
        "textarea" => Kind::Field,
        "select" if arena.is_list_box(el) => Kind::Field,
        "select" => Kind::DropDown,
        "progress" => Kind::Progress,
        "meter" => Kind::Meter,
        _ => return None,
    };
    let native = match s.get_box().clone_appearance() {
        Appearance::None | Appearance::Base => false,
        Appearance::BaseSelect => !n.is_html_named("select"),
        _ => true,
    };
    // (…"the author has specified a border or a background": such a control keeps its widget and loses its frame, a bar all
    // of its look; a checkbox, a radio button and a range keep theirs)
    let styled = s.flags.contains(ComputedValueFlags::HAS_AUTHOR_SPECIFIED_BORDER_BACKGROUND);
    let framed = match kind {
        Kind::Checkbox | Kind::Radio | Kind::Range => native,
        Kind::File => false,
        _ => native && !styled,
    };
    let drawn = match kind {
        Kind::Progress | Kind::Meter | Kind::Field | Kind::Button => framed,
        Kind::File | Kind::Temporal | Kind::Color => true,
        _ => native,
    };
    drawn.then_some(Widget { kind, framed })
}

// Where the text of a drop-down select shows, beside its arrow, or a number field's, beside its spinner. None for any other box,
// whose own clip is all there is.
pub(super) fn text_room(arena: &RealmArena, el: NodeId) -> Option<[f64; 4]> {
    arena.get(el).filter(|n| matches!(n.rendering_tag(), "select" | "input"))?;
    let s = crate::geometry::box_style(arena, el)?;
    let mut edges = crate::geometry::edges(arena, el)?;
    let beside = match crate::walk::spinner_room(arena, el, &s) {
        room if room > 0.0 && s.writing_mode.is_horizontal() => {
            // (…inside its padding)
            [1, 3].into_iter().for_each(|side| edges[4 + side] += edges[side]);
            room
        }
        _ => {
            widget(arena, el, &s).filter(|w| w.kind == Kind::DropDown)?;
            crate::walk::DROP_DOWN_ARROW * f64::from(s.effective_zoom.value())
        }
    };
    let [x, y, w, h] = crate::geometry::laid_out_box(arena, el)?;
    // (…its border on that side with it)
    Some(if s.writing_mode.is_bidi_ltr() { [x, y, w - edges[5] - beside, h] } else { [x + edges[7] + beside, y, w - edges[7] - beside, h] })
}

// What a press on a control is on besides its text: a half of a number field's spinner, or a part of a date or time
// control's (`RealmArena::temporal_parts`) — none beside them.
#[derive(Clone, Copy)]
pub(crate) enum ControlPart {
    Spinner { up: bool },
    Field(Option<usize>),
}
// …at the viewport point (`x`, `y`) of the control `el`, as it is laid out. (The spinner at the end of the line, a line
// high in the middle of the box: Chrome, Firefox — whose shows with no native appearance too.)
pub(crate) fn part_at(arena: &RealmArena, el: NodeId, (x, y): (f64, f64)) -> Option<ControlPart> {
    let n = arena.get(el).filter(|n| n.is_html_named("input"))?;
    let (number, temporal) = (n.input_type() == "number", crate::temporal_fields::is_temporal(n.input_type()));
    if !number && !temporal {
        return None;
    }
    let s = crate::geometry::box_style(arena, el)?;
    let ([left, top, w, h], e) = (crate::geometry::rendered_box(arena, el)?, crate::geometry::edges(arena, el)?);
    let [over, right, under, before] = std::array::from_fn(|k| e[k] + e[k + 4]);
    let ([left, right], [top, bottom]) = ([left + before, left + w - right], [top + over, top + h - under]);
    let unit = f64::from(s.effective_zoom.value());
    if number {
        let (above, below) = ascent(arena, &s)?;
        let (middle, half) = ((top + bottom) / 2.0, ((above + below) / 2.0).ceil());
        let wide = crate::walk::spinner_room(arena, el, &s);
        let across = if s.writing_mode.is_bidi_ltr() { right - wide..right } else { left..left + wide };
        let native = !matches!(s.get_box().clone_appearance(), Appearance::None | Appearance::Textfield | Appearance::Base);
        return (native && across.contains(&x) && (middle - half..middle + half).contains(&y)).then_some(ControlPart::Spinner { up: y < middle });
    }
    let font = font_of(arena, &s)?;
    let mut end = left;
    let at = arena.temporal_parts(el).iter().position(|part| {
        end += part_width(font, part, unit);
        x < end
    });
    Some(ControlPart::Field(at.filter(|_| x >= left && (top..bottom).contains(&y))))
}
// The value the range `el` is slid to by the pointer at the viewport point `point`, as it is laid out: the one that has the
// middle of its `thumb`, so long along it, there — but for a press (`press`) on the thumb, which leaves it where it is (Chrome 159; Firefox 162
// brings its middle to the press, and leaves the padding out of account: HTML says neither, 2026-12-31).
pub(crate) fn slid_to(arena: &RealmArena, el: NodeId, point: [f64; 2], thumb: f64, press: bool) -> Option<String> {
    let (n, along) = (arena.get(el)?, Along::range(arena, el)?);
    let (attrs, room) = (Attrs::of(n), along.length() - thumb);
    let to = along.at(crate::geometry::untransformed(arena, el, point)?) - thumb / 2.0;
    if press {
        let now = crate::input_value::range_position(&arena.sanitized_value(n, "range"), &attrs)?;
        if (to - now * room).abs() < thumb / 2.0 {
            return None;
        }
    }
    Some(crate::input_value::range_value_at(if room > 0.0 { to / room } else { 0.0 }, &attrs))
}
// How long along it the thumb of the range `el` is.
pub(crate) fn thumb_of(arena: &RealmArena, engine: Option<&StyleEngine>, el: NodeId) -> Option<f64> {
    let (s, along) = (crate::geometry::box_style(arena, el)?, Along::range(arena, el)?);
    let drawn = engine.and_then(|engine| thumb_length(arena, engine, el, &along));
    Some(drawn.unwrap_or(THUMB * f64::from(s.effective_zoom.value())))
}
// How long along its range the thumb is that the page draws itself, its `::-webkit-slider-thumb` of `appearance: none`: as
// long as its declarations have its border box, as the range where they have it no size, or as its edges alone where that is
// to be its content's, of which it has none — None for the native one, which
// is of its own size whatever they say (Chrome).
fn thumb_length(arena: &RealmArena, engine: &StyleEngine, el: NodeId, along: &Along) -> Option<f64> {
    let s = engine.thumb_style(arena, el).filter(|s| s.get_box().clone_appearance() == Appearance::None)?;
    let (pos, padding, border, room) = (s.get_position(), s.get_padding(), crate::walk::used_borders(&s), along.length());
    let resolved = |lp: &LengthPercentage| f64::from(lp.resolve(Length::new(room as f32)).px());
    let (size, min, max, sides) = if along.vertical {
        (&pos.height, &pos.min_height, &pos.max_height, [(&padding.padding_top, border[0]), (&padding.padding_bottom, border[2])])
    } else {
        (&pos.width, &pos.min_width, &pos.max_width, [(&padding.padding_left, border[3]), (&padding.padding_right, border[1])])
    };
    let edges: f64 = sides.iter().map(|(padding, border)| resolved(&padding.0) + border).sum();
    let declared = |lp: &LengthPercentage| if pos.box_sizing == BoxSizing::BorderBox { resolved(lp).max(edges) } else { resolved(lp) + edges };
    let sized = |size: &Size| match size {
        Size::LengthPercentage(lp) => Some(declared(&lp.0)),
        Size::MinContent | Size::MaxContent | Size::FitContent => Some(edges),
        _ => None,
    };
    let most = if let MaxSize::LengthPercentage(lp) = max { declared(&lp.0) } else { f64::INFINITY };
    Some(sized(size).unwrap_or(room).min(most).max(sized(min).unwrap_or(edges)))
}
fn label_width(font: Font, text: &str) -> f64 {
    let units: Vec<u16> = text.encode_utf16().collect();
    crate::font::with_font(font.face, |fm| fm.measure_run(&units, font.size, 0.0, 0.0, 0.0, 0.0, 0.0)).unwrap_or(0.0)
}
// How wide a date or time control's part is drawn, a field 1px from what is beside it.
fn part_width(font: Font, part: &Part, unit: f64) -> f64 {
    match part {
        Part::Text(text) => label_width(font, text),
        Part::Field { now, .. } => label_width(font, now) + 2.0 * unit,
    }
}

// Whether a box of style `s` can be resized by its corner (CSS UI 4 §4.1: one that is no visible overflow's).
pub(super) fn has_grip(s: &ComputedValues) -> bool {
    let b = s.get_box();
    b.resize != Resize::None && b.overflow_x != Overflow::Visible
}

// The line a bar is along, in its box: a horizontal one's from the left, or the right in a right-to-left one, a vertical
// one's from the top, or the bottom — `length` long, and `middle` its middle across.
struct Along {
    rect: [f64; 4],
    vertical: bool,
    reversed: bool,
}
impl Along {
    fn of(s: &ComputedValues, rect: [f64; 4]) -> Along {
        Along { rect, vertical: s.writing_mode.is_vertical(), reversed: !s.writing_mode.is_bidi_ltr() }
    }
    // …the one the range `el` is, along its content box as it is laid out.
    fn range(arena: &RealmArena, el: NodeId) -> Option<Along> {
        let ([left, top, w, h], e) = (crate::geometry::laid_out_box(arena, el)?, crate::geometry::edges(arena, el)?);
        let [over, right, under, before] = std::array::from_fn(|k| e[k] + e[k + 4]);
        Some(Along::of(&*crate::geometry::box_style(arena, el)?, [left + before, top + over, w - before - right, h - over - under]))
    }
    // How far along it a point is.
    fn at(&self, [x, y]: [f64; 2]) -> f64 {
        let from_near = if self.vertical { y - self.rect[1] } else { x - self.rect[0] };
        if self.reversed { self.length() - from_near } else { from_near }
    }
    fn length(&self) -> f64 {
        self.rect[if self.vertical { 3 } else { 2 }]
    }
    // What is from `from` to `to` along it, `thick` across about its middle.
    fn part(&self, from: f64, to: f64, thick: f64) -> [f64; 4] {
        let [x, y, w, h] = self.rect;
        let near = if self.reversed { self.length() - to } else { from };
        if self.vertical { [x + (w - thick) / 2.0, y + near, thick, to - from] } else { [x + near, y + (h - thick) / 2.0, to - from, thick] }
    }
}

fn round(rect: [f64; 4], radius: f64) -> Rounded {
    Rounded { rect, corners: [[radius; 2]; 4] }
}
// The rectangle a line goes round `by` outside of, as one: its two edges, for the even-odd rule.
fn band(outer: Rounded, by: f64) -> Vec<Ring> {
    outer.rings().into_iter().chain(outer.inset([by; 4]).rings()).collect()
}
// What is drawn on a control in the accent `color`: white, or black where that would hardly show.
fn on_accent(color: &Color) -> Color {
    let linear = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let [r, g, b] = color.rgb.map(linear);
    let contrast = 1.05 / (0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05);
    Color::rgba([if contrast < 3.0 { 0 } else { 255 }; 3], 1.0)
}

impl Painter<'_> {
    fn fill_shape(&mut self, color: Color, shape: &Rounded) {
        let color = self.list.color(color);
        self.fill_box(color, shape);
    }
    fn fill_rings(&mut self, color: Color, rings: Vec<Ring>, even_odd: bool) {
        let color = self.list.color(color);
        self.list.cmds.push(Cmd::Fill(color, rings, even_odd));
    }
    // A shape of a face of one colour in a line of another, `thick` px thick.
    fn face(&mut self, shape: Rounded, face: Color, line: Color, thick: f64) {
        self.fill_shape(face, &shape);
        self.fill_rings(line, band(shape, thick), true);
    }
    // What `draw` draws, inside `rect` alone.
    fn within(&mut self, rings: Vec<Ring>, draw: impl FnOnce(&mut Self)) {
        self.list.cmds.extend([Cmd::Save, Cmd::Clip(crate::canvas::Region::Fill(rings, false))]);
        draw(self);
        self.list.cmds.push(Cmd::Restore);
    }

    // The widget of the control `el`, of style `s`, whose box is `piece`.
    pub(super) fn paint_widget(&mut self, el: NodeId, s: &ComputedValues, Widget { kind, framed }: Widget, piece: &Piece) {
        let unit = f64::from(s.effective_zoom.value());
        let faint = self.arena.is_actually_disabled(el);
        if framed && !matches!(kind, Kind::Checkbox | Kind::Radio | Kind::Range | Kind::Progress | Kind::Meter) {
            self.paint_frame_of(kind, piece.edge.rect, faint, unit);
        }
        let accent = match &s.get_inherited_ui().accent_color {
            _ if faint => Color::rgba([203; 3], 1.0),
            ColorOrAuto::Color(color) => Color::of(s.resolve_color(color)),
            ColorOrAuto::Auto => Color::rgba(ACCENT, 1.0),
        };
        match kind {
            Kind::Field | Kind::Button => {}
            Kind::DropDown => self.paint_arrow(s, piece, unit),
            Kind::Checkbox | Kind::Radio => self.paint_tick(el, kind, piece.edge.rect, accent, faint, unit),
            Kind::Range | Kind::Progress | Kind::Meter => self.paint_bar(el, s, kind, piece.content_edge().rect, accent, faint, unit),
            Kind::Color => {
                let Some(node) = self.arena.get(el) else { return };
                // (…opaque sRGB, whatever `colorspace` its value is written in)
                let value = crate::input_value::colour_value(Some(&*self.engine), self.arena, &self.arena.raw_value(node), &crate::input_value::NO_ATTRS);
                let hex = |k: usize| value.get(1 + 2 * k..3 + 2 * k).and_then(|c| u8::from_str_radix(c, 16).ok()).unwrap_or(0);
                // (…its swatch in a wrapper's padding inside its own)
                let swatch = piece.content_edge().inset([4.0 * unit, 2.0 * unit, 4.0 * unit, 2.0 * unit]);
                self.face(Rounded::square(swatch.rect), Color::rgba([hex(0), hex(1), hex(2)], 1.0), Color::rgba([119; 3], 1.0), unit);
            }
            Kind::File => self.paint_file(el, s, piece.content_edge().rect, faint, unit),
            Kind::Temporal => self.paint_temporal(el, s, piece.content_edge().rect, faint, unit),
        }
    }

    // The frame of a control the page draws none for.
    fn paint_frame_of(&mut self, kind: Kind, rect: [f64; 4], faint: bool, unit: f64) {
        let line = Color::rgba(LINE, if faint { FAINT } else { 1.0 });
        let (radius, face) = match (kind, faint) {
            (Kind::Button | Kind::Color, _) => (2.5, Color::rgba(FACE, 1.0)),
            (_, false) => (1.0, Color::rgba([255; 3], 1.0)),
            (_, true) => (1.0, Color::rgba(FACE, FAINT)),
        };
        self.face(round(rect, radius * unit), face, line, unit);
    }

    // The arrow of a drop-down select, at the end of its line, in the colour of its text.
    fn paint_arrow(&mut self, s: &ComputedValues, piece: &Piece, unit: f64) {
        let Some(color) = self.color(s.get_inherited_text().color) else { return };
        let [x, y, w, h] = piece.padding_edge().rect;
        let from_end = 8.0 * unit;
        let middle = if s.writing_mode.is_bidi_ltr() { x + w - from_end } else { x + from_end };
        let top = y + h / 2.0 - 1.5 * unit;
        let points = [(middle - 4.0 * unit, top), (middle, top + 4.0 * unit), (middle + 4.0 * unit, top)];
        self.list.cmds.push(Cmd::Fill(color, line_rings(&points, false, 2.0 * unit, Vec::new()), false));
    }

    // A checkbox or a radio button: as large as the box is, square in the middle of it, its line no thicker in a large one.
    fn paint_tick(&mut self, el: NodeId, kind: Kind, [x, y, w, h]: [f64; 4], accent: Color, faint: bool, zoom: f64) {
        let side = w.min(h);
        let (x, y, unit) = (x + (w - side) / 2.0, y + (h - side) / 2.0, side / TICK_BOX);
        let shape = round([x, y, side, side], if kind == Kind::Radio { side / 2.0 } else { 2.0 * zoom });
        let line = Color::rgba(LINE, if faint { FAINT } else { 1.0 });
        let paper = if faint { Color::rgba(FACE, FAINT) } else { Color::rgba([255; 3], 1.0) };
        let (checked, some) = (self.arena.is_checked(el), kind == Kind::Checkbox && self.arena.is_indeterminate(el));
        if !checked && !some {
            return self.face(shape, paper, line, zoom);
        }
        if kind == Kind::Radio {
            self.face(shape, paper, accent.clone(), zoom);
            return self.fill_shape(accent, &shape.inset([2.5 * unit; 4]));
        }
        // (…what is behind it showing through a disabled one)
        let accent = if faint { Color::rgba(LINE, FAINT) } else { accent };
        let mark = if faint { Color::rgba([237; 3], 1.0) } else { on_accent(&accent) };
        self.fill_shape(accent, &shape);
        let at = |(right, down): (f64, f64)| (x + right * unit, y + down * unit);
        let points: Vec<(f64, f64)> = if some { vec![at((2.5, 6.5)), at((10.5, 6.5))] } else { [(2.6, 6.7), (5.2, 9.3), (10.4, 3.6)].map(at).to_vec() };
        self.fill_rings(mark, line_rings(&points, false, 2.0 * unit, Vec::new()), false);
    }

    // A range, a progress bar or a meter: its bar, as much of it filled as it holds, and a range's thumb.
    fn paint_bar(&mut self, el: NodeId, s: &ComputedValues, kind: Kind, rect: [f64; 4], accent: Color, faint: bool, unit: f64) {
        let Some(node) = self.arena.get(el) else { return };
        let along = Along::of(s, rect);
        let (length, thumb) = (along.length(), THUMB * unit);
        let (filled, color) = match kind {
            Kind::Range => {
                let at = crate::input_value::range_position(&self.arena.sanitized_value(node, "range"), &Attrs::of(node)).unwrap_or(0.0);
                (thumb / 2.0 + at * (length - thumb), accent.clone())
            }
            // (…one of no value a piece on its way across, where it starts)
            Kind::Progress => match crate::reflect::progress_value_of(node, 2) {
                position if position < 0.0 => (length / 5.0, accent.clone()),
                position => (length * position, accent.clone()),
            },
            _ => {
                let [value, min, max, low, high, optimum] = std::array::from_fn(|which| crate::reflect::meter_value_of(node, which));
                let share = if max > min { (value - min) / (max - min) } else { 0.0 };
                (length * share, Color::rgba(gauge(value, low, high, optimum), 1.0))
            }
        };
        let bar = round(along.part(0.0, length, BAR * unit), BAR * unit / 2.0);
        let part = Rounded::square(along.part(0.0, filled, BAR * unit));
        self.fill_shape(Color::rgba(FACE, if faint { FAINT } else { 1.0 }), &bar);
        // (…under its line, but a meter's inside it)
        let (inside, line) = if kind == Kind::Meter { (bar.inset([unit; 4]), FAINT) } else { (bar, if faint { FAINT } else { 0.5 }) };
        self.within(inside.rings(), |p| p.fill_shape(color, &part));
        self.fill_rings(Color::rgba(LINE, line), band(bar, unit), true);
        if kind == Kind::Range {
            self.fill_shape(accent, &round(along.part(filled - thumb / 2.0, filled + thumb / 2.0, thumb), thumb / 2.0));
            self.paint_tick_marks(el, s, &along, unit);
        }
    }
    // A range's tick marks (HTML §15.5.9: "tick marks for the suggested values"), under its thumb where that comes by.
    fn paint_tick_marks(&mut self, el: NodeId, s: &ComputedValues, along: &Along, unit: f64) {
        let arena = self.arena;
        let Some((node, list)) = arena.get(el).zip(arena.list_attribute(el)) else { return };
        let Some(color) = self.color(s.get_inherited_text().color) else { return };
        let suggests = |&id: &NodeId| arena.get(id).is_some_and(|n| n.is_html_named("option")) && !arena.is_actually_disabled(id);
        for option in crate::focus::descendants(arena, list).into_iter().filter(suggests) {
            let value = String::from_utf16_lossy(&arena.option_value(option));
            let Some(at) = crate::input_value::range_position(&value, &Attrs::of(node)) else { continue };
            let from = crate::walk::js_round(THUMB / 2.0 * unit + at * (along.length() - THUMB * unit)) - unit;
            // (…4px long, across from the thumb's edge)
            let mark = along.part(from, from + unit, 4.0 * unit);
            let past = 9.0 * unit;
            let mark = if along.vertical { [mark[0] + past, mark[1], mark[2], mark[3]] } else { [mark[0], mark[1] + past, mark[2], mark[3]] };
            self.fill_box(color, &Rounded::square(mark));
        }
    }

    // The two lines in the corner a box can be resized by.
    pub(super) fn paint_grip(&mut self, s: &ComputedValues, piece: &Piece) {
        let [x, y, w, h] = piece.padding_edge().rect;
        let bottom = y + h;
        // (…at the end of its line)
        let inwards = |by: f64| if s.writing_mode.is_bidi_ltr() { x + w - by } else { x + by };
        for reach in [9.0, 5.0] {
            let line = [(inwards(reach + 0.5), bottom - 2.0), (inwards(2.0), bottom - reach - 0.5)];
            self.fill_rings(Color::rgba([102; 3], 1.0), line_rings(&line, false, 1.0, Vec::new()), false);
        }
    }

    // ── the controls whose text is of the painter's own making, as wide as the walk sized them for (walk.rs `file_size`,
    // `temporal_size`) ──

    // How wide `text` is in `font`; and it drawn, from `x`, in the middle of `rect`'s height.
    fn label_width(&self, font: Font, text: &str) -> f64 {
        label_width(font, text)
    }
    fn label(&mut self, s: &ComputedValues, font: Font, text: &str, x: f64, [_, y, _, h]: [f64; 4]) {
        let [over, under] = self.label_sides(s, font);
        self.label_on(s, font, text, [x, y + ((h - over - under) / 2.0).floor() + over]);
    }
    // …on the baseline `y`, with its emphasis marks (Chrome and Firefox).
    fn label_on(&mut self, s: &ComputedValues, font: Font, text: &str, [x, y]: [f64; 2]) {
        let Some(color) = self.color(s.get_inherited_text().color) else { return };
        self.list.cmds.push(Cmd::Text { color, font, rtl: false, text: text.to_owned(), at: [x, y], max: None, stroke: None });
        self.mark_label(s, font, text, [x, y], label_width(font, text));
    }
    // How far a label reaches over and under its baseline, its marks with it.
    fn label_sides(&self, s: &ComputedValues, font: Font) -> [f64; 2] {
        let (over, under) = ascent(self.arena, s).unwrap_or((0.8 * font.size, 0.2 * font.size));
        let marks = crate::emphasis::room(s, font.face, font.size);
        let [tall, over] = marks.line(over + under, over);
        [over, tall - over]
    }

    // A file input's button — its `::file-selector-button`, which a page may style — and what it says of the files chosen.
    fn paint_file(&mut self, el: NodeId, s: &ComputedValues, rect: [f64; 4], faint: bool, unit: f64) {
        let Some(node) = self.arena.get(el) else { return };
        let several = node.plain_attr("multiple").is_some();
        let chosen = self.arena.chosen_files.get(&el).cloned().unwrap_or_else(|| "No file chosen".to_owned());
        let own = Owner::of(el);
        let button = Owner { pseudo: Some("file-selector-button"), ..own };
        let [x, y, w, h] = rect;
        let reversed = !s.writing_mode.is_bidi_ltr();
        // (…from the start of the line)
        let at = |from: f64, width: f64| if reversed { x + w - from - width } else { x + from };
        self.within(Rounded::square(rect).rings(), |p| {
            // (…its line at the top of it, `line` from there to its baseline)
            let font = p.font(own);
            let (mut from, mut line) = (0.0, font.map_or(0.0, |font| p.label_sides(s, font)[0]));
            let style = p.style(el, button.pseudo).filter(|b| !b.get_box().clone_display().is_none());
            if let Some((b, font)) = style.and_then(|b| Some((b, p.font(button)?))) {
                let label = if several { "Choose Files" } else { "Choose File" };
                let borders = crate::walk::used_borders(&b);
                let edges = crate::walk::edge_lps(&b).map_or([None; 8], |(edges, _)| edges);
                let [margin, padding]: [[f64; 4]; 2] = [0, 4].map(|k| {
                    std::array::from_fn(|side| edges[k + side].map_or(0.0, |lp| f64::from(lp.resolve(style::values::computed::Length::new(w as f32)).px())))
                });
                let width = p.label_width(font, label).ceil() + borders[1] + borders[3] + padding[1] + padding[3];
                let [over, under] = p.label_sides(&b, font);
                let height = (over + under + borders[0] + borders[2] + padding[0] + padding[2]).min(h);
                // (…on the baseline of the line)
                let above = margin[0] + borders[0] + padding[0] + over;
                line = line.max(above);
                let (before, after) = if reversed { (margin[1], margin[3]) } else { (margin[3], margin[1]) };
                let edge = super::edges::snapped([at(before, width), y + line - above + margin[0], width, height], [p.view.map[4], p.view.map[5]]);
                let piece = Piece::unbroken(&b, edge, borders, padding);
                if b.flags.contains(ComputedValueFlags::HAS_AUTHOR_SPECIFIED_BORDER_BACKGROUND) {
                    p.paint_background(None, el, &b, std::slice::from_ref(&piece), None);
                    let map = p.view.map;
                    p.paint_borders(&b, std::slice::from_ref(&piece), &map);
                } else {
                    p.paint_frame_of(Kind::Button, edge, faint, unit);
                }
                p.label(&b, font, label, edge[0] + borders[3] + padding[3], edge);
                from = before + width + after;
            }
            if let Some(font) = font {
                let width = p.label_width(font, &chosen);
                p.label_on(s, font, &chosen, [at(from, width), y + line]);
            }
        });
    }

    // A date or time field's fields, one after the other, 1px from what is beside them, and the icon of its picker, but
    // where the user can open none.
    fn paint_temporal(&mut self, el: NodeId, s: &ComputedValues, rect: [f64; 4], faint: bool, unit: f64) {
        let Some((node, font)) = self.arena.get(el).zip(self.font(Owner::of(el))) else { return };
        let ty = node.input_type();
        let fixed = faint || node.plain_attr("readonly").is_some();
        let parts = self.arena.temporal_parts(el);
        let [x, y, w, h] = rect;
        self.within(Rounded::square(rect).rings(), |p| {
            let mut pen = x;
            for part in &parts {
                let (text, around) = match part {
                    Part::Text(text) => (*text, 0.0),
                    Part::Field { now, .. } => (&**now, unit),
                };
                p.label(s, font, text, pen + around, rect);
                pen += part_width(font, part, unit);
            }
            // (…a glyph as large as the font, at the end)
            if !fixed {
                let side = font.size;
                p.paint_picker_icon(ty == "time", [x + w - side - 2.0 * unit, y + (h - side) / 2.0, side, side]);
            }
        });
    }
    // A clock, or a calendar.
    fn paint_picker_icon(&mut self, clock: bool, [x, y, side, _]: [f64; 4]) {
        let unit = side / TICK_BOX;
        let at = |(right, down): (f64, f64)| (x + right * unit, y + down * unit);
        let black = || Color::rgba([0; 3], 1.0);
        if clock {
            self.fill_rings(black(), band(round([x + 0.5 * unit, y + 0.5 * unit, 12.0 * unit, 12.0 * unit], 6.0 * unit), 1.2 * unit), true);
            self.fill_rings(black(), line_rings(&[(6.5, 3.5), (6.5, 6.9), (9.0, 8.5)].map(at), false, unit, Vec::new()), false);
        } else {
            let [left, top, wide] = [x + 0.8 * unit, y + 1.8 * unit, 10.6 * unit];
            self.fill_rings(black(), band(round([left, top, wide, wide], unit), 1.1 * unit), true);
            self.fill_shape(black(), &Rounded::square([left, top, wide, 2.2 * unit]));
            for post in [2.4, 8.7] {
                self.fill_shape(black(), &Rounded::square([x + post * unit, y + 0.6 * unit, 1.2 * unit, 1.5 * unit]));
            }
        }
    }
}

// The colour of a meter's bar (HTML §4.10.14: the region its actual value is in, "optimum", "suboptimal" or "even less
// good", by where its optimum point is).
fn gauge(value: f64, low: f64, high: f64, optimum: f64) -> [u8; 3] {
    let region = |v: f64| if v < low { 0i32 } else if v > high { 2 } else { 1 };
    match (region(value), region(optimum)) {
        (at, best) if at == best => [16, 124, 16],
        (0, 2) | (2, 0) => [216, 59, 1],
        _ => [255, 185, 0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gauge_is_coloured_by_how_far_its_value_is_from_the_optimum() {
        let (good, fair, poor) = ([16, 124, 16], [255, 185, 0], [216, 59, 1]);
        // The optimum high, low, and between the boundaries.
        assert_eq!([2.0, 5.0, 8.0].map(|v| gauge(v, 3.0, 7.0, 9.0)), [poor, fair, good]);
        assert_eq!([2.0, 5.0, 8.0].map(|v| gauge(v, 3.0, 7.0, 1.0)), [good, fair, poor]);
        assert_eq!([2.0, 5.0, 8.0].map(|v| gauge(v, 3.0, 7.0, 5.0)), [fair, good, fair]);
    }
    #[test]
    fn a_tick_shows_on_its_accent() {
        assert_eq!(on_accent(&Color::rgba(ACCENT, 1.0)).rgb, [255; 3]);
        assert_eq!(on_accent(&Color::rgba([255, 255, 0], 1.0)).rgb, [0; 3]);
    }
    #[test]
    fn a_bar_runs_as_its_line_does() {
        let along = |vertical, reversed| Along { rect: [10.0, 20.0, 100.0, 50.0], vertical, reversed };
        assert_eq!(along(false, false).part(0.0, 25.0, 8.0), [10.0, 41.0, 25.0, 8.0]);
        assert_eq!(along(false, true).part(0.0, 25.0, 8.0), [85.0, 41.0, 25.0, 8.0]);
        assert_eq!(along(true, false).part(0.0, 25.0, 8.0), [56.0, 20.0, 8.0, 25.0]);
        assert_eq!(along(true, true).part(0.0, 25.0, 8.0), [56.0, 45.0, 8.0, 25.0]);
    }
}
