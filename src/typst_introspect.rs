use std::num::NonZeroUsize;

use comemo::{Track as _, Tracked, TrackedMut};
use rustc_hash::FxHashMap;
use typst::{
    diag::StrResult,
    ecow::{EcoString, EcoVec, eco_format},
    engine::Engine,
    foundations::{Content, Label, Repr as _, Selector},
    introspection::{DocumentPosition, ElementIntrospector, Introspector, Location},
    model::{DocumentElem, Numbering},
    syntax::VirtualPath,
};
use typst_utils::Protected;

pub fn with_focused_engine<F, O>(engine: &mut Engine, document_location: Location, f: F) -> O
where
    F: FnOnce(&mut Engine) -> O,
{
    let Engine {
        world,
        library,
        introspector,
        traced,
        sink,
        route,
    } = engine;

    let focused_introspector = FocusedIntrospector {
        inner: *introspector.access("create focused engine"),
        ancestor: document_location,
    };

    let mut engine = Engine {
        world: *world,
        library,
        introspector: Protected::new((&focused_introspector as &dyn Introspector).track()),
        traced: *traced,
        sink: TrackedMut::reborrow_mut(sink),
        route: route.clone(),
    };

    f(&mut engine)
}

pub struct GlobalQueryMarker;

pub struct WikiIntrospector {
    pub elements: ElementIntrospector<Option<Location>>,
    pub anchors: FxHashMap<Location, EcoString>,
}

const EMPTY_STRING: &EcoString = &EcoString::inline("");

impl Introspector for WikiIntrospector {
    fn query(&self, selector: &Selector) -> EcoVec<Content> {
        self.elements.query(selector)
    }

    fn query_first(&self, selector: &Selector) -> Option<Content> {
        self.elements.query_first(selector)
    }

    fn query_unique(&self, selector: &Selector) -> StrResult<Content> {
        self.elements.query_unique(selector)
    }

    fn query_label(&self, label: Label) -> StrResult<&Content> {
        self.elements.query_label(label)
    }

    fn query_labelled(&self) -> EcoVec<Content> {
        self.elements.query_labelled()
    }

    fn query_count_before(&self, selector: &Selector, end: Location) -> usize {
        self.elements.query_count_before(selector, end)
    }

    fn label_count(&self, label: Label) -> usize {
        self.elements.label_count(label)
    }

    fn locator(&self, key: u128, base: Location) -> Option<Location> {
        self.elements.locator(key, base)
    }

    fn pages(&self, _location: Location) -> Option<NonZeroUsize> {
        None
    }

    fn page(&self, _location: Location) -> Option<NonZeroUsize> {
        None
    }

    fn position(&self, _location: Location) -> Option<DocumentPosition> {
        None
    }

    fn page_numbering(&self, _location: Location) -> Option<&Numbering> {
        None
    }

    fn page_supplement(&self, _location: Location) -> Option<&Content> {
        None
    }

    fn anchor(&self, location: Location) -> Option<&EcoString> {
        if self
            .elements
            .get_by_loc(&location)
            .and_then(|content| content.to_packed::<DocumentElem>())
            .is_some()
        {
            return Some(EMPTY_STRING);
        }
        self.anchors.get(&location)
    }

    fn document(&self, location: Location) -> Option<Location> {
        self.elements.position(location).copied()?
    }

    fn path(&self, location: Location) -> Option<&VirtualPath> {
        self.elements
            .get_by_loc(&self.document(location).unwrap_or(location))
            .and_then(|content| content.to_packed::<DocumentElem>())
            .map(|document| document.path.as_ref())
    }
}

struct FocusedIntrospector<'t> {
    inner: Tracked<'t, dyn Introspector + 't>,
    ancestor: Location,
}

impl<'a> FocusedIntrospector<'a> {
    fn adapt_selector(&self, selector: &Selector) -> Selector {
        match selector {
            Selector::Within { selector, ancestor }
                if ancestor.as_ref() == &Selector::can::<GlobalQueryMarker>() =>
            {
                (**selector).clone()
            }
            _ => selector.clone().within(self.ancestor.into()),
        }
    }
}

#[comemo::track]
impl<'a> Introspector for FocusedIntrospector<'a> {
    fn query(&self, selector: &Selector) -> EcoVec<Content> {
        self.inner.query(&self.adapt_selector(selector))
    }

