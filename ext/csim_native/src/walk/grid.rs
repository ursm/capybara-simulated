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
    GenericGridTemplateComponent as Template, GenericTrackBreadth as Breadth, GenericTrackSize as Size, RepeatCount, TrackListValue,
};

const AUTO: Side = [SIDE_AUTO, 0.0, 0.0];
// A line of the explicit grid with a name, and where it stands (`layout::grid::NAME_*`).
type NamedLine = (Atom, f64, usize);

// The four lines a box names, its columns' and its rows'.
fn lines_of(style: &ComputedValues) -> [GridLine; 4] {
    let pos = style.get_position();
    [&pos.grid_column_start, &pos.grid_column_end, &pos.grid_row_start, &pos.grid_row_end].map(GridLine::clone)
}
// The named lines of a grid, and the names of them that are used, numbered from 1.
struct LineNames {
    lines: [Vec<NamedLine>; 2],
    used: Vec<Atom>,
}
impl LineNames {
    // A box's lines by their names' numbers: `<name>` alone is an area's line, `<name>-start` or `<name>-end`, where there is
    // one (§8.3).
    fn number(&mut self, lines: &[GridLine; 4]) -> [Line; 4] {
        std::array::from_fn(|k| {
            let GridLine { ident, line_num, is_span } = &lines[k];
            if ident.0.is_empty() {
                return [*is_span as u8 as f64, *line_num as f64, 0.0];
            }
            let side = || Atom::from(format!("{}-{}", ident.0, if k % 2 == 0 { "start" } else { "end" }));
            let area = (!is_span && *line_num == 0).then(side).filter(|side| self.lines[k / 2].iter().any(|(name, ..)| name == side));
            let name = area.unwrap_or_else(|| ident.0.clone());
            let at = self.used.iter().position(|n| *n == name).unwrap_or_else(|| {
                self.used.push(name);
                self.used.len() - 1
            });
            [*is_span as u8 as f64, *line_num as f64, at as f64 + 1.0]
        })
    }
    // …each axis's lines of the names used (`AxisSpec::names`).
    fn used(&self) -> [Vec<[f64; 3]>; 2] {
        self.lines.each_ref().map(|lines| {
            let used = |(name, place, at): &NamedLine| Some([self.used.iter().position(|n| n == name)? as f64 + 1.0, *place, *at as f64]);
            lines.iter().filter_map(used).collect()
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
        // (…a `subgrid` has its parent's tracks — `subgrid_columns` — and is `none` where it has no grid to join;
        // `masonry` is unratified)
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
    // The named lines of the grid `style` declares, columns' and rows': its templates', and its areas'.
    fn named_lines(style: &ComputedValues) -> [Vec<NamedLine>; 2] {
        use style::values::computed::GridTemplateAreas as Areas;
        let pos = style.get_position();
        let mut names = [&pos.grid_template_columns, &pos.grid_template_rows].map(|template| {
            let mut lines: Vec<NamedLine> = Vec::new();
            let Template::TrackList(list) = template else { return lines };
            let mut name = |idents: &[CustomIdent], place: f64, at: usize| lines.extend(idents.iter().map(|ident| (ident.0.clone(), place, at)));
            let mut at = 0;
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

    // The columns of a `grid-template-columns: subgrid`: the ones it spans where the grid it is an item of places it (CSS
    // Grid 2 §9), with that grid's column gap where its own is `normal`. None for any other template, for a box under
    // layout or paint containment, which is no subgrid (§9: "forced to establish an independent formatting context"), and for a
    // subgrid with no grid to join, or one whose tracks repeat `auto-fill` / `auto-fit` (counted only when laid out),
    // which lays out as `none`.
    // (…gaps: the parent sizes its tracks without the subgrid's items, and the subgrid's own padding and border are
    // not added to the margins of the items at its edges; its named lines, and the parent's, are none)
    fn subgrid_columns(&mut self, id: NodeId, style: &ComputedValues) -> Result<Option<(Vec<[Side; 2]>, [f64; 3])>, &'static str> {
        use style::values::generics::length::GenericLengthPercentageOrNormal as OrNormal;
        let pos = style.get_position();
        if !matches!(pos.grid_template_columns, Template::Subgrid(_)) || self.contained(id, style) {
            return Ok(None);
        }
        let (Some(parent), Some(parent_style)) = (self.layout_parent(id), self.items_container(id, DisplayInside::Grid)) else { return Ok(None) };
        let (parent_spec, items, _) = self.grid_spec(parent, &parent_style)?;
        let Some(item) = items.iter().position(|(_, item)| matches!(item, FlexItem::Element(c) if *c == id)) else { return Ok(None) };
        let mut stream = Vec::new();
        parent_spec.write(&mut stream);
        let Some((first, count)) = grid::item_columns(&stream, items.len(), item) else { return Ok(None) };
        let columns = &parent_spec.axes[0];
        let autos = |at: i32| if columns.auto.is_empty() { [AUTO; 2] } else { columns.auto[at.rem_euclid(columns.auto.len() as i32) as usize] };
        let mut taken: Vec<[Side; 2]> = (first..first + count as i32)
            .map(|at| usize::try_from(at).ok().and_then(|at| columns.tracks.get(at).copied()).unwrap_or_else(|| autos(if at < 0 { at } else { at - columns.tracks.len() as i32 })))
            .collect();
        let gap = match pos.column_gap {
            OrNormal::Normal => columns.gap,
            _ => {
                // A gap of its own that differs from the parent's moves the lines BETWEEN its tracks by half the
                // difference each way, which keeps the tracks where the parent has them: a fixed track grows by that
                // half on each side it shares with another (§9.2; Chrome's `column-gap: 4px` in a 10px grid lays two
                // 200px / 50px tracks out 203px and 53px wide). (…a gap: a track or a gap that is not a fixed length)
                let own = self.grid_gap(&pos.column_gap)?;
                let fixed = |g: &[f64; 3]| g[1] == 0.0 && g[2].is_nan();
                if fixed(&own) && fixed(&columns.gap) {
                    let half = (columns.gap[0] - own[0]) / 2.0;
                    let last = taken.len() - 1;
                    for (i, track) in taken.iter_mut().enumerate() {
                        let sides = (i > 0) as u8 + (i < last) as u8;
                        if track[0][0] == SIDE_LENGTH && track[0] == track[1] {
                            *track = [[SIDE_LENGTH, track[0][1] + half * sides as f64, 0.0]; 2];
                        }
                    }
                }
                own
            }
        };
        Ok(Some((taken, gap)))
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
        let pos = style.get_position();
        let (mut items, oof) = self.box_items(id, false)?;
        items.sort_by_key(|&(order, _)| order);
        let lines = items
            .iter()
            .map(|(_, item)| {
                let FlexItem::Element(c) = item else { return Ok(None) };
                Ok(Some(lines_of(&*self.style(*c)?)))
            })
            .collect::<Result<Vec<_>, &'static str>>()?;
        // (…the lines' names only where an item names one)
        let named = lines.iter().flatten().flatten().any(|line| !line.ident.0.is_empty());
        let mut spec = GridSpec {
            by_column: pos.grid_auto_flow.contains(GridAutoFlow::COLUMN),
            dense: pos.grid_auto_flow.contains(GridAutoFlow::DENSE),
            ..Default::default()
        };
        let subgrid = self.subgrid_columns(id, style)?;
        // (…and which axes would be a subgrid's in a grid it is an item of, which tells it how many lines it spans there
        // (`layout::grid::measure_grid`): `subgrid` in a box not forced to be an independent formatting context — the rows
        // too, though not laid out as a subgrid's, its own as `none`)
        let joins = !self.contained(id, style);
        spec.subgrid = [&pos.grid_template_columns, &pos.grid_template_rows].map(|template| joins && matches!(template, Template::Subgrid(_)));
        for (a, (axis, (template, autos, gap))) in spec.axes.iter_mut().zip([
            (&pos.grid_template_columns, &pos.grid_auto_columns, &pos.column_gap),
            (&pos.grid_template_rows, &pos.grid_auto_rows, &pos.row_gap),
        ]).enumerate() {
            match &subgrid {
                Some((tracks, gap)) if a == 0 => (axis.tracks, axis.gap) = (tracks.clone(), *gap),
                _ => {
                    self.template(template, axis)?;
                    axis.gap = self.grid_gap(gap)?;
                }
            }
            axis.auto = autos.0.iter().map(|size| self.track(size)).collect::<Result<_, _>>()?;
        }
        if let Areas::Areas(areas) = &pos.grid_template_areas {
            [spec.axes[0].areas, spec.axes[1].areas] = [areas.0.width as usize, areas.0.strings.len()];
        }
        let mut names = LineNames { lines: if named { Self::named_lines(style) } else { Default::default() }, used: Vec::new() };
        spec.items = lines.iter().map(|lines| lines.as_ref().map_or([[0.0; 3]; 4], |lines| names.number(lines))).collect();
        [spec.axes[0].names, spec.axes[1].names] = names.used();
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
        let mut names = LineNames { lines: if named { Self::named_lines(&*self.style(cb)?) } else { Default::default() }, used: Vec::new() };
        let [start, end, top, bottom] = names.number(&lines);
        let [columns, rows] = names.used();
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
        r.display = crate::layout::DISPLAY_GRID;
        r.grid_start = grid_start;
        r.grid_justify = content(pos.justify_content.primary());
        r.grid_align = content(pos.align_content.primary());
        // (…an item spliced back from the last pass where it can be, as a block child is (`child_box`) — but a subgrid, whose
        // columns are where its container places it among its siblings)
        let part = Part::GridItem([pos.justify_items.computed.0.0.bits(), pos.align_items.0.bits(), reversed as u8]);
        for (_, item) in &items {
            match item {
                FlexItem::Element(c) if matches!(self.style(*c)?.get_position().grid_template_columns, Template::Subgrid(_)) => self.record(*c, idx)?,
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
