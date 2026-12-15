use std::{collections::HashMap, sync::Arc};

use comemo::{Track as _, Tracked};
use rustc_hash::FxHashMap;
use typst::{
    World,
    diag::{At as _, SourceDiagnostic, SourceResult, Warned},
    ecow::{EcoString, EcoVec, eco_format, eco_vec},
    engine::Engine,
    foundations::{
        BundlePath, Bytes, Content, NativeElement as _, Output, Packed, Selector, StyleChain,
        Target, TargetElem,
    },
    introspection::{
        ElementIntrospectorBuilder, Introspect, Introspector, Location, Locator, SplitLocator,
        TagElem,
    },
    model::{AnchorGenerator, AssetElem, DocumentElem, LateLinkResolver, LinkElem, PagedFormat},
    routines::{Arenas, RealizationKind},
    syntax::{Span, Spanned, VirtualPath},
};

use crate::typst_introspect::{TrackedIntrospector, WikiIntrospector, with_focused_engine};

pub struct Wiki {
    pub entries: HashMap<VirtualPath, Bytes>,
    pub introspector: Arc<WikiIntrospector>,
}

// TODO: what happens with deferred warnings here?

pub fn compile(world: &dyn World) -> Warned<SourceResult<Wiki>> {
    let compiled = typst::compile::<WikiDocuments>(world);

    compiled.map(|result| {
        result.and_then(|wiki| {
            let mut entries = Vec::new();
            let mut all_errors = EcoVec::new();

            for (out_path, document) in wiki.documents {
                let resolver = LateLinkResolver::new(
                    Some(&out_path),
                    wiki.introspector.as_ref() as &dyn Introspector,
                );
                match export_document(&document, &wiki.introspector.anchors, &resolver) {
                    Ok(content) => {
                        entries.push((out_path, Spanned::new(content, document.span)));
                    }
                    Err(errors) => all_errors.extend(errors),
                }
            }

            for elem in wiki
                .introspector
                .query(&Selector::Elem(AssetElem::ELEM, None))
                .into_iter()
                .filter_map(|content| content.into_packed::<AssetElem>().ok())
            {
                entries.push((
                    elem.path.as_ref().clone(),
                    Spanned::new(elem.data.0.clone(), elem.span()),
                ));
            }

            if all_errors.is_empty() {
                Ok(Wiki {
                    entries: deduplicate_entries(entries)?,
                    introspector: wiki.introspector,
                })
            } else {
                Err(all_errors)
            }
        })
    })
}

fn deduplicate_entries<T: std::cmp::PartialEq>(
    entries: Vec<(VirtualPath, Spanned<T>)>,
) -> SourceResult<HashMap<VirtualPath, T>> {
    let mut partitioned: HashMap<_, Vec<_>> = HashMap::new();
    for (path, spanned) in entries {
        partitioned.entry(path).or_default().push(spanned)
    }

    let mut deduplicated = HashMap::new();
    let mut all_errors = EcoVec::new();
    for (path, mut entries) in partitioned.drain() {
        let last_entry = entries.pop().unwrap_or_else(|| unreachable!());
        if entries.iter().all(|entry| entry.v == last_entry.v) {
            deduplicated.insert(path, last_entry.v);
        } else {
            let mut error = SourceDiagnostic::error(
                last_entry.span,
                eco_format!(
                    "path `{}` occurs multiple times in the bundle with differing outputs",
                    path.get_without_slash()
                ),
            );
            for spanned in entries {
                error = error.with_spanned_hint("path is also used here", spanned.span);
            }
            all_errors.push(error)
        }
    }

    if all_errors.is_empty() {
        Ok(deduplicated)
    } else {
        Err(all_errors)
    }
}

pub enum Document {
    Paged(typst_layout::PagedDocument, PagedFormat),
    Html(typst_html::HtmlDocument),
}

fn export_document(
    document: &Spanned<Document>,
    anchors: &HashMap<Location, EcoString>,
    link_resolver: &LateLinkResolver,
) -> SourceResult<Bytes> {
    match &document.v {
        Document::Paged(paged_document, paged_format) => match paged_format {
            PagedFormat::Pdf => {
                let anchors: Vec<_> = anchors
                    .iter()
                    .filter_map(|(location, label)| {
                        let _ = paged_document.introspector().position(*location)?;
                        Some((*location, label.clone()))
                    })
                    .collect();
                return typst_pdf::pdf_in_bundle(
                    &paged_document,
                    &Default::default(),
                    &anchors,
                    link_resolver.track(),
                )
                .map(Bytes::new);
            }
            PagedFormat::Png => {
                return typst_render::render(&paged_document.pages()[0], &Default::default())
                    .encode_png()
                    .map(Bytes::new)
                    .map_err(|err| {
                        eco_vec![
                            SourceDiagnostic::error(
                                document.span,
                                "document could not be rendered as a PNG image"
                            )
                            .with_hint(eco_format!("encoder returned: {err}"))
                        ]
                    });
            }
            PagedFormat::Svg => {
                let anchors: Vec<_> = anchors
                    .iter()
                    .filter_map(|(location, label)| {
                        let point = paged_document.introspector().position(*location)?.point;
                        Some((point, label.clone()))
                    })
                    .collect();
                return Ok(Bytes::from_string(typst_svg::svg_in_bundle(
                    &paged_document.pages()[0],
                    &Default::default(),
                    &anchors,
                    link_resolver.track(),
                )));
            }
        },
        Document::Html(html_document) => {
            return typst_html::html_in_bundle(
                html_document.root(),
                &Default::default(),
                link_resolver.track(),
            )
            .map(Bytes::from_string);
        }
    };
}