    fn query_first(&self, selector: &Selector) -> Option<Content> {
        self.inner.query_first(&self.adapt_selector(selector))
    }

    fn query_unique(&self, selector: &Selector) -> StrResult<Content> {
        self.inner.query_unique(&self.adapt_selector(selector))
    }

    fn query_label(&self, label: Label) -> StrResult<&Content> {
        self.inner.query_label(label).and_then(|content| {
            if content
                .location()
                .and_then(|loc| self.document(loc))
                .is_some_and(|loc| loc == self.ancestor)
            {
                Ok(content)
            } else {
                Err(eco_format!(
                    "label `{}` does not exist in the document",
                    label.repr()
                ))
            }
        })
    }

    fn query_labelled(&self) -> EcoVec<Content> {
        self.inner
            .query_labelled()
            .into_iter()
            .filter(|content| {
                content
                    .location()
                    .and_then(|loc| self.document(loc))
                    .is_some_and(|loc| loc == self.ancestor)
            })
            .collect()
    }

    fn query_count_before(&self, selector: &Selector, end: Location) -> usize {
        self.inner
            .query_count_before(&self.adapt_selector(selector), end)
    }

    fn label_count(&self, label: Label) -> usize {
        self.query(&self.adapt_selector(&Selector::Label(label)))
            .len()
    }

    fn locator(&self, key: u128, base: Location) -> Option<Location> {
        self.inner.locator(key, base)
    }

    fn pages(&self, location: Location) -> Option<NonZeroUsize> {
        self.inner.pages(location)
    }

    fn page(&self, location: Location) -> Option<NonZeroUsize> {
        self.inner.page(location)
    }

    fn position(&self, location: Location) -> Option<DocumentPosition> {
        self.inner.position(location)
    }

    fn page_numbering(&self, location: Location) -> Option<&Numbering> {
        self.inner.page_numbering(location)
    }

    fn page_supplement(&self, location: Location) -> Option<&Content> {
        self.inner.page_supplement(location)
    }

    fn anchor(&self, location: Location) -> Option<&EcoString> {
        self.inner.anchor(location)
    }

    fn document(&self, location: Location) -> Option<Location> {
        self.inner.document(location)
    }

    fn path(&self, location: Location) -> Option<&VirtualPath> {
        self.inner.path(location)
    }
}

pub struct TrackedIntrospector<'a>(pub Tracked<'a, dyn Introspector + 'a>);

impl<'a> Introspector for TrackedIntrospector<'a> {
    fn query(&self, selector: &Selector) -> EcoVec<Content> {
        self.0.query(selector)
    }

    fn query_first(&self, selector: &Selector) -> Option<Content> {
        self.0.query_first(selector)
    }

    fn query_unique(&self, selector: &Selector) -> StrResult<Content> {
        self.0.query_unique(selector)
    }

    fn query_label(&self, label: Label) -> StrResult<&Content> {
        self.0.query_label(label)
    }

    fn query_labelled(&self) -> EcoVec<Content> {
        self.0.query_labelled()
    }

    fn query_count_before(&self, selector: &Selector, end: Location) -> usize {
        self.0.query_count_before(selector, end)
    }

    fn label_count(&self, label: Label) -> usize {
        self.0.label_count(label)
    }

    fn locator(&self, key: u128, base: Location) -> Option<Location> {
        self.0.locator(key, base)
    }

    fn pages(&self, location: Location) -> Option<NonZeroUsize> {
        self.0.pages(location)
    }

    fn page(&self, location: Location) -> Option<NonZeroUsize> {
        self.0.page(location)
    }

    fn position(&self, location: Location) -> Option<DocumentPosition> {
        self.0.position(location)
    }

    fn page_numbering(&self, location: Location) -> Option<&Numbering> {
        self.0.page_numbering(location)
    }

    fn page_supplement(&self, location: Location) -> Option<&Content> {
        self.0.page_supplement(location)
    }

    fn anchor(&self, location: Location) -> Option<&EcoString> {
        self.0.anchor(location)
    }

    fn document(&self, location: Location) -> Option<Location> {
        self.0.document(location)
    }

    fn path(&self, location: Location) -> Option<&VirtualPath> {
        self.0.path(location)
    }
}
