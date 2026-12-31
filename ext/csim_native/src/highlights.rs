// The custom highlights a page has registered (CSS Custom Highlight API, highlights.js), as the painter lays them over its text
// and its images: which of the document's text is in each (§4.2.1), one over another by their priority; and which of them are at
// a point (`highlightsFromPoint`). What each looks like is its `::highlight()`'s style (style.rs `highlight_style`).

use rustc_hash::FxHashMap;
use style::selector_parser::PseudoElement;
use style::Atom;
use cssparser::ToCss;

use crate::dom::{NodeId, RealmArena};
use crate::ranges::Selected;

// The boundary points of a range.
type Points = [(NodeId, u32); 2];

// A highlight as it is registered: its name, its priority and its ranges — None for one that is no range of the document's, or
// an invalid `StaticRange` (DOM §5.5).
struct Registered {
    name: Atom,
    priority: i32,
    ranges: Vec<Option<Points>>,
}

// …and what of a document they are laid over: their pseudo-elements, the bottommost first, and by its place among those what
// each has of a run of text, and which elements it has whole.
pub(crate) struct Highlights {
    pub(crate) pseudos: Vec<PseudoElement>,
    runs: FxHashMap<usize, Vec<(u32, u32, usize)>>,
    elements: FxHashMap<NodeId, Vec<usize>>,
}
// Some of a run's text, and the highlights on all of it.
pub(crate) struct Stretch {
    pub(crate) places: [u32; 2],
    pub(crate) layers: Vec<usize>,
}
impl Highlights {
    // Those the document of realm `cid` has registered, over the text its last layout placed: None where none is over any.
    pub(crate) fn of(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<Highlights> {
        let doc = crate::dom::realm(scope, cid).realm_document(cid);
        let doc_value = crate::dom::node_value(scope, doc);
        let entries = crate::dom::call_host_step(scope, "highlightsOf", &[doc_value])?;
        let mut all = registered(scope, cid, entries);
        // (…one of the same priority as another over it where it was registered after it: §4.2.2)
        all.sort_by_key(|highlight| highlight.priority);
        let mut out = Highlights { pseudos: Vec::new(), runs: FxHashMap::default(), elements: FxHashMap::default() };
        crate::text_geometry::with_text(scope, cid, |arena, g| {
            for (layer, highlight) in all.iter().enumerate() {
                for &[start, end] in highlight.ranges.iter().flatten() {
                    for part in crate::ranges::selected_between(arena, start, end) {
                        match part {
                            Selected::Element(el) => out.elements.entry(el).or_default().push(layer),
                            Selected::Text(node, from, to) => {
                                for (run, a, b) in arena.runs_between(g, node, from, to) {
                                    out.runs.entry(run).or_default().push((a, b, layer));
                                }
                            }
                        }
                    }
                }
            }
        });
        out.pseudos = all.into_iter().map(|highlight| PseudoElement::Highlight(Some(highlight.name))).collect();
        (!(out.runs.is_empty() && out.elements.is_empty())).then_some(out)
    }
    // Whether any is on what the run `run` has between the places `from` and `to`,
    pub(crate) fn is_on(&self, run: usize, [from, to]: [u32; 2]) -> bool {
        self.runs.get(&run).is_some_and(|on| on.iter().any(|&(a, b, _)| a < to && b > from))
    }
    // …and that in stretches, each with those on it, the bottommost first.
    pub(crate) fn stretches(&self, run: usize, [from, to]: [u32; 2]) -> Vec<Stretch> {
        let on: Vec<_> = self.runs.get(&run).into_iter().flatten().filter(|&&(a, b, _)| a < to && b > from).collect();
        let mut edges: Vec<u32> = on.iter().flat_map(|&&(a, b, _)| [a.max(from), b.min(to)]).chain([from, to]).collect();
        edges.sort_unstable();
        edges.dedup();
        let stretch = |pair: &[u32]| {
            let mut layers: Vec<usize> = on.iter().filter(|&&&(a, b, _)| a <= pair[0] && b >= pair[1]).map(|&&(.., layer)| layer).collect();
            layers.sort_unstable();
            layers.dedup();
            Stretch { places: [pair[0], pair[1]], layers }
        };
        edges.windows(2).map(stretch).collect()
    }
    // Those on all of the element `el`, the bottommost first.
    pub(crate) fn on_element(&self, arena: &RealmArena, el: NodeId) -> Vec<usize> {
        if self.elements.is_empty() {
            return Vec::new();
        }
        let around = std::iter::successors(Some(el), |&at| arena.parent_of(at));
        let mut layers: Vec<usize> = around.filter_map(|at| self.elements.get(&at)).flatten().copied().collect();
        layers.sort_unstable();
        layers.dedup();
        layers
    }
}

// The highlights `entries` lists, in order, each `[name, priority, [[start node, offset, end node, offset], …]]`, whose ranges
// are of the document of realm `cid`.
fn registered(scope: &mut v8::PinScope<'_, '_>, cid: i32, entries: v8::Local<'_, v8::Value>) -> Vec<Registered> {
    let Ok(entries) = v8::Local::<v8::Array>::try_from(entries) else { return Vec::new() };
    let mut out = Vec::with_capacity(entries.length() as usize);
    for i in 0..entries.length() {
        let Some(entry) = entries.get_index(scope, i).and_then(|entry| v8::Local::<v8::Array>::try_from(entry).ok()) else { continue };
        let [name, priority, ranges] = [0, 1, 2].map(|k| entry.get_index(scope, k));
        let (Some(name), Some(priority), Some(ranges)) = (name, priority, ranges) else { continue };
        let name = Atom::from(name.to_rust_string_lossy(scope));
        let priority = priority.int32_value(scope).unwrap_or(0);
        let Ok(list) = v8::Local::<v8::Array>::try_from(ranges) else { continue };
        let mut ranges = Vec::with_capacity(list.length() as usize);
        for k in 0..list.length() {
            let points = list.get_index(scope, k).and_then(|points| v8::Local::<v8::Array>::try_from(points).ok());
            let figures = points.map(|points| [0, 1, 2, 3].map(|n| points.get_index(scope, n).and_then(|v| v.integer_value(scope)).unwrap_or(-1)));
            ranges.push(figures.and_then(|figures| points_in(crate::dom::realm(scope, cid), cid, figures)));
        }
        out.push(Registered { name, priority, ranges });
    }
    out
}
// The points of a range, where they are the document's of realm `cid`, neither past its node's length nor the start past the end.
fn points_in(arena: &RealmArena, cid: i32, [start, from, end, to]: [i64; 4]) -> Option<Points> {
    let doc = arena.realm_document(cid)?;
    let point = |nid: i64, offset: i64| {
        let node = NodeId::from_i64(nid).filter(|&node| arena.get(node).is_some() && arena.shadow_including_root(node) == doc)?;
        let offset = u32::try_from(offset).ok()?;
        crate::range_contents::point_error(arena, node, offset).is_none().then_some((node, offset))
    };
    let points = [point(start, from)?, point(end, to)?];
    crate::ranges::compare_points(arena, points[0], points[1]).is_some_and(|order| order.is_le()).then_some(points)
}

// `highlight(name)` as it reads back.
pub(crate) fn pseudo_text(name: &str) -> String {
    PseudoElement::Highlight(Some(Atom::from(name))).to_css_string().trim_start_matches(':').to_owned()
}
// The pseudo-element `text`, its name without its colons, names, where that is a `highlight()`.
pub(crate) fn pseudo_named(text: &str) -> Option<PseudoElement> {
    let mut input = cssparser::ParserInput::new(text);
    let mut parser = cssparser::Parser::new(&mut input);
    parser.expect_function_matching("highlight").ok()?;
    let name = parser.parse_nested_block(|arg| Ok::<_, cssparser::ParseError<'_, ()>>(Atom::from(&**arg.expect_ident()?))).ok()?;
    Some(PseudoElement::Highlight(Some(name)))
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "highlightsFromPoint", highlights_from_point);
}

// __dom.highlightsFromPoint(x, y, shadowRoots, entries) -> [place, …, …]: of the highlights `entries` lists (`registered`), those
// at the viewport point, the topmost first — the place of each in that list, then those of its ranges that are (§5): those in the
// tree of what is there (Chrome, Firefox: none of the document's for a point on what is in a shadow tree of an element in it), and
// none where that is a shadow tree not among `shadowRoots`.
fn highlights_from_point(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let [x, y] = [0, 1].map(|k| args.get(k).number_value(scope).unwrap_or(f64::NAN));
    let cid = crate::dom::realm_id(scope);
    let shown = crate::dom::nids_arg(scope, args.get(2));
    let entries = registered(scope, cid, args.get(3));
    let mut hits: Vec<(i32, usize, Vec<usize>)> = Vec::new();
    let hit = if crate::hit_test::inside_viewport(scope, cid, x, y) { crate::hit_test::topmost(scope, cid, x, y) } else { None };
    if let Some(hit) = hit {
        crate::text_geometry::with_text(scope, cid, |arena, g| {
            let root = arena.root_of(hit);
            if !arena.is_document(root) && !shown.contains(&root) {
                return;
            }
            let holds = |r: &[f64; 4]| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3];
            for (place, highlight) in entries.iter().enumerate() {
                let at = |points: &Points| arena.root_of(points[0].0) == root && crate::ranges::rects_between(arena, g, points[0], points[1]).iter().any(holds);
                let ranges: Vec<usize> = highlight.ranges.iter().enumerate().filter(|(_, points)| points.as_ref().is_some_and(at)).map(|(k, _)| k).collect();
                if !ranges.is_empty() {
                    hits.push((highlight.priority, place, ranges));
                }
            }
        });
    }
    hits.sort_by_key(|&(priority, place, _)| std::cmp::Reverse((priority, place)));
    let mut out: Vec<v8::Local<v8::Value>> = Vec::with_capacity(hits.len());
    for (_, place, ranges) in hits {
        let figures: Vec<v8::Local<v8::Value>> = std::iter::once(place).chain(ranges).map(|k| v8::Integer::new_from_unsigned(scope, k as u32).into()).collect();
        out.push(v8::Array::new_with_elements(scope, &figures).into());
    }
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}
