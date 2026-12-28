//! Reuse source events, leaving task state, folding, styles and actions live.
//! A large document still renders in full via the streaming iterator.
use super::*;
use std::sync::OnceLock;

// pulldown-cmark already bounds expansion of reference links. Limit both
// the source text and number of event objects retained by each reader.
const MAX_BYTES: usize = 128 * 1024;
const MAX_EVENTS: usize = 4096;

type Spanned<'a> = (Event<'a>, Range<usize>);

struct Content {
    events: Box<[Spanned<'static>]>,
    tags: OnceLock<Box<[Range<usize>]>>,
}

#[derive(Default)]
struct Parser;

impl cache::ComputerMut<&str, Option<Arc<Content>>> for Parser {
    fn compute(&mut self, body: &str) -> Option<Arc<Content>> {
        let mut events = Vec::new();
        for (event, span) in parse(body).into_offset_iter() {
            if events.len() == MAX_EVENTS {
                return None;
            }
            events.push((event.into_static(), span));
        }
        Some(Arc::new(Content {
            events: events.into_boxed_slice(),
            tags: OnceLock::new(),
        }))
    }
}

pub(super) struct Document<'a> {
    body: &'a str,
    cached: Option<Arc<Content>>,
}

impl<'a> Document<'a> {
    pub fn new(ctx: &Context, body: &'a str) -> Self {
        type Cache = cache::FrameCache<Option<Arc<Content>>, Parser>;
        let cached = if body.len() <= MAX_BYTES {
            ctx.memory_mut(|m| m.caches.cache::<Cache>().get(body))
        } else {
            None
        };
        Self { body, cached }
    }

    pub fn is_cached(&self) -> bool {
        self.cached.is_some()
    }

    pub fn events(&self) -> impl Iterator<Item = Spanned<'_>> {
        let cached = self
            .cached
            .iter()
            .flat_map(|doc| doc.events.iter())
            .map(|(event, span)| {
                // Borrow text runs so a repaint does not copy their payload.
                let event = match event {
                    Event::Text(s) => Event::Text(s.as_ref().into()),
                    Event::Code(s) => Event::Code(s.as_ref().into()),
                    Event::Html(s) => Event::Html(s.as_ref().into()),
                    Event::InlineHtml(s) => Event::InlineHtml(s.as_ref().into()),
                    other => other.clone(),
                };
                (event, span.clone())
            });
        let stream = self
            .cached
            .is_none()
            .then(|| parse(self.body).into_offset_iter());
        cached.chain(stream.into_iter().flatten())
    }

    // Only scan for tags when the reader reaches text containing a hashtag.
    pub fn tags(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        let cached = self.cached.iter().flat_map(|doc| {
            doc.tags
                .get_or_init(|| stash::tags::occurrences(self.body).collect())
                .iter()
                .cloned()
        });
        let stream = self
            .cached
            .is_none()
            .then_some(self.body)
            .into_iter()
            .flat_map(stash::tags::occurrences);
        cached.chain(stream)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_exact_events_and_lazy_tag_ranges_until_the_source_changes() {
        let ctx = Context::default();
        let body =
            "# Тест\n- [ ] #дом **x** &amp; `#код` [[Заметка]]\n\n[сайт](https://example.test/)";
        let doc = Document::new(&ctx, body);
        let cached = doc.cached.as_ref().unwrap();
        assert!(doc.events().eq(parse(body).into_offset_iter()));
        let mut tags = doc.tags();
        assert!(cached.tags.get().is_none());
        assert_eq!(&body[tags.next().unwrap()], "дом");
        assert_eq!(tags.next(), None);
        let same = Document::new(&ctx, body);
        assert!(Arc::ptr_eq(cached, same.cached.as_ref().unwrap()));
        assert!(same.tags().eq(stash::tags::occurrences(body)));

        let edit = body.replace("#дом", "#сад");
        let changed = Document::new(&ctx, &edit);
        assert!(!Arc::ptr_eq(cached, changed.cached.as_ref().unwrap()));
        assert_eq!(&edit[changed.tags().next().unwrap()], "сад");
        assert!(changed.events().eq(parse(&edit).into_offset_iter()));
    }

    #[test]
    fn oversized_or_dense_input_streams_without_truncation() {
        let ctx = Context::default();
        for body in [
            format!("{} #дом", "a".repeat(MAX_BYTES)),
            format!("{} #дом", "**x** ".repeat(MAX_EVENTS)),
        ] {
            let doc = Document::new(&ctx, &body);
            assert!(doc.cached.is_none());
            assert!(doc.events().eq(parse(&body).into_offset_iter()));
            assert!(doc.tags().eq(stash::tags::occurrences(&body)));
        }
    }
}
