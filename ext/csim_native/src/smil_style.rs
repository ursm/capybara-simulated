// The styles SVG's animation elements give (smil.rs): a rule of its own in the cascade of each element they animate a property
// of, over the author's normal ones and under the `!important` ones and what CSS animates (stylo's `SMILOverride`; Chrome and
// Firefox). What the animations of a property stand on — an additive one, or one with no `from` — is the element's style with no
// animation in it, computed; what they come to is a value of the CSS animation engine's.

use std::cell::RefCell;

use style::properties::animated_properties::AnimationValue;
use style::properties::{ComputedValues, LonghandId, PropertyDeclarationBlock, PropertyDeclarationId, PropertyId};
use style::servo_arc::Arc;
use style::shared_lock::Locked;
use style::values::animated::{Animate, Procedure, ToAnimatedZero};
use style::values::computed::Context;
use style::values::distance::ComputeSquaredDistance;
use style::values::generics::svg::GenericSVGPaintKind as SVGPaintKind;

use crate::animations::Target;
use crate::dom::{NodeId, RealmArena};
use crate::smil::{StyledBy, WithCopies};
use crate::smil_values::Domain;
use crate::style::{animation_value, StyleEngine, primary_style, same_style};

// The rule of an element, and what it was made of.
pub(crate) struct Rule {
    pub(crate) blocks: WithCopies<Arc<Locked<PropertyDeclarationBlock>>>,
    by: WithCopies<StyledBy>,
    on: Option<Ground>,
}
// What the values of an element's properties' animations may refer to: its style, its parent's (`inherit`), the root's (`rem`) and the
// viewport.
struct Ground {
    styles: [Option<Arc<ComputedValues>>; 3],
    viewport: euclid::Size2D<f32, style_traits::CSSPixel>,
}
impl PartialEq for Ground {
    fn eq(&self, other: &Ground) -> bool {
        self.viewport == other.viewport && self.styles.iter().zip(&other.styles).all(|(a, b)| same_style(a, b))
    }
}

impl Ground {
    // Whether it says what `before` did, the element styled since by its own rule and no more: its font and its custom properties
    // are all its animations see of that.
    fn restyled(&self, before: &Ground) -> bool {
        let ([Some(own), around @ ..], [Some(was), was_around @ ..]) = (&self.styles, &before.styles) else { return false };
        self.viewport == before.viewport
            && around.iter().zip(was_around).all(|(a, b)| same_style(a, b))
            && own.get_font() == was.get_font()
            && own.custom_properties() == was.custom_properties()
    }
}

// The values of a property, each longhand's of a shorthand's.
struct Longhands<'a, 'b, 'c> {
    ids: Vec<LonghandId>,
    declared: &'a dyn Fn(&str) -> Option<PropertyDeclarationBlock>,
    compute: &'a dyn Fn(&PropertyDeclarationBlock, &mut Context<'b>) -> Vec<AnimationValue>,
    context: &'a RefCell<&'c mut Context<'b>>,
}
impl Longhands<'_, '_, '_> {
    // Whether it has values with nothing between them (CSS Animations' `discrete`; `visibility`, whose values CSS alone goes between).
    fn jumps(&self) -> bool {
        self.ids.iter().any(|id| id.is_discrete_animatable() || *id == LonghandId::Visibility)
    }
    fn each(&self, a: &[AnimationValue], b: &[AnimationValue], how: Procedure) -> Option<Vec<AnimationValue>> {
        if self.jumps() || a.len() != b.len() {
            return None;
        }
        a.iter().zip(b).map(|(a, b)| a.animate(b, how).ok()).collect()
    }
}
impl Domain for Longhands<'_, '_, '_> {
    type Value = Vec<AnimationValue>;
    fn parse(&self, text: &str) -> Option<Vec<AnimationValue>> {
        // (…of a path the attribute's grammar, its data alone)
        if self.ids == [LonghandId::D] {
            return Some(vec![AnimationValue::D(crate::svg_geometry::written_path(text))]);
        }
        let block = (self.declared)(text)?;
        let values = (self.compute)(&block, &mut self.context.borrow_mut());
        self.ids.iter().map(|&id| values.iter().find(|v| v.id().as_longhand() == Some(id)).cloned()).collect()
    }
    fn mix(&self, from: &Vec<AnimationValue>, to: &Vec<AnimationValue>, at: f64) -> Option<Vec<AnimationValue>> {
        self.each(from, to, Procedure::Interpolate { progress: at })
    }
    fn sum(&self, a: &Vec<AnimationValue>, b: &Vec<AnimationValue>) -> Option<Vec<AnimationValue>> {
        self.each(a, b, Procedure::Add)
    }
    fn over(&self, under: &Vec<AnimationValue>, own: &Vec<AnimationValue>) -> Option<Vec<AnimationValue>> {
        // (…a colour over a paint that is none shows as it is: SVG Animations §2.17 "additive animations are possible if the
        // subsequent animation uses a numeric value even if the base animation uses a keyword value")
        match (&under[..], &own[..]) {
            ([AnimationValue::Fill(a) | AnimationValue::Stroke(a)], [AnimationValue::Fill(b) | AnimationValue::Stroke(b)])
                if !matches!(a.kind, SVGPaintKind::Color(_)) && matches!(b.kind, SVGPaintKind::Color(_)) =>
            {
                Some(own.clone())
            }
            _ => self.sum(under, own),
        }
    }
    fn times(&self, value: &Vec<AnimationValue>, count: f64) -> Option<Vec<AnimationValue>> {
        let zero = value.iter().map(|v| v.to_animated_zero().ok()).collect::<Option<Vec<_>>>()?;
        self.each(value, &zero, Procedure::Accumulate { count: count as u64 })
    }
    fn distance(&self, a: &Vec<AnimationValue>, b: &Vec<AnimationValue>) -> Option<f64> {
        let squared = a.iter().zip(b).map(|(a, b)| a.compute_squared_distance(b).ok().map(|d| d.sqrt().powi(2)));
        squared.sum::<Option<f64>>().map(f64::sqrt)
    }
}

