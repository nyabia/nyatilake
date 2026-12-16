use super::{AppState, FeedScrollMemory};
use crate::{api, models::notifications::NotificationPage};
use dioxus::prelude::*;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Load {
    Recent,
    Earlier,
}

type Version = (u64, u64);

#[derive(Default)]
pub(super) struct Stream {
    pub(super) loading: Option<Load>,
    pub(super) recent_failure: Option<Version>,
    pub(super) earlier_failed: bool,
    version: Option<Version>,
}

struct Read {
    before: Option<String>,
    through: Option<String>,
    replace: bool,
}

impl Stream {
    fn automatic(
        &self,
        page: Option<&NotificationPage>,
        version: Version,
        edges: Edges,
    ) -> Option<Load> {
        if self.loading.is_some() {
            return None;
        }
        if self.version != Some(version)
            && (page.is_none() || edges.top)
            && self.recent_failure != Some(version)
        {
            return Some(Load::Recent);
        }
        (edges.bottom
            && !self.earlier_failed
            && page.is_some_and(|page| page.next_cursor.is_some()))
        .then_some(Load::Earlier)
    }

    fn begin(&mut self, load: Load, page: Option<&NotificationPage>) -> Option<Read> {
        if self.loading.is_some() {
            return None;
        }
        let read = match load {
            Load::Recent => {
                self.recent_failure = None;
                Read {
                    before: None,
                    through: page.and_then(|page| page.next_cursor.clone()),
                    replace: page.is_some(),
                }
            }
            Load::Earlier => {
                let before = page?.next_cursor.clone()?;
                self.earlier_failed = false;
                Read {
                    before: Some(before),
                    through: None,
                    replace: false,
                }
            }
        };
        self.loading = Some(load);
        Some(read)
    }

    fn accept(
        &mut self,
        load: Load,
        read: Read,
        version: Version,
        current: &mut Option<NotificationPage>,
        mut page: NotificationPage,
    ) {
        match load {
            Load::Recent => {
                if read.replace {
                    // The bounded refresh stops at the existing history boundary.
                    page.next_cursor = read.through;
                }
                *current = Some(page);
                self.version = Some(version);
            }
            Load::Earlier => {
                if let Some(current) = current {
                    append(current, page);
                }
            }
        }
    }

    fn fail(&mut self, load: Load, version: Version) {
        match load {
            Load::Recent => self.recent_failure = Some(version),
            Load::Earlier => self.earlier_failed = true,
        }
    }
}

