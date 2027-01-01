// A RUBY container's walk (CSS Ruby 1 §2): what it holds sorted into segments — bases, and the annotations over them, a level for
// each annotation container — and each column of a segment, a base with its annotations, recorded as one box on the line
// (`layout::ruby`), or the whole segment where an annotation is over several of its bases.
use super::*;
use crate::layout::ruby::{Head, Part, Type, ALIGN_AROUND, ALIGN_BETWEEN, ALIGN_CENTER, ALIGN_START, OVER_SPACES, OVER_TEXT, PART_BESIDE, PART_CONTAINER, PART_CONTENT, PART_HIDDEN, PART_SPACE};
use crate::layout::DISPLAY_RUBY;
use style::computed_values::ruby_align::T as RubyAlign;
use style::computed_values::visibility::T as Visibility;
use style::computed_values::ruby_merge::T as RubyMerge;
use style::values::specified::text::{RubyOverhang, RubyPosition};

const NBSP: u16 = 0xA0;

// What the inline content of a ruby container takes of the element it is in, as `Walk::gather`'s arguments: that element, the
// style and the font its text takes, its `white-space` mode, its wrap mode and its shift.
#[derive(Clone, Copy)]
pub(super) struct Around<'a> {
    pub(super) container: NodeId,
    pub(super) style: &'a ComputedValues,
    pub(super) font: &'a FontInfo,
    pub(super) ws_mode: u8,
    pub(super) wrap: u8,
    pub(super) shift: Raise,
}
// A base or an annotation: an element of that display, or the anonymous box around inline content.
struct RubyBox {
    element: Option<NodeId>,
    kids: Vec<NodeId>,
    // (…and the white space before a base, or before an annotation, between it and the last)
    space: Vec<NodeId>,
}
impl RubyBox {
    fn of(element: NodeId) -> RubyBox {
        RubyBox { element: Some(element), kids: Vec::new(), space: Vec::new() }
    }
    fn around(kids: Vec<NodeId>) -> RubyBox {
        RubyBox { element: None, kids, space: Vec::new() }
    }
}
// The annotations of one container, an element or an anonymous one: one over each base, or one over all of them.
#[derive(Default)]
struct RubyLevel {
    container: Option<NodeId>,
    boxes: Vec<RubyBox>,
    spans: bool,
}
#[derive(Default)]
pub(super) struct Segment {
    // (…the element of `display: ruby-base-container` its bases are in)
    container: Option<NodeId>,
    bases: Vec<RubyBox>,
    levels: Vec<RubyLevel>,
    // (…what is out of the flow after any of them)
    apart: Vec<NodeId>,
}

// Whether `inside` is that of a box only a ruby container holds (CSS Ruby 1 §2.1).
pub(crate) fn is_ruby_internal(inside: DisplayInside) -> bool {
    matches!(inside, DisplayInside::RubyBase | DisplayInside::RubyText | DisplayInside::RubyBaseContainer | DisplayInside::RubyTextContainer)
}
fn align_code(style: &ComputedValues) -> u8 {
    match style.get_inherited_text().ruby_align {
        RubyAlign::Start => ALIGN_START,
        RubyAlign::Center => ALIGN_CENTER,
        RubyAlign::SpaceBetween => ALIGN_BETWEEN,
        RubyAlign::SpaceAround => ALIGN_AROUND,
    }
}

