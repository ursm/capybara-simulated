// A GRID container's walk: the grid its style declares and the lines its items name (`layout::grid::GridSpec`), then its
// items, each its own record, and its out-of-flow children.
use super::*;
use crate::layout::grid::{
    self as grid, AxisSpec, GridSpec, Line, SIDE_AUTO, SIDE_FIT_LENGTH, SIDE_FIT_MATH, SIDE_FIT_PERCENT, SIDE_FLEX, SIDE_LENGTH, SIDE_MATH,
    SIDE_MAX_CONTENT, SIDE_MIN_CONTENT, SIDE_PERCENT, Side,
};
use style::Atom;
use style::values::CustomIdent;
use style::values::computed::{GridLine, GridTemplateComponent, TrackBreadth, TrackSize};
use style::values::generics::grid::{
    GenericGridTemplateComponent as Template, GenericLineNameListValue as NameList, GenericTrackBreadth as Breadth, GenericTrackSize as Size, RepeatCount, TrackListValue,
};

const AUTO: Side = [SIDE_AUTO, 0.0, 0.0];
// A line of the explicit grid with a name, and where it stands (`layout::grid::NAME_*`).
type NamedLine = (Atom, f64, usize);

// The four lines a box names, its columns' and its rows'.
fn lines_of(style: &ComputedValues) -> [GridLine; 4] {
    let pos = style.get_position();
    [&pos.grid_column_start, &pos.grid_column_end, &pos.grid_row_start, &pos.grid_row_end].map(GridLine::clone)
}
// A line's name as the stream carries it, the same number for the same name in every grid of the pass: a subgrid has its
// grid's lines beside its own (§9).
fn number(name: &Atom) -> f64 {
    use std::hash::Hasher;
    let mut hash = rustc_hash::FxHasher::default();
    hash.write(name.as_bytes());
    // (…never 0, which is no name, and exact in an f64)
    (hash.finish() >> 12 | 1) as f64
}
// The named lines of a grid — a subgrid's, with those of the grids it takes its tracks from beside them, which its layout
// places (`layout::grid::Handed`).
#[derive(Default)]
struct LineNames {
    lines: [Vec<NamedLine>; 2],
    inherited: [Vec<Atom>; 2],
}
impl LineNames {
    // A box's lines by their names' numbers: `<name>` alone is an area's line, `<name>-start` or `<name>-end`, where there is
    // one (§8.3).
    fn number(&self, lines: &[GridLine; 4]) -> [Line; 4] {
        std::array::from_fn(|k| {
            let GridLine { ident, line_num, is_span } = &lines[k];
            if ident.0.is_empty() {
                return [*is_span as u8 as f64, *line_num as f64, 0.0];
            }
            let side = || Atom::from(format!("{}-{}", ident.0, if k % 2 == 0 { "start" } else { "end" }));
            let area = (!is_span && *line_num == 0).then(side).filter(|side| {
                self.lines[k / 2].iter().any(|(name, ..)| name == side) || self.inherited[k / 2].contains(side)
            });
            [*is_span as u8 as f64, *line_num as f64, number(area.as_ref().unwrap_or(&ident.0))]
        })
    }
    // …each axis's lines (`AxisSpec::names`): those the numbered `items` name, or `all`, for a subgrid to have them.
    fn written(&self, items: &[[Line; 4]], all: bool) -> [Vec<[f64; 3]>; 2] {
        [0, 1].map(|a| {
            let used = |name: f64| all || items.iter().any(|lines| lines[a * 2][2] == name || lines[a * 2 + 1][2] == name);
            self.lines[a].iter().map(|(name, place, at)| [number(name), *place, *at as f64]).filter(|line| used(line[0])).collect()
        })
    }
}