pub struct WikiDocuments {
    pub documents: Vec<(VirtualPath, Spanned<Document>)>,
    pub introspector: Arc<WikiIntrospector>,
}

#[derive(Debug, PartialEq, Hash)]
struct TargetsIntrospection;

impl Introspect for TargetsIntrospection {
    type Output = Vec<Location>;

    fn introspect(
        &self,
        _: &mut Engine,
        introspector: Tracked<dyn Introspector + '_>,
    ) -> Self::Output {
        let introspector = TrackedIntrospector(introspector);
        LinkElem::find_destinations(&introspector).collect()
    }

    fn diagnose(&self, _: &typst::introspection::History<Self::Output>) -> SourceDiagnostic {
        SourceDiagnostic::warning(Span::detached(), "link targets did not stabilize")
    }
}

impl Output for WikiDocuments {
    fn target() -> Target {
        Target::Bundle
    }

    fn create(engine: &mut Engine, content: &Content, styles: StyleChain) -> SourceResult<Self> {
        let mut locator = Locator::root().split();
        let arenas = Arenas::default();

        let styles = styles.to_map().outside();
        let styles = StyleChain::new(&styles);

        let pairs = (engine.library.routines.realize)(
            RealizationKind::Bundle,
            engine,
            &mut locator,
            &arenas,
            content,
            styles,
        )?;

        let mut documents = Vec::new();
        let mut all_anchors = HashMap::new();
        let mut introspector = ElementIntrospectorBuilder::new();

        for (content, styles) in pairs {
            if let Some(tag) = content.to_packed::<TagElem>() {
                introspector.discover_tag(&tag.tag, None);
            } else if let Some(document_elem) = content.to_packed::<DocumentElem>() {
                let (path, document, anchors) =
                    match compile_document(engine, document_elem, styles, &mut locator) {
                        Ok(ok) => ok,
                        Err(errors) => {
                            engine.sink.delayed_errors(errors);
                            continue;
                        }
                    };

                all_anchors.extend(anchors);
                match &document {
                    Document::Paged(document, _) => introspector
                        .discover_elements(document.introspector().elements(), |_| {
                            document_elem.location()
                        }),
                    Document::Html(document) => introspector
                        .discover_elements(document.introspector().elements(), |_| {
                            document_elem.location()
                        }),
                }
                documents.push((
                    path.into_inner(),
                    Spanned::new(document, document_elem.span()),
                ));
            }
        }

        Ok(WikiDocuments {
            documents,
            introspector: Arc::new(WikiIntrospector {
                elements: introspector.finalize(),
                anchors: all_anchors,
            }),
        })
    }

    fn introspector(&self) -> &dyn Introspector {
        self.introspector.as_ref()
    }
}

fn compile_document(
    engine: &mut Engine,
    document_elem: &Packed<DocumentElem>,
    styles: StyleChain<'_>,
    locator: &mut SplitLocator,
) -> SourceResult<(BundlePath, Document, FxHashMap<Location, EcoString>)> {
    let document_location = document_elem.location().unwrap_or_else(|| unreachable!());

    let format = document_elem
        .determine_format(styles)
        .at(document_elem.span())?;
    let target = TargetElem::target.set(format.target()).wrap();
    let styles = styles.chain(&target);
    let targets = engine.introspect(TargetsIntrospection);

    match format {
        typst::model::DocumentFormat::Paged(paged_format) => {
            with_focused_engine(engine, document_location, |engine| {
                let document = typst_layout::layout_document_for_bundle(
                    engine,
                    &document_elem.body,
                    locator.next(&document_elem.span()),
                    styles,
                )?;
                let anchors = create_paged_link_anchors(&document, &targets);

                Ok((
                    document_elem.path.clone(),
                    Document::Paged(document, paged_format),
                    anchors,
                ))
            })
        }
        typst::model::DocumentFormat::Html => {
            with_focused_engine(engine, document_location, |engine| {
                let mut document = typst_html::html_document_for_bundle(
                    engine,
                    &document_elem.body,
                    locator.next(&document_elem.span()),
                    styles,
                )?;
                let labelled_and_targets = document
                    .introspector()
                    .query_labelled()
                    .into_iter()
                    .filter_map(|content| content.location())
                    .chain(targets)
                    .collect();
                let anchors = typst_html::create_link_anchors(&mut document, &labelled_and_targets);
                document.introspector_mut().set_anchors(anchors.clone());

                Ok((
                    document_elem.path.clone(),
                    Document::Html(document),
                    anchors,
                ))
            })
        }
    }
}

fn create_paged_link_anchors(
    document: &typst_layout::PagedDocument,
    targets: &[Location],
) -> FxHashMap<Location, EcoString> {
    let mut anchor_generator = AnchorGenerator::new(document.introspector().as_ref());
    let anchors = targets
        .into_iter()
        .filter_map(|location| {
            document
                .introspector()
                .elements()
                .get_by_loc(&location)
                .map(|content| (*location, content))
        })
        .map(|(location, content)| (location, anchor_generator.identify(content.label())))
        .collect();

    anchors
}
