// A page's supported colour schemes (HTML §4.2.5.3, `<meta name=color-scheme>`): what an element whose `color-scheme` is
// `normal` is shown in (CSS Color Adjustment 1 §2.2) — the `CanvasText` its root's text is, the canvas behind it.

use cssparser::{Parser, ParserInput};
use style::parser::Parse;
use style::stylesheets::{CssRuleType, UrlExtraData};
use style::values::specified::color::{ColorScheme, ColorSchemeFlags};

use crate::dom::{nid_arg, realm, realm_id, NodeData, NodeId, RealmArena};

// Whether a `<meta>` says what they are.
pub(crate) fn names_color_scheme(n: &NodeData) -> bool {
    n.plain_attr("name").is_some_and(|v| v.eq_ignore_ascii_case("color-scheme"))
}

impl RealmArena {
    // A `<meta name=color-scheme>` connected, or one whose `name` or `content` changed: noted, for the next style flush to
    // ask (`color_schemes`), which one leaving the document asks again.
    pub(crate) fn meta_color_scheme_steps(&mut self, id: NodeId) {
        if !self.get(id).is_some_and(|n| n.is_html_named("meta") && names_color_scheme(n)) && !self.color_scheme_metas.contains(&id) {
            return;
        }
        if !self.color_scheme_metas.contains(&id) {
            let mut metas = std::mem::take(&mut self.color_scheme_metas);
            // (…those that say it no more, or left the document, whose steps list them again as they do)
            metas.retain(|&meta| self.is_connected(meta) && self.get(meta).is_some_and(names_color_scheme));
            metas.push(id);
            self.color_scheme_metas = metas;
        }
        self.mutations += 1;
        self.generations.bump(crate::dom::GEN_STYLE_STATE);
    }
    // HTML "obtain a page's supported color-schemes" of document `doc`: the first in tree order of its metas that has a
    // valid value; none for a page of no such meta.
    pub(crate) fn color_schemes(&self, doc: NodeId, url: &UrlExtraData) -> ColorSchemeFlags {
        let mut metas: Vec<NodeId> = self.color_scheme_metas.iter().copied().filter(|&id| self.get(id).is_some_and(names_color_scheme) && self.root_of(id) == doc).collect();
        metas.sort_by(|&a, &b| self.tree_order(a, b).unwrap_or(std::cmp::Ordering::Equal));
        metas.into_iter().find_map(|id| parsed(self.get(id)?.plain_attr("content")?, url)).unwrap_or(ColorSchemeFlags::empty())
    }
}
fn parsed(value: &str, url: &UrlExtraData) -> Option<ColorSchemeFlags> {
    let context = crate::cssom_decl::rule_context(url, CssRuleType::Style, false);
    let mut input = ParserInput::new(value);
    Parser::new(&mut input).parse_entirely(|input| ColorScheme::parse(&context, input)).ok().map(|scheme| scheme.bits)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "metaColorSchemeSteps", meta_color_scheme_steps_op);
}
// __dom.metaColorSchemeSteps(nid): a connected `<meta name=color-scheme>`'s steps (`meta_color_scheme_steps`).
fn meta_color_scheme_steps_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    realm(scope, cid).meta_color_scheme_steps(id);
}