fn append(stream: &mut NotificationPage, mut page: NotificationPage) {
    stream.items.append(&mut page.items);
    stream.notes.append(&mut page.notes);
    stream.reply_notes.append(&mut page.reply_notes);
    stream.quote_notes.append(&mut page.quote_notes);
    stream.next_cursor = page.next_cursor;
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Edges {
    top: bool,
    bottom: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Viewport {
    mounted: Signal<Option<Rc<MountedData>>>,
    foreground: Signal<bool>,
    edges: Signal<Edges>,
}

pub(super) fn use_viewport() -> (Viewport, EventHandler<MountedEvent>) {
    let mut viewport = Viewport {
        mounted: use_signal(|| None),
        foreground: use_signal(|| false),
        edges: use_signal(Edges::default),
    };
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let mut visibility = use_signal(|| None::<browser::Visibility>);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    use_drop(move || visibility.set(None));

    let mount = use_callback(move |event: MountedEvent| {
        let data = event.data();
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(element) = data.downcast::<web_sys::Element>() {
            visibility.set(browser::Visibility::watch(element, viewport.foreground));
        }
        #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
        viewport.foreground.set(true);
        viewport.mounted.set(Some(data));
    });
    (viewport, mount)
}

impl Viewport {
    pub(super) fn foreground(self) -> bool {
        (self.foreground)()
    }

    fn reachable(self, scroll: &FeedScrollMemory) -> bool {
        let visible = scroll.shown.get() && *self.foreground.peek();
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        let visible = visible
            && self
                .mounted
                .peek()
                .as_deref()
                .and_then(browser::element)
                .is_some_and(|target| {
                    target.client_height() > 0
                        && target.owner_document().is_some_and(|doc| !doc.hidden())
                });
        visible
    }

    fn measure(self, scroll: &FeedScrollMemory) -> Edges {
        let top = scroll.offset.get();
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(target) = self.mounted.peek().as_deref().and_then(browser::element) {
            let top = if scroll.restoring.get() {
                top
            } else {
                f64::from(target.scroll_top())
            };
            return Edges {
                top: top < 8.0,
                bottom: target.client_height() > 0
                    && f64::from(target.scroll_height() - target.client_height()) - top <= 500.0,
            };
        }
        Edges {
            top: top < 8.0,
            bottom: false,
        }
    }

    pub(super) fn observe(mut self, scroll: &FeedScrollMemory) {
        if scroll.shown.get() {
            let edges = self.measure(scroll);
            if *self.edges.peek() != edges {
                self.edges.set(edges);
            }
        }
    }

    pub(super) fn jump_to_top(self, scroll: &FeedScrollMemory) {
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some(target) = self.mounted.peek().as_deref().and_then(browser::element) {
            target.set_scroll_top(0);
        }
        scroll.reset_to_top();
        self.observe(scroll);
    }
}

pub(super) fn use_stream(
    viewport: Viewport,
    scroll: Rc<FeedScrollMemory>,
    shown: bool,
    marking: Signal<bool>,
) -> (
    Signal<Stream>,
    Signal<Option<NotificationPage>>,
    Callback<Load>,
) {
    let state = use_context::<AppState>();
    let mut stream = use_signal(Stream::default);
    let mut data = use_signal(|| None);
    let fetch_scroll = scroll.clone();
    let fetch = use_callback(move |load| {
        if *marking.peek()
            || stream.peek().loading.is_some()
            || !*state.interactive.peek()
            || !viewport.reachable(&fetch_scroll)
        {
            return;
        }
        let Some(viewer_id) = state
            .account
            .peek()
            .as_ref()
            .map(|account| account.id.clone())
        else {
            return;
        };
        let viewer = *state.viewer_revision.peek();
        let version = (*state.incoming.peek(), *state.notifications_incoming.peek());
        let Some(read) = stream.write().begin(load, data.peek().as_ref()) else {
            return;
        };
        let scroll = fetch_scroll.clone();

        spawn(async move {
            let at_live_edge = || {
                viewer == *state.viewer_revision.peek()
                    && viewport.reachable(&scroll)
                    && (load == Load::Earlier || !read.replace || viewport.measure(&scroll).top)
            };
            let result = read_pages(&viewer_id, &read, at_live_edge).await;
            if viewer != *state.viewer_revision.peek() {
                return;
            }
            if let Err(error) = &result {
                #[cfg(all(feature = "web", target_arch = "wasm32"))]
                if state.expire_session(viewer, error) {
                    return;
                }
                #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
                let _ = error;
            }

            let mut stream = stream.write();
            stream.loading = None;
            match result {
                Ok(Some(page)) => stream.accept(load, read, version, &mut data.write(), page),
                Ok(None) => {}
                Err(_) => stream.fail(load, version),
            }
        });
    });

    use_effect(use_reactive((&shown,), move |(shown,)| {
        if !shown || !viewport.foreground() || !(state.interactive)() || marking() {
            return;
        }
        (viewport.edges)();
        let version = ((state.incoming)(), (state.notifications_incoming)());
        let automatic =
            stream
                .read()
                .automatic(data.read().as_ref(), version, viewport.measure(&scroll));
        if let Some(load) = automatic {
            fetch.call(load);
        }
    }));
    (stream, data, fetch)
}

async fn read_pages(
    viewer_id: &str,
    read: &Read,
    can_continue: impl Fn() -> bool,
) -> Result<Option<NotificationPage>, ServerFnError> {
    if !can_continue() {
        return Ok(None);
    }
    let mut page = api::notifications::notifications(
        read.before.clone(),
        read.through.clone(),
        Some(viewer_id.to_owned()),
    )
    .await?;
    if !read.replace {
        return Ok(Some(page));
    }

    while can_continue() {
        let Some(before) = page.next_cursor.take() else {
            return Ok(Some(page));
        };
        let next = api::notifications::notifications(
            Some(before),
            read.through.clone(),
            Some(viewer_id.to_owned()),
        )
        .await?;
        append(&mut page, next);
    }
    Ok(None)
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod browser {
    use super::*;
    use web_sys::{
        wasm_bindgen::{closure::Closure, JsCast},
        Document, Element, HtmlElement,
    };

    pub(super) struct Visibility {
        document: Document,
        callback: Closure<dyn FnMut()>,
    }

    pub(super) fn element(mounted: &MountedData) -> Option<HtmlElement> {
        mounted
            .downcast::<Element>()?
            .dyn_ref::<HtmlElement>()
            .cloned()
    }

    impl Visibility {
        pub(super) fn watch(target: &Element, mut foreground: Signal<bool>) -> Option<Self> {
            let document = target.owner_document()?;
            let current = document.clone();
            let callback = Closure::<dyn FnMut()>::new(move || {
                let next = !current.hidden();
                if *foreground.peek() != next {
                    foreground.set(next);
                }
            });
            document
                .add_event_listener_with_callback(
                    "visibilitychange",
                    callback.as_ref().unchecked_ref(),
                )
                .ok()?;
            foreground.set(!document.hidden());
            Some(Self { document, callback })
        }
    }

    impl Drop for Visibility {
        fn drop(&mut self) {
            let _ = self.document.remove_event_listener_with_callback(
                "visibilitychange",
                self.callback.as_ref().unchecked_ref(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_recent_waits_for_the_top_without_blocking_history() {
        let state = Stream {
            version: Some((0, 1)),
            ..Stream::default()
        };
        let page = NotificationPage {
            next_cursor: Some("20".into()),
            ..NotificationPage::default()
        };
        let arrived = (0, 2);

        assert_eq!(
            state.automatic(
                Some(&page),
                arrived,
                Edges {
                    top: false,
                    bottom: false
                }
            ),
            None
        );
        assert_eq!(
            state.automatic(
                Some(&page),
                arrived,
                Edges {
                    top: false,
                    bottom: true
                }
            ),
            Some(Load::Earlier)
        );
        assert_eq!(
            state.automatic(
                Some(&page),
                arrived,
                Edges {
                    top: true,
                    bottom: false
                }
            ),
            Some(Load::Recent)
        );
    }

    #[test]
    fn empty_hydrated_page_can_continue_and_refresh_preserves_its_history_cursor() {
        let mut state = Stream {
            version: Some((0, 1)),
            ..Stream::default()
        };
        let mut page = Some(NotificationPage {
            next_cursor: Some("20".into()),
            ..NotificationPage::default()
        });
        let near_end = Edges {
            top: false,
            bottom: true,
        };

        assert_eq!(
            state.automatic(page.as_ref(), (0, 1), near_end),
            Some(Load::Earlier)
        );
        let earlier = state.begin(Load::Earlier, page.as_ref()).unwrap();
        assert_eq!(earlier.before.as_deref(), Some("20"));
        assert!(state.begin(Load::Earlier, page.as_ref()).is_none());
        state.loading = None;
        state.fail(Load::Earlier, (0, 1));
        assert_eq!(state.automatic(page.as_ref(), (0, 1), near_end), None);

        let recent = state.begin(Load::Recent, page.as_ref()).unwrap();
        assert_eq!(recent.through.as_deref(), Some("20"));
        state.accept(
            Load::Recent,
            recent,
            (0, 2),
            &mut page,
            NotificationPage::default(),
        );
        state.loading = None;
        let retry = state.begin(Load::Earlier, page.as_ref()).unwrap();
        assert_eq!(retry.before.as_deref(), Some("20"));
    }

    #[test]
    fn a_failed_head_does_not_spin_but_a_new_signal_allows_recovery() {
        let mut state = Stream::default();
        let at_top = Edges {
            top: true,
            bottom: false,
        };
        state.fail(Load::Recent, (1, 0));
        assert_eq!(state.automatic(None, (1, 0), at_top), None);
        assert_eq!(state.automatic(None, (2, 0), at_top), Some(Load::Recent));
    }
}
