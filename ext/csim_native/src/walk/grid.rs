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
    // repeat as one copy, and its named lines into `names` where they are asked for.
    fn template(&mut self, template: &GridTemplateComponent, axis: &mut AxisSpec, mut names: Option<&mut Vec<NamedLine>>) -> Step {
        // (…a `subgrid` has its parent's tracks — `subgrid_columns` — and is `none` where it has no grid to join;
        // `masonry` is unratified)
        let Template::TrackList(list) = template else { return Ok(()) };
        let mut name = |idents: Option<&[CustomIdent]>, place: f64, at: usize| {
            if let Some(names) = names.as_deref_mut() {
                names.extend(idents.unwrap_or_default().iter().map(|ident| (ident.0.clone(), place, at)));
            }
        };
        for (k, value) in list.values.iter().enumerate() {
            name(list.line_names.get(k).map(|n| &n[..]), grid::NAME_IN_TEMPLATE, axis.tracks.len());
            match value {
                TrackListValue::TrackSize(size) => axis.tracks.push(self.track(size)?),
                TrackListValue::TrackRepeat(repeat) => {
                    let body = repeat.track_sizes.iter().map(|size| self.track(size)).collect::<Result<Vec<_>, _>>()?;
                    let mut copy = |axis: &mut AxisSpec, place: f64, from: usize| {
                        for (k, idents) in repeat.line_names.iter().enumerate() {
                            name(Some(&idents[..]), place, from + k);
                        }
                        axis.tracks.extend(&body);
                    };
                    match repeat.count {
                        RepeatCount::Number(n) => (0..n.max(1)).for_each(|_| copy(axis, grid::NAME_IN_TEMPLATE, axis.tracks.len())),
                        RepeatCount::AutoFill | RepeatCount::AutoFit => {
                            let kind = if matches!(repeat.count, RepeatCount::AutoFill) { grid::REPEAT_FILL } else { grid::REPEAT_FIT };
                            axis.repeat = [axis.tracks.len() as f64, body.len() as f64, kind];
                            copy(axis, grid::NAME_IN_REPEAT, 0);
                        }
                    }
                }
            }
        }
        name(list.line_names.get(list.values.len()).map(|n| &n[..]), grid::NAME_IN_TEMPLATE, axis.tracks.len());
        Ok(())
    }

    // The columns of a `grid-template-columns: subgrid`: the ones it spans where the grid it is an item of places it (CSS
    // Grid 2 §9), with that grid's column gap where its own is `normal`. None for any other template, and for a subgrid
    // with no grid to join, or one whose tracks repeat `auto-fill` / `auto-fit` (counted only when laid out), which lays
    // out as `none`.
    // (…gaps: the parent sizes its tracks without the subgrid's items, and the subgrid's own padding and border are
    // not added to the margins of the items at its edges; its named lines, and the parent's, are none)
    fn subgrid_columns(&mut self, id: NodeId, style: &ComputedValues) -> Result<Option<(Vec<[Side; 2]>, [f64; 3])>, &'static str> {
        use style::values::generics::length::GenericLengthPercentageOrNormal as OrNormal;
        let pos = style.get_position();
        if !matches!(pos.grid_template_columns, Template::Subgrid(_)) {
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
        let (mut items, oof) = self.box_items(id)?;
        items.sort_by_key(|&(order, _)| order);
        let lines = items
            .iter()
            .map(|(_, item)| {
                let FlexItem::Element(c) = item else { return Ok(None) };
                let pos = self.style(*c)?;
                let pos = pos.get_position();
                Ok(Some([&pos.grid_column_start, &pos.grid_column_end, &pos.grid_row_start, &pos.grid_row_end].map(GridLine::clone)))
            })
            .collect::<Result<Vec<_>, &'static str>>()?;
        // (…the lines' names only where an item names one)
        let named = lines.iter().flatten().flatten().any(|line| !line.ident.0.is_empty());
        let mut names: [Vec<NamedLine>; 2] = Default::default();
        let mut spec = GridSpec {
            by_column: pos.grid_auto_flow.contains(GridAutoFlow::COLUMN),
            dense: pos.grid_auto_flow.contains(GridAutoFlow::DENSE),
            ..Default::default()
        };
        let subgrid = self.subgrid_columns(id, style)?;
        for (a, (axis, (template, autos, gap))) in spec.axes.iter_mut().zip([
            (&pos.grid_template_columns, &pos.grid_auto_columns, &pos.column_gap),
            (&pos.grid_template_rows, &pos.grid_auto_rows, &pos.row_gap),
        ]).enumerate() {
            match &subgrid {
                Some((tracks, gap)) if a == 0 => (axis.tracks, axis.gap) = (tracks.clone(), *gap),
                _ => {
                    self.template(template, axis, named.then_some(&mut names[a]))?;
                    axis.gap = self.grid_gap(gap)?;
                }
            }
            axis.auto = autos.0.iter().map(|size| self.track(size)).collect::<Result<_, _>>()?;
        }
        if let Areas::Areas(areas) = &pos.grid_template_areas {
            [spec.axes[0].areas, spec.axes[1].areas] = [areas.0.width as usize, areas.0.strings.len()];
            if named {
                for area in areas.0.areas.iter() {
                    let [start, end] = ["start", "end"].map(|side| Atom::from(format!("{}-{side}", area.name)));
                    for (names, range) in names.iter_mut().zip([&area.columns, &area.rows]) {
                        // (…counted from 1)
                        names.push((start.clone(), grid::NAME_OF_AREA, range.start as usize - 1));
                        names.push((end.clone(), grid::NAME_OF_AREA, range.end as usize - 1));
                    }
                }
            }
        }
        // The names the items use, numbered from 1: `<name>` alone is an area's line, `<name>-start` or `<name>-end`, where
        // there is one (§8.3).
        let mut used: Vec<Atom> = Vec::new();
        let mut number = |name: &Atom| {
            let at = used.iter().position(|n| n == name).unwrap_or_else(|| {
                used.push(name.clone());
                used.len() - 1
            });
            at as f64 + 1.0
        };
        spec.items = lines
            .iter()
            .map(|lines| {
                let Some(lines) = lines else { return [[0.0; 3]; 4] };
                std::array::from_fn(|k| -> Line {
                    let GridLine { ident, line_num, is_span } = &lines[k];
                    let name = if ident.0.is_empty() {
                        0.0
                    } else {
                        let side = || Atom::from(format!("{}-{}", ident.0, if k % 2 == 0 { "start" } else { "end" }));
                        let area = (!is_span && *line_num == 0).then(side).filter(|side| names[k / 2].iter().any(|(name, ..)| name == side));
                        number(area.as_ref().unwrap_or(&ident.0))
                    };
                    [*is_span as u8 as f64, *line_num as f64, name]
                })
            })
            .collect();
        for (axis, names) in spec.axes.iter_mut().zip(&names) {
            axis.names = names.iter().filter_map(|(name, place, at)| Some([used.iter().position(|n| n == name)? as f64 + 1.0, *place, *at as f64])).collect();
        }
        Ok((spec, items, oof))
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
        for (_, item) in &items {
            match item {
                FlexItem::Element(c) => self.record(*c, idx)?,
                item => self.anonymous_item(id, idx, style, item)?,
            }
        }
        for &c in &oof {
            self.out_of_flow(c, idx)?;
        }
        Ok(())
    }
}