impl StyleEngine {
    // The rule of each element that `arena`'s animation elements style made of its style as it is, and those that this moves
    // styled again: whether any did — which may move what those of an element in it stand on.
    pub(crate) fn restyle_by_smil(&mut self, arena: &RealmArena) -> bool {
        let styled = arena.smil.styled();
        if styled.is_empty() && self.smil_rules.is_empty() {
            return false;
        }
        // (…what has not moved since, as most of a page's has not at a flush, makes the same)
        let root = self.doc.and_then(|doc| crate::scroll_boxes::document_element(arena, doc));
        let ground = |engine: &StyleEngine, id| {
            let target = Target { node: id, pseudo: None };
            let style = engine.effect_target_style(arena, &target)?;
            let styles = [Some(style), engine.target_parent_style(arena, &target), root.and_then(|root| primary_style(arena, root))];
            Some(Ground { styles, viewport: engine.viewport_size() })
        };
        let mut moved: Vec<NodeId> = self.smil_rules.keys().filter(|id| !styled.contains_key(id)).copied().collect();
        for id in &moved {
            self.smil_rules.remove(id);
        }
        for (&id, by) in styled {
            // (…attributes alone say what they do wherever they are)
            let refers = !by.all(|by| by.properties.is_empty());
            let on = if refers { ground(self, id) } else { None };
            if self.smil_rules.get(&id).is_some_and(|rule| (on.is_some() || !refers) && rule.on == on && rule.by == *by) {
                continue;
            }
            let blocks = by.map(|by| self.smil_block(arena, id, by).unwrap_or_default());
            let same = self.smil_rules.get(&id).map(|rule| &rule.blocks).filter(|was| {
                let lock = self.lock.read();
                was.map(|block| block.read_with(&lock).declarations()) == blocks.map(|block| block.declarations())
            });
            let blocks = same.cloned().unwrap_or_else(|| {
                moved.push(id);
                blocks.map(|block| Arc::new(self.lock.wrap(block.clone())))
            });
            self.smil_rules.insert(id, Rule { blocks, by: by.clone(), on });
        }
        let Some(doc) = self.doc.filter(|_| !moved.is_empty()) else { return false };
        self.traverse_animated(arena, doc, &moved);
        for &id in &moved {
            let Some(was) = self.smil_rules.get(&id).and_then(|rule| rule.on.as_ref()) else { continue };
            if let Some(on) = ground(self, id).filter(|on| on.restyled(was)) {
                self.smil_rules.entry(id).and_modify(|rule| rule.on = Some(on));
            }
        }
        arena.mark_retargeted(&moved);
        true
    }
    // …that of one under a `display: none` too, which a `<use>` may show and a script ask of.
    fn smil_block(&self, arena: &RealmArena, id: NodeId, by: &StyledBy) -> Option<PropertyDeclarationBlock> {
        let target = Target { node: id, pseudo: None };
        let style = self.effect_target_style(arena, &target).or_else(|| self.undisplayed_style(arena, id))?;
        let base = self.base_style(arena, &target, &style);
        let mut block = self.declared_hints(&by.attributes, true);
        self.with_value_context(arena, &target, &base, &style, |context| {
            let compute = |declared: &PropertyDeclarationBlock, context: &mut Context<'_>| self.animation_values(arena, id, declared, &base, context);
            let context = RefCell::new(context);
            for (name, functions) in &by.properties {
                let Ok(property) = PropertyId::parse_enabled_for_all_content(name) else { continue };
                let ids: Vec<LonghandId> = match property.as_shorthand() {
                    Ok(shorthand) => shorthand.longhands().collect(),
                    Err(longhand) => longhand.as_longhand().into_iter().collect(),
                };
                let declared = |text: &str| Some(self.declared_hints(&[(name, text.to_owned())], true)).filter(|block| !block.is_empty());
                let computed = |id| animation_value(arena, target.node, PropertyDeclarationId::Longhand(id), &base);
                let own = ids.iter().copied().map(computed).collect::<Option<Vec<_>>>();
                let domain = Longhands { ids, declared: &declared, compute: &compute, context: &context };
                let mut shown = None;
                for (function, sample) in functions {
                    shown = function.show(&domain, sample, shown.as_ref().or(own.as_ref())).or(shown);
                }
                for value in shown.into_iter().flatten() {
                    block.push(value.uncompute(), style::properties::Importance::Normal);
                }
            }
        });
        Some(block)
    }
}