impl Walk<'_> {
    fn length_side(&mut self, lp: &LengthPercentage, [length, percent, math]: [f64; 3]) -> Result<Side, &'static str> {
        let s = spec(lp)?;
        Ok(match s.prog.as_deref() {
            Some(prog) => [math, self.math(Some(prog)) as f64, 0.0],
            None if lp.has_percentage() => [percent, s.frac, s.px],
            None => [length, s.px, 0.0],
        })
    }
    fn breadth(&mut self, b: &TrackBreadth) -> Result<Side, &'static str> {
        Ok(match b {
            Breadth::Breadth(lp) => self.length_side(lp, [SIDE_LENGTH, SIDE_PERCENT, SIDE_MATH])?,
            Breadth::Flex(fr) => [SIDE_FLEX, f32_exact(fr.0), 0.0],
            Breadth::Auto => AUTO,
            Breadth::MinContent => [SIDE_MIN_CONTENT, 0.0, 0.0],
            Breadth::MaxContent => [SIDE_MAX_CONTENT, 0.0, 0.0],
        })
    }
    // A track's min and max sizing functions (CSS Grid 2 §7.2.1): an `fr` is `minmax(auto, <fr>)`.
    fn track(&mut self, size: &TrackSize) -> Result<[Side; 2], &'static str> {
        Ok(match size {
            Size::Breadth(Breadth::Flex(fr)) => [AUTO, [SIDE_FLEX, f32_exact(fr.0), 0.0]],
            Size::Breadth(b) => [self.breadth(b)?; 2],
            Size::Minmax(min, max) => [self.breadth(min)?, self.breadth(max)?],
            Size::FitContent(Breadth::Breadth(cap)) => [AUTO, self.length_side(cap, [SIDE_FIT_LENGTH, SIDE_FIT_PERCENT, SIDE_FIT_MATH])?],
            Size::FitContent(_) => [AUTO; 2],
        })
    }
    // A `grid-template-columns` / `grid-template-rows` track list, its `repeat(<number>, …)`s written out and its auto
    // repeat as one copy.
    fn template(&mut self, template: &GridTemplateComponent, axis: &mut AxisSpec) -> Step {
        // (…a `subgrid` has its grid's tracks, and is `none` where it has no grid to join (`subgrid`); `masonry` is
        // unratified)
        let Template::TrackList(list) = template else { return Ok(()) };
        for value in &*list.values {
            match value {
                TrackListValue::TrackSize(size) => axis.tracks.push(self.track(size)?),
                TrackListValue::TrackRepeat(repeat) => {
                    let body = repeat.track_sizes.iter().map(|size| self.track(size)).collect::<Result<Vec<_>, _>>()?;
                    let copies = match repeat.count {
                        RepeatCount::Number(n) => grid::repeat_copies(n, axis.tracks.len(), body.len()),
                        RepeatCount::AutoFill | RepeatCount::AutoFit => {
                            let kind = if matches!(repeat.count, RepeatCount::AutoFill) { grid::REPEAT_FILL } else { grid::REPEAT_FIT };
                            axis.repeat = [axis.tracks.len() as f64, body.len() as f64, kind];
                            1
                        }
                    };
                    (0..copies).for_each(|_| axis.tracks.extend(&body));
                }
            }
        }
        Ok(())
    }
    // A `subgrid`'s axis: the lines it names alone, its auto repeat as one copy.
    fn subgrid(template: &GridTemplateComponent, axis: &mut AxisSpec) {
        let Template::Subgrid(list) = template else { return };
        for value in list.line_names.iter() {
            match value {
                NameList::LineNames(_) => axis.areas += 1,
                NameList::Repeat(repeat) => match repeat.count {
                    RepeatCount::Number(n) => axis.areas += grid::repeat_copies(n, axis.areas, repeat.line_names.len()) * repeat.line_names.len(),
                    RepeatCount::AutoFill | RepeatCount::AutoFit => {
                        axis.repeat = [axis.areas as f64, repeat.line_names.len() as f64, grid::REPEAT_FILL];
                        axis.areas += repeat.line_names.len();
                    }
                },
            }
        }
    }
    // The named lines of the grid `style` declares, columns' and rows': its templates', and its areas'.
    fn named_lines(style: &ComputedValues) -> [Vec<NamedLine>; 2] {
        use style::values::computed::GridTemplateAreas as Areas;
        let pos = style.get_position();
        let mut names = [&pos.grid_template_columns, &pos.grid_template_rows].map(|template| {
            let mut lines: Vec<NamedLine> = Vec::new();
            let mut name = |idents: &[CustomIdent], place: f64, at: usize| lines.extend(idents.iter().map(|ident| (ident.0.clone(), place, at)));
            let mut at = 0;
            let list = match template {
                Template::TrackList(list) => list,
                // (…each set of names one line's)
                Template::Subgrid(list) => {
                    for value in list.line_names.iter() {
                        let (sets, copies, place) = match value {
                            NameList::LineNames(names) => (std::slice::from_ref(names), 1, grid::NAME_IN_TEMPLATE),
                            NameList::Repeat(repeat) => match repeat.count {
                                RepeatCount::Number(n) => (&repeat.line_names[..], grid::repeat_copies(n, at, repeat.line_names.len()), grid::NAME_IN_TEMPLATE),
                                RepeatCount::AutoFill | RepeatCount::AutoFit => (&repeat.line_names[..], 1, grid::NAME_IN_REPEAT),
                            },
                        };
                        for _ in 0..copies {
                            let from = if place == grid::NAME_IN_REPEAT { 0 } else { at };
                            sets.iter().enumerate().for_each(|(k, idents)| name(idents, place, from + k));
                            at += sets.len();
                        }
                    }
                    return lines;
                }
                _ => return lines,
            };
            for (k, idents) in list.line_names.iter().enumerate() {
                name(idents, grid::NAME_IN_TEMPLATE, at);
                let Some(value) = list.values.get(k) else { break };
                let TrackListValue::TrackRepeat(repeat) = value else {
                    at += 1;
                    continue;
                };
                let (copies, place) = match repeat.count {
                    RepeatCount::Number(n) => (grid::repeat_copies(n, at, repeat.track_sizes.len()), grid::NAME_IN_TEMPLATE),
                    RepeatCount::AutoFill | RepeatCount::AutoFit => (1, grid::NAME_IN_REPEAT),
                };
                for _ in 0..copies {
                    let from = if place == grid::NAME_IN_REPEAT { 0 } else { at };
                    repeat.line_names.iter().enumerate().for_each(|(k, idents)| name(idents, place, from + k));
                    at += repeat.track_sizes.len();
                }
            }
            lines
        });
        if let Areas::Areas(areas) = &pos.grid_template_areas {
            for area in areas.0.areas.iter() {
                let [start, end] = ["start", "end"].map(|side| Atom::from(format!("{}-{side}", area.name)));
                for (names, range) in names.iter_mut().zip([&area.columns, &area.rows]) {
                    // (…counted from 1)
                    names.push((start.clone(), grid::NAME_OF_AREA, range.start as usize - 1));
                    names.push((end.clone(), grid::NAME_OF_AREA, range.end as usize - 1));
                }
            }
        }
        names
    }

    // In which axes a grid container of `style` is a SUBGRID, its columns and its rows (CSS Grid 2 §9): each one whose
    // template says so, of an item of a grid that is not forced to be an independent formatting context.
    // (…a gap: one of another writing mode than its grid's is none — §9 has its columns be the rows of a grid it is orthogonal
    // to — nor is one of a grid laid out as anything else)
    fn subgridded(&self, id: NodeId, style: &ComputedValues) -> [bool; 2] {
        let pos = style.get_position();
        let templates = [&pos.grid_template_columns, &pos.grid_template_rows].map(|template| matches!(template, Template::Subgrid(_)));
        let joins = templates.contains(&true)
            && style.get_box().clone_display().inside() == DisplayInside::Grid
            && !matches!(style.get_box().clone_position(), Position::Absolute | Position::Fixed)
            && !self.contained(id, style)
            && self.items_container(id, DisplayInside::Grid).is_some()
            && self.wm(id) == self.outer_wm(id);
        templates.map(|subgrid| subgrid && joins)
    }
    // The names of the lines the grid `id`, a subgrid in the axes `subgrid`, takes from the ones it is in.
    fn inherited_names(&self, id: NodeId, subgrid: [bool; 2]) -> [Vec<Atom>; 2] {
        let mut names = [Vec::new(), Vec::new()];
        let (mut at, mut takes) = (id, subgrid);
        while takes.contains(&true) {
            let (Some(parent), Some(style)) = (self.layout_parent(at), self.items_container(at, DisplayInside::Grid)) else { break };
            let lines = Self::named_lines(&style);
            for a in (0..2).filter(|&a| takes[a]) {
                names[a].extend(lines[a].iter().map(|line| line.0.clone()));
            }
            let own = self.subgridded(parent, &style);
            (at, takes) = (parent, [0, 1].map(|a| takes[a] && own[a]));
        }
        names
    }
    // Whether a box is under LAYOUT or PAINT containment, either of which makes it an independent formatting context (CSS
    // Contain 2 §3.2, §3.4) — and so no subgrid (CSS Grid 2 §9).
    fn contained(&self, id: NodeId, style: &ComputedValues) -> bool {
        self.takes_layout_containment(id, style) || style.get_box().contain.contains(style::values::computed::Contain::PAINT)
    }
    fn grid_gap(&mut self, v: &style::values::computed::length::NonNegativeLengthPercentageOrNormal) -> Result<[f64; 3], &'static str> {
        let g = gap(v)?;
        Ok([g.px, g.frac, g.prog.as_deref().map_or(f64::NAN, |prog| self.math(Some(prog)) as f64)])
    }

    // The grid `id` declares and its items' lines, with the items in `order` and the out-of-flow children.
    #[allow(clippy::type_complexity)]
    fn grid_spec(&mut self, id: NodeId, style: &ComputedValues) -> Result<(GridSpec, Vec<(i32, FlexItem)>, Vec<NodeId>), &'static str> {
        use style::values::computed::GridTemplateAreas as Areas;
        use style::values::specified::position::GridAutoFlow;
        use style::values::generics::length::GenericLengthPercentageOrNormal as OrNormal;
        let pos = style.get_position();
        let (mut items, oof) = self.box_items(id, false)?;
        items.sort_by_key(|&(order, _)| order);
        let subgrid = self.subgridded(id, style);
        let mut holds_subgrids = false;
        let mut lines = Vec::with_capacity(items.len());
        for (_, item) in &items {
            let FlexItem::Element(c) = item else {
                lines.push(None);
                continue;
            };
            let own = self.style(*c)?;
            let mut named = lines_of(&own);
            let templates = [&own.get_position().grid_template_columns, &own.get_position().grid_template_rows];
            // (…"if it has an automatic grid span, then its used grid span is taken from the number of explicit tracks
            // specified for that axis by its grid-template-* properties, floored at one")
            for (a, subgrid) in self.subgridded(*c, &own).into_iter().enumerate().filter(|&(_, subgrid)| subgrid) {
                holds_subgrids |= subgrid;
                if named[a * 2].is_auto() && named[a * 2 + 1].is_auto() {
                    let mut own = AxisSpec::default();
                    Self::subgrid(templates[a], &mut own);
                    let written = own.areas - own.repeat[1] as usize;
                    named[a * 2].is_span = true;
                    named[a * 2].line_num = written.saturating_sub(1).max(1) as i32;
                }
            }
            lines.push(Some(named));
        }
        // (…the lines' names only where an item names one, or a subgrid's may)
        let named = holds_subgrids || lines.iter().flatten().flatten().any(|line| !line.ident.0.is_empty());
        let mut spec = GridSpec {
            by_column: pos.grid_auto_flow.contains(GridAutoFlow::COLUMN),
            dense: pos.grid_auto_flow.contains(GridAutoFlow::DENSE),
            ..Default::default()
        };
        spec.subgrid = subgrid;
        for (a, (axis, (template, autos, gap))) in spec.axes.iter_mut().zip([
            (&pos.grid_template_columns, &pos.grid_auto_columns, &pos.column_gap),
            (&pos.grid_template_rows, &pos.grid_auto_rows, &pos.row_gap),
        ]).enumerate() {
            axis.gap = self.grid_gap(gap)?;
            if subgrid[a] {
                Self::subgrid(template, axis);
                if matches!(gap, OrNormal::Normal) {
                    axis.gap[0] = f64::NAN;
                }
                continue;
            }
            self.template(template, axis)?;
            axis.auto = autos.0.iter().map(|size| self.track(size)).collect::<Result<_, _>>()?;
        }
        if let Areas::Areas(areas) = &pos.grid_template_areas {
            for (a, tracks) in [areas.0.width as usize, areas.0.strings.len()].into_iter().enumerate().filter(|&(a, _)| !subgrid[a]) {
                spec.axes[a].areas = tracks;
            }
        }
        let names = if named { LineNames { lines: Self::named_lines(style), inherited: self.inherited_names(id, subgrid) } } else { Default::default() };
        spec.items = lines.iter().map(|lines| lines.as_ref().map_or([[0.0; 3]; 4], |lines| names.number(lines))).collect();
        [spec.axes[0].names, spec.axes[1].names] = names.written(&spec.items, holds_subgrids);
        Ok((spec, items, oof))
    }

    // The lines an out-of-flow box of `style` names in `cb`, its containing block, left in the stream where that is a grid
    // (`Input::area_start`): where in it, −1 for none.
    pub(super) fn grid_area(&mut self, cb: NodeId, style: &ComputedValues) -> Result<i32, &'static str> {
        let lines = lines_of(style);
        if lines.iter().all(|line| line.is_span || line.is_auto()) {
            return Ok(-1);
        }
        let Some(&at) = self.rec_index.get(&cb).filter(|&&at| self.inputs[at as usize].display == crate::layout::DISPLAY_GRID) else { return Ok(-1) };
        let named = lines.iter().any(|line| !line.ident.0.is_empty());
        let names = if named {
            let style = self.style(cb)?;
            LineNames { lines: Self::named_lines(&style), inherited: self.inherited_names(cb, self.subgridded(cb, &style)) }
        } else {
            LineNames::default()
        };
        let box_lines = names.number(&lines);
        let [columns, rows] = names.written(&[box_lines], false);
        let [start, end, top, bottom] = box_lines;
        let holds = self.inputs[at as usize].grid_start as usize + grid::GRID_HOLDS_AREAS;
        self.grids[holds] = 1.0;
        let area = self.grids.len() as i32;
        grid::write_area(&[([start, end], columns), ([top, bottom], rows)], &mut self.grids);
        Ok(area)
    }

    pub(super) fn grid(&mut self, id: NodeId, idx: i32, style: &ComputedValues) -> Step {
        let pos = style.get_position();
        let (spec, items, oof) = self.grid_spec(id, style)?;
        let grid_start = self.grids.len() as i32;
        spec.write(&mut self.grids);
        // (…its `justify-content` and `align-content`: `normal` / `stretch` stretches its auto tracks, any other
        // distributes them in what they leave)
        let reversed = starts_at_right(style);
        let content = |flags: style::values::specified::align::AlignFlags| {
            use crate::layout::{GRID_CENTER, GRID_END, GRID_SPACE_AROUND, GRID_SPACE_BETWEEN, GRID_SPACE_EVENLY, GRID_START, GRID_STRETCH};
            let code = match align_kw(flags) {
                Kw::Normal | Kw::Stretch | Kw::Auto => GRID_STRETCH,
                Kw::Center => GRID_CENTER,
                Kw::End | Kw::FlexEnd => GRID_END,
                // (…the inline axis's alone: a physical side)
                Kw::Left if reversed => GRID_END,
                Kw::Right if !reversed => GRID_END,
                Kw::SpaceBetween => GRID_SPACE_BETWEEN,
                Kw::SpaceAround => GRID_SPACE_AROUND,
                Kw::SpaceEvenly => GRID_SPACE_EVENLY,
                _ => GRID_START,
            };
            safe_code(flags, code)
        };
        let r = &mut self.inputs[idx as usize];
        if spec.subgrid.contains(&true) {
            *r = r.subgridded(spec.subgrid);
        }
        r.display = crate::layout::DISPLAY_GRID;
        r.grid_start = grid_start;
        r.grid_justify = content(pos.justify_content.primary());
        r.grid_align = content(pos.align_content.primary());
        // (…an item spliced back from the last pass where it can be, as a block child is (`child_box`) — but a subgrid, whose
        // lines have the names its container gives them)
        let part = Part::GridItem([pos.justify_items.computed.0.0.bits(), pos.align_items.0.bits(), reversed as u8]);
        for (_, item) in &items {
            match item {
                FlexItem::Element(c) if self.subgridded(*c, &*self.style(*c)?).contains(&true) => self.record(*c, idx)?,
                FlexItem::Element(c) => self.child_box(*c, idx, style, part)?,
                item => self.anonymous_item(id, idx, style, item)?,
            }
        }
        for &c in &oof {
            self.out_of_flow(c, idx)?;
        }
        Ok(())
    }
}