impl Walk<'_> {
    // The element of the text block at record `idx` where that is a ruby container by its style, a `block ruby`: its block
    // holds the container's contents (§2.1).
    pub(super) fn holds_ruby(&self, idx: i32, style: &ComputedValues) -> Option<NodeId> {
        let nid = self.inputs[idx as usize].nid;
        NodeId::from_i64(nid as i64).filter(|_| nid >= 0.0 && matches!(style.get_box().clone_display().inside(), DisplayInside::Ruby))
    }
    // How many of `kids`, the first of them a ruby box in no ruby container, one anonymous container holds: those after it, with
    // the white space between them (§2.2).
    pub(super) fn stray_ruby(&self, kids: &[NodeId]) -> Result<usize, &'static str> {
        let mut to = 1;
        for (at, &c) in kids.iter().enumerate().skip(1) {
            let node = self.node(c);
            match node.kind {
                NodeKind::Text if !has_content(&node.data) => {}
                NodeKind::Element if self.ruby_inside(c, &*self.style(c)?).is_some() => to = at + 1,
                _ => break,
            }
        }
        Ok(to)
    }
    // The ruby display of the child `c` of a ruby container, where that is one only ruby has, and `c` takes it: a button and a
    // fieldset have a layout of their own.
    pub(super) fn ruby_inside(&self, c: NodeId, style: &ComputedValues) -> Option<DisplayInside> {
        let inside = style.get_box().clone_display().inside();
        (is_ruby_internal(inside) && !matches!(self.node(c).rendering_tag(), "button" | "fieldset") && !replaced_or_control(self.arena, c, self.node(c))).then_some(inside)
    }
    // The contents `kids` of a ruby container — or a run of stray ruby boxes, which an anonymous one holds — on the lines `g`
    // gathers.
    pub(super) fn gather_ruby(&mut self, kids: &[NodeId], around: Around, g: &mut Gather) -> Step {
        let mut segment = Segment::default();
        let mut loose: Vec<NodeId> = Vec::new();
        // (…whether anything of it came before: the white space at its start and end is none, §2.4)
        let mut begun = false;
        for &c in kids {
            let node = self.node(c);
            if node.kind != NodeKind::Element {
                if node.kind == NodeKind::Text {
                    loose.push(c);
                }
                continue;
            }
            let style = self.style(c)?;
            let b = style.get_box();
            if b.clone_display().is_none() {
                continue;
            }
            // (…out of the ruby's flow: in the inline content it is after, or after the segment)
            if matches!(b.clone_position(), Position::Absolute | Position::Fixed) || b.clone_float() != Float::None {
                if !self.is_blank(&loose, around.ws_mode)? {
                    loose.push(c);
                } else if !segment.bases.is_empty() || !segment.levels.is_empty() {
                    segment.apart.push(c);
                } else {
                    self.gather(&[c], around.style, around.font, around.ws_mode, around.wrap, around.shift, g)?;
                }
                continue;
            }
            let Some(inside) = self.ruby_inside(c, &style) else {
                loose.push(c);
                continue;
            };
            let blank = self.is_blank(&loose, around.ws_mode)?;
            if !begun && blank {
                loose.clear();
            }
            begun = true;
            match inside {
                DisplayInside::RubyBase => {
                    let space = if blank { std::mem::take(&mut loose) } else { Vec::new() };
                    self.loose_base(&mut loose, &mut segment, around, g)?;
                    if !segment.levels.is_empty() || segment.container.is_some() {
                        self.segment(std::mem::take(&mut segment), around, g)?;
                    }
                    segment.bases.push(RubyBox { space, ..RubyBox::of(c) });
                }
                DisplayInside::RubyBaseContainer => {
                    let space = if blank { std::mem::take(&mut loose) } else { Vec::new() };
                    self.loose_base(&mut loose, &mut segment, around, g)?;
                    self.segment(std::mem::take(&mut segment), around, g)?;
                    self.gather(&space, around.style, around.font, around.ws_mode, around.wrap, around.shift, g)?;
                    let kids = self.contents(c)?;
                    segment = Segment { container: Some(c), bases: self.boxes_among(&kids, DisplayInside::RubyBase)?, ..Segment::default() };
                }
                DisplayInside::RubyText => {
                    // (…the white space before it, between it and its base, is none: §2.4)
                    let space = if blank { std::mem::take(&mut loose) } else { Vec::new() };
                    self.loose_base(&mut loose, &mut segment, around, g)?;
                    match segment.levels.last_mut().filter(|level| level.container.is_none()) {
                        Some(level) => level.boxes.push(RubyBox { space, ..RubyBox::of(c) }),
                        None => segment.levels.push(RubyLevel { boxes: vec![RubyBox::of(c)], ..RubyLevel::default() }),
                    }
                }
                _ => {
                    if blank {
                        loose.clear();
                    }
                    self.loose_base(&mut loose, &mut segment, around, g)?;
                    let kids = self.contents(c)?;
                    let mut paired = false;
                    for &kid in &kids {
                        paired |= self.node(kid).kind == NodeKind::Element && self.ruby_inside(kid, &*self.style(kid)?) == Some(DisplayInside::RubyText);
                    }
                    let boxes = if paired { self.boxes_among(&kids, DisplayInside::RubyText)? } else { vec![RubyBox::of(c)] };
                    segment.levels.push(RubyLevel { container: Some(c), boxes, spans: !paired });
                }
            }
        }
        if !self.is_blank(&loose, around.ws_mode)? {
            self.loose_base(&mut loose, &mut segment, around, g)?;
        }
        self.segment(segment, around, g)
    }
    // Whether `kids` hold nothing but white space that collapses.
    fn is_blank(&self, kids: &[NodeId], ws_mode: u8) -> Result<bool, &'static str> {
        for &c in kids {
            let node = self.node(c);
            if node.kind != NodeKind::Text || has_content(&node.data) || !node.data.is_empty() && preserving(self.text_ws_mode(c, ws_mode)?) {
                return Ok(false);
            }
        }
        Ok(true)
    }
    // The inline content before a ruby box, a base of its own: in the segment so far, or in the next where that has annotations.
    fn loose_base(&mut self, loose: &mut Vec<NodeId>, segment: &mut Segment, around: Around, g: &mut Gather) -> Step {
        if loose.is_empty() {
            return Ok(());
        }
        if !segment.levels.is_empty() || segment.container.is_some() {
            self.segment(std::mem::take(segment), around, g)?;
        }
        segment.bases.push(RubyBox::around(std::mem::take(loose)));
        Ok(())
    }
    // What a base or an annotation container holds: its text and the elements that have a box.
    fn contents(&self, container: NodeId) -> Result<Vec<NodeId>, &'static str> {
        let mut out = Vec::new();
        for c in self.children(container) {
            let holds = match self.node(c).kind {
                NodeKind::Text => true,
                NodeKind::Element => !self.style(c)?.get_box().clone_display().is_none(),
                _ => false,
            };
            if holds {
                out.push(c);
            }
        }
        Ok(out)
    }
    // The boxes of a base or an annotation container: those of its own kind, and an anonymous one around what else is between them.
    fn boxes_among(&self, kids: &[NodeId], kind: DisplayInside) -> Result<Vec<RubyBox>, &'static str> {
        let mut boxes: Vec<RubyBox> = Vec::new();
        let mut loose = Vec::new();
        let close = |loose: &mut Vec<NodeId>, boxes: &mut Vec<RubyBox>, walk: &Self| -> Step {
            let kids = std::mem::take(loose);
            if !walk.is_blank(&kids, WS_NORMAL)? {
                boxes.push(RubyBox::around(kids));
            }
            Ok(())
        };
        for &c in kids {
            if self.node(c).kind == NodeKind::Element && self.ruby_inside(c, &*self.style(c)?) == Some(kind) {
                close(&mut loose, &mut boxes, self)?;
                boxes.push(RubyBox::of(c));
            } else {
                loose.push(c);
            }
        }
        close(&mut loose, &mut boxes, self)?;
        Ok(boxes)
    }

    // A segment on the lines, inside its base container's box where it has an element of one.
    fn segment(&mut self, mut segment: Segment, around: Around, g: &mut Gather) -> Step {
        let apart = std::mem::take(&mut segment.apart);
        match segment.container.take() {
            None => self.units(segment, around, g)?,
            Some(container) => {
                let style = self.style(container)?;
                let outer = self.ruby_segment.replace(segment);
                let done = self.inline_child(container, &style, around.ws_mode, around.shift, g);
                self.ruby_segment = outer;
                done?;
            }
        }
        self.gather(&apart, around.style, around.font, around.ws_mode, around.wrap, around.shift, g)
    }
    // …its columns.
    pub(super) fn units(&mut self, segment: Segment, around: Around, g: &mut Gather) -> Step {
        let Segment { bases, levels, .. } = segment;
        // (…bases with no annotations: their text on the line as any, which may break in it)
        if levels.is_empty() && bases.iter().all(|base| base.element.is_none()) {
            let from = g.runs.len();
            for base in bases {
                self.gather(&base.kids, around.style, around.font, around.ws_mode, around.wrap, around.shift, g)?;
            }
            for run in &mut g.runs[from..] {
                match run {
                    Pending::Text { text, ws, .. } if preserving(*ws) => join_lines(text),
                    _ => {}
                }
            }
            return Ok(());
        }
        let columns = levels.iter().filter(|level| !level.spans).map(|level| level.boxes.len()).chain([bases.len(), 1]).max().unwrap_or(1);
        // (…its number where its first record is under its block's, which no other segment on the lines has)
        let number = self.inputs.len() - g.idx as usize;
        let mut whole = columns > 1 && levels.iter().any(|level| level.spans);
        for level in &levels {
            if columns > 1 && !level.spans {
                let merge = match level.container {
                    Some(of) => self.style(of)?.get_inherited_text().ruby_merge,
                    None => around.style.get_inherited_text().ruby_merge,
                };
                whole |= merge == RubyMerge::Merge;
            }
        }
        if whole {
            return self.unit(number, 0..columns, &bases, &levels, around, g);
        }
        for column in 0..columns {
            if let Some(space) = bases.get(column).map(|base| &base.space).filter(|space| !space.is_empty()) {
                self.gather(space, around.style, around.font, around.ws_mode, around.wrap, around.shift, g)?;
            } else if let Some(space) = levels.iter().find_map(|level| level.boxes.get(column).map(|b| &b.space).filter(|space| !space.is_empty())) {
                // (…white space between two annotations, where none is between their bases: an annotation over a base of nothing, §2.4)
                let over = RubyLevel { boxes: vec![RubyBox::around(space.clone())], ..RubyLevel::default() };
                self.unit(number, 0..1, &[], &[over], around, g)?;
            }
            self.unit(number, column..column + 1, &bases, &levels, around, g)?;
        }
        Ok(())
    }
    // One unit: the columns `columns` of a segment.
    fn unit(&mut self, segment: usize, columns: std::ops::Range<usize>, bases: &[RubyBox], levels: &[RubyLevel], around: Around, g: &mut Gather) -> Step {
        let Around { container, style, font, ws_mode, wrap, shift } = around;
        let outer = std::mem::take(&mut self.floats_of_ruby);
        let at = self.inputs.len() as i32;
        // (…no containing block of what is in its bases, whose percentage heights are of the block's: Chrome and Firefox)
        self.push_record(Input { display: DISPLAY_RUBY, anon_group: true, ..self.anonymous_record(container, g.idx, style) });
        let count = columns.len();
        let mut parts: Vec<Part> = Vec::new();
        let empty = RubyBox::around(Vec::new());
        let mut text: Option<Vec<u16>> = Some(Vec::new());
        let mut spaced = false;
        for column in columns.clone() {
            // (…the space a base ends in stays, and the one it starts in where it is not at the start or after another: Firefox)
            let after_space = parts.is_empty() && ends_in_space(&g.runs) || !parts.is_empty();
            let base = bases.get(column).unwrap_or(&empty);
            // (…with the `::first-letter` of the line where that is in it)
            let letter = g.letter.take_if(|letter| base.element.as_slice().iter().chain(&base.kids).any(|&at| self.holds(at, letter.text)));
            let mut part = self.ruby_box(base, at, around, letter.map(|letter| letter.of), !after_space, g)?;
            self.inputs[part.0 as usize].anon_group = true;
            spaced = part.2;
            let run_start = self.inputs[part.0 as usize].run_start.max(0) as usize;
            let runs = run_start..run_start + self.inputs[part.0 as usize].run_count.max(0) as usize;
            for k in runs {
                match (self.runs[k].kind, &self.run_texts[k]) {
                    (RUN_TEXT, Some(own)) => text.iter_mut().for_each(|text| text.extend_from_slice(own)),
                    (RUN_ATOMIC, _) => text = None,
                    _ => {}
                }
            }
            (part.1.column, part.1.span) = (column - columns.start, 1);
            parts.push(part.1);
        }
        let mut above = 0;
        let mut below = 0;
        let mut last_over = false;
        for level in levels {
            let of = level.container.or_else(|| level.boxes.first().and_then(|b| b.element));
            let of = self.style(of.unwrap_or(container))?;
            // (…what an anonymous container is styled by: the ruby's own style)
            if let Some(container) = level.container {
                self.first_style(container, g);
            }
            let text = if level.container.is_some() { of.get_inherited_text() } else { style.get_inherited_text() };
            let position = text.ruby_position;
            let first = above == 0 && below == 0;
            let over = match position {
                RubyPosition::Under => false,
                RubyPosition::AlternateOver => first || !last_over,
                RubyPosition::AlternateUnder => !first && !last_over,
                _ => true,
            };
            let level_at = if over { above += 1; above } else { below -= 1; below };
            last_over = over;
            let beside = position == RubyPosition::InterCharacter && self.wm(container) == crate::writing_modes::WM_HORIZONTAL_TB;
            let kind = if beside { PART_BESIDE } else { PART_CONTENT };
            // (…an annotation container's own box, under what it holds: as wide as the columns of its units on the line of the first
            // (`layout::ruby::contain`), and its annotations tall)
            if let Some(holder) = level.container.filter(|_| !level.spans && columns.start == 0) {
                let rec = self.anonymous_record(container, at, &of);
                self.push_record(Input { nid: holder.to_f64(), ..rec });
                self.rec_index.insert(holder, self.inputs.len() as i32 - 1);
                self.inputs.last_mut().unwrap().display = DISPLAY_BLOCK;
                parts.push(Part { kind: PART_CONTAINER, level: level_at, column: 0, span: count, overhang: OVER_TEXT, marks: [0.0; 2], types: Type::NONE });
            }
            let merged = text.ruby_merge == RubyMerge::Merge && !level.spans && count > 1;
            if level.spans || merged {
                // (…`ruby-merge: merge`: all the annotations in one box, on one line)
                let all = RubyBox::around(if merged { level.boxes.iter().flat_map(|b| b.element.iter().chain(&b.kids)).copied().collect() } else { Vec::new() });
                let holder = Around { style: &of, ..around };
                let outer = std::mem::replace(&mut self.ruby_merged, level.boxes.iter().filter(|_| merged).filter_map(|b| b.element).collect());
                let made = self.ruby_box(if merged { &all } else { &level.boxes[0] }, at, holder, None, false, g);
                self.ruby_merged = outer;
                let mut part = made?.1;
                (part.level, part.kind, part.column, part.span) = (level_at, if self.is_collapsed(&of) { PART_HIDDEN } else { kind }, 0, count);
                parts.push(part);
                continue;
            }
            for column in columns.clone() {
                let Some(annotation) = level.boxes.get(column) else { continue };
                let holder = Around { style: &of, ..around };
                let space = annotation.element.is_none() && self.is_blank(&annotation.kids, WS_NORMAL)?;
                let mut part = self.ruby_box(annotation, at, holder, None, space, g)?.1;
                let kind = match self.is_hidden(annotation, bases.get(column), &of)? {
                    true => PART_HIDDEN,
                    false if space => PART_SPACE,
                    false => kind,
                };
                (part.level, part.kind, part.column, part.span) = (level_at, kind, column - columns.start, 1);
                parts.push(part);
            }
        }
        // (…after what its parts put on the stream, as they have their own)
        self.inputs[at as usize].grid_start = self.grids.len() as i32;
        let central = self.central_baseline(at, style);
        Head { columns: count, segment, types: types_of(font, central) }.write(&mut self.grids);
        parts.iter().for_each(|part| part.write(&mut self.grids));
        self.add_chain_rel(at, g.rel.as_ref());
        let text = text.filter(|text| spaced || has_content(text)).map(|text| {
            // (…as the line breaks before it and after it by, its own edges)
            let from = text.iter().position(|&u| !is_css_ws(u) && u != NBSP).unwrap_or(text.len());
            let to = text.iter().rposition(|&u| !is_css_ws(u) && u != NBSP).map_or(text.len(), |at| at + 1);
            text[from.min(to)..to].iter().copied().chain(spaced.then_some(0x20)).collect()
        });
        g.runs.push(Pending::Atomic { ws: ws_mode, rec: at, shift: shift[0], moved: shift[1] - shift[0], code: 0, figure: 0.0, line_mode: 0, text });
        g.makes_line = true;
        let floats = std::mem::replace(&mut self.floats_of_ruby, outer);
        self.gather(&floats, style, font, ws_mode, wrap, shift, g)
    }
    // Whether `text` is in `node`, or is it.
    fn holds(&self, node: NodeId, text: NodeId) -> bool {
        std::iter::successors(Some(text), |&at| self.parent_of(at)).any(|at| at == node)
    }
    // Whether `annotation` is hidden (§2.6): one of `visibility: collapse`, or of the very text of its `base` — where that
    // is any: an image over another has none (css-ruby/br-clear-all-001.html, and Chrome; Firefox hides it).
    fn is_hidden(&self, annotation: &RubyBox, base: Option<&RubyBox>, around: &ComputedValues) -> Result<bool, &'static str> {
        let collapsed = match annotation.element {
            Some(el) => self.is_collapsed(&*self.style(el)?),
            None => self.is_collapsed(around),
        };
        let text = |b: &RubyBox| match b.element {
            Some(el) => self.arena.text_content(el),
            None => b.kids.iter().flat_map(|&kid| self.arena.text_content(kid)).collect(),
        };
        let own = text(annotation);
        Ok(collapsed || has_content(&own) && base.is_some_and(|base| text(base) == own))
    }
    fn is_collapsed(&self, style: &ComputedValues) -> bool {
        style.get_inherited_box().visibility == Visibility::Collapse
    }
    // A base's or an annotation's record under the unit `at`: a block of lines as wide as its columns, whatever `width` or `height`
    // it declares (CSS Ruby 1 §3.3) and with no `text-indent`: its record's index, what it is to the unit, and whether it ends in
    // a space that collapses.
    fn ruby_box(&mut self, of: &RubyBox, at: i32, around: Around, letter: Option<FirstLetter>, leads: bool, g: &mut Gather) -> Result<(i32, Part, bool), &'static str> {
        let rec = self.inputs.len() as i32;
        self.ruby_marks = [0.0; 2];
        let own = of.element.map(|el| self.style(el)).transpose()?;
        let style: &ComputedValues = own.as_deref().unwrap_or(around.style);
        // (…on the first line of its block, and inheriting as an inline box there does)
        let first = match of.element {
            Some(el) => self.first_style(el, g),
            None => g.first.as_ref().map(|first| first.boxes.get(&around.container).unwrap_or(&first.root).clone()),
        };
        let line = first.filter(|first| !same_type(first, style)).map(|root| FirstLine { pseudo: root.clone(), root });
        let on_first = line.as_ref().map(|line| line.root.clone());
        self.firsts = Firsts { line, letter };
        self.hoists = Some(rec);
        match of.element {
            Some(el) => self.record(el, at)?,
            None => {
                let record = Input { keeps_line: crate::layout::KEEPS_LINE_BOX, ..self.anonymous_record(around.container, at, style) };
                self.anonymous_block(record, &of.kids, style)?;
            }
        }
        (self.firsts, self.hoists) = (Firsts::default(), None);
        self.floats_of_ruby.append(&mut self.hoisted);
        let marks = std::mem::take(&mut self.ruby_marks);
        let central = self.central_baseline(rec, style);
        let font = self.line_font(style, style, central, on_first.as_deref())?;
        let nan = f64::NAN;
        let r = &mut self.inputs[rec as usize];
        [r.width, r.height, r.min_w, r.max_w, r.min_h, r.max_h] = [nan; 6];
        [r.decl_w, r.decl_min_w, r.decl_max_w, r.decl_h, r.decl_min_h, r.decl_max_h] = [nan; 6];
        (r.pct_sizes, r.stretch_sizes, r.width_kw, r.height_kw) = ([nan; 6], [false; 6], 0, 0);
        (r.height_bound_kw, r.bound_kw, r.aspect, r.pct_h_decl) = ([0; 2], [0; 2], 0.0, false);
        (r.indent_px, r.indent_frac, r.indent_math) = (0.0, 0.0, crate::layout::NO_MATH);
        r.text_align = LineAlign::every(align_code(style));
        r.keeps_line = crate::layout::KEEPS_LINE_BOX;
        let spaced = self.keep_edge_spaces(rec, leads);
        self.join_lines(rec);
        let overhang = if style.get_inherited_text().ruby_overhang == RubyOverhang::Spaces { OVER_SPACES } else { OVER_TEXT };
        Ok((rec, Part { kind: PART_CONTENT, level: 0, column: 0, span: 1, overhang, marks, types: types_of(&font, central) }, spaced))
    }
    // The collapsible space the lines of the base or the annotation at record `rec` end in, and the one they start in where it
    // `leads`, kept: a base's is between it and what comes after it in the ruby, not at an edge of a line (§2.4).
    fn keep_edge_spaces(&mut self, rec: i32, leads: bool) -> bool {
        let n = &self.inputs[rec as usize];
        if n.display != DISPLAY_TEXT_BLOCK {
            return false;
        }
        let runs = n.run_start.max(0) as usize..(n.run_start + n.run_count).max(0) as usize;
        // (…the last one before its content and the first after it, by the run each is in)
        let (mut before, mut after) = (None, None);
        let mut content = false;
        for k in runs.filter(|&k| !matches!(self.runs[k].kind, RUN_OPEN | RUN_CLOSE)) {
            let Some(text) = self.run_texts[k].as_deref().filter(|_| self.runs[k].kind == RUN_TEXT && !preserving(self.runs[k].ws_mode)) else {
                (content, after) = (true, None);
                continue;
            };
            for (at, &u) in text.iter().enumerate() {
                match is_css_ws(u) {
                    true if content => after = after.or(Some((k, at))),
                    true => before = Some((k, at)),
                    false => (content, after) = (true, None),
                }
            }
        }
        for (k, at) in before.filter(|_| leads).into_iter().chain(after) {
            let mut kept: Vec<u16> = self.run_texts[k].as_deref().unwrap_or_default().to_vec();
            kept[at] = NBSP;
            self.run_texts[k] = Some(kept.into());
        }
        after.is_some() || !content && before.is_some() && leads
    }
    // The lines of the base or the annotation at record `rec` made one.
    fn join_lines(&mut self, rec: i32) {
        let n = &self.inputs[rec as usize];
        if n.display != DISPLAY_TEXT_BLOCK {
            return;
        }
        for k in n.run_start.max(0) as usize..(n.run_start + n.run_count).max(0) as usize {
            if let Some(text) = self.run_texts[k].as_mut().filter(|text| preserving(self.runs[k].ws_mode) && text.contains(&0x0A)) {
                let mut own = text.to_vec();
                join_lines(&mut own);
                *text = own.into();
            }
        }
    }
}
// A line feed that a ruby's text keeps is a space (§2.2, "Suppress line breaks"; Chrome and Firefox), as a `<br>` is nothing in it
// (`Walk::inline_child`: Firefox, where Chrome has a space).
fn join_lines(text: &mut [u16]) {
    text.iter_mut().filter(|u| **u == 0x0A).for_each(|u| *u = 0x20);
}
// The type of a box of `font`, on any line and on a styled first one.
fn types_of(font: &FontInfo, central: bool) -> [Type; 2] {
    let of = |content_asc: f64, content_h: f64, size: f64| Type { content_asc: if central { central_ascent(content_h) } else { content_asc }, content_h, size };
    let own = of(font.content_asc, font.content_h, font.size);
    [own, font.first.map_or(own, |first| of(first.content_asc, first.content_h, first.size))]
}
// Whether what the lines have so far ends in a space that collapses, or there is nothing yet.
fn ends_in_space(runs: &[Pending]) -> bool {
    for run in runs.iter().rev() {
        match run {
            Pending::Text { text, ws, .. } => return !preserving(*ws) && text.last().is_some_and(|&u| is_css_ws(u)),
            Pending::Open { .. } | Pending::Close { .. } | Pending::Oof { .. } | Pending::Float { .. } => {}
            Pending::Atomic { text: Some(text), .. } => return text.last() == Some(&0x20),
            _ => return false,
        }
    }
    true
}
