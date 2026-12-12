use super::{active_display, Properties};
use crate::{extensions::WebDescriptor, models::account::Account, ui::AppState};
use dioxus::prelude::*;
use std::rc::Rc;

const CLIENT: Asset = asset!(
    "/assets/extension-client.js",
    AssetOptions::js().with_module(true).with_minify(false)
);
const WORKER: Asset = asset!(
    "/assets/extension-worker.js",
    AssetOptions::js().with_minify(false)
);

#[derive(Clone, Copy)]
pub(in crate::ui) struct Session {
    epoch: Signal<u64>,
    refresh: Signal<u64>,
    needed: Signal<bool>,
    catalog_read: Signal<bool>,
    entries: Signal<Vec<WebDescriptor>>,
}

impl Session {
    pub(in crate::ui) fn new() -> Self {
        Self {
            epoch: Signal::new(0),
            refresh: Signal::new(0),
            needed: Signal::new(false),
            catalog_read: Signal::new(false),
            entries: Signal::new(Vec::new()),
        }
    }

    pub(in crate::ui) fn invalidate(mut self) {
        self.catalog_read.set(true);
        self.entries.write().clear();
        self.advance();
        self.reload();
    }

    fn advance(mut self) {
        let next = *self.epoch.peek() + 1;
        self.epoch.set(next);
        if !*self.needed.peek() {
            return;
        }
        let eval = document::eval(
            r#"
            const [client, next] = await dioxus.recv();
            (await import(client)).reset(next);
        "#,
        );
        let _ = eval.send((CLIENT.to_string(), next));
    }

    fn reload(mut self) {
        let next = *self.refresh.peek() + 1;
        self.refresh.set(next);
    }

    pub(in crate::ui) fn watch(
        mut self,
        interactive: Signal<bool>,
        account: Signal<Option<Account>>,
    ) {
        use_resource(move || {
            let ready = interactive() && (self.needed)();
            let refresh = (self.refresh)();
            async move {
                if !ready {
                    return;
                }
                let entries = active_display().await.unwrap_or_default();
                if *self.refresh.peek() != refresh {
                    return;
                }
                if !*self.catalog_read.peek() {
                    self.catalog_read.set(true);
                }
                if *self.entries.peek() == entries {
                    return;
                }
                if !self.entries.peek().is_empty() {
                    self.advance();
                }
                self.entries.set(entries);
            }
        });
        use_effect(move || {
            if !interactive() || !(self.needed)() {
                return;
            }
            let mut eval = document::eval(
                r#"
                let last = 0;
                const notify = (focus) => {
                    const now = performance.now();
                    if (!document.hidden && now - last >= 5000) {
                        last = now;
                        dioxus.send(focus);
                    }
                };
                const focus = () => notify(true);
                window.addEventListener('focus', focus);
                document.addEventListener('visibilitychange', focus);
                const timer = setInterval(() => notify(false), 30000);
                try { await dioxus.recv(); } finally {
                    clearInterval(timer);
                    window.removeEventListener('focus', focus);
                    document.removeEventListener('visibilitychange', focus);
                }
            "#,
            );
            spawn(async move {
                while let Ok(on_focus) = eval.recv::<bool>().await {
                    if on_focus || account.peek().is_none() {
                        self.reload();
                    }
                }
            });
        });
    }

    fn demand(mut self, eligible: bool) {
        use_effect(use_reactive(&eligible, move |eligible| {
            if eligible && !*self.needed.peek() {
                self.needed.set(true);
            }
        }));
    }
}

pub(crate) fn invalidate() {
    if let Some(state) = try_consume_context::<AppState>() {
        state.display.invalidate();
    }
}

pub(in crate::ui) fn use_avatar_decorations(eligible: bool) -> bool {
    let session = use_context::<AppState>().display;
    session.demand(eligible);
    eligible
        && if (session.catalog_read)() {
            session
                .entries
                .read()
                .iter()
                .any(|entry| entry.avatar_decorations)
        } else {
            super::initial_decorations()
        }
}

pub(in crate::ui) fn use_ears(props: &Properties) -> bool {
    let session = use_context::<AppState>().display;
    let eligible = !props.is_empty();
    session.demand(eligible);
    eligible
        && if (session.catalog_read)() {
            session
                .entries
                .read()
                .iter()
                .any(|entry| entry.decorates_avatar(props))
        } else {
            super::initial_ears(props)
        }
}

#[derive(PartialEq)]
struct Request {
    epoch: u64,
    digest: String,
    url: String,
    note_id: String,
    fragments: Vec<String>,
}

pub(in crate::ui) fn use_text(
    note_id: &str,
    remote: bool,
    props: &Properties,
    fragments: impl FnOnce() -> Vec<String>,
) -> Option<Vec<String>> {
    let session = use_context::<AppState>().display;
    session.demand(!note_id.is_empty());
    let request = (!note_id.is_empty())
        .then_some(note_id)
        .and_then(|note_id| {
            let entries = session.entries.read();
            let mut matching = entries
                .iter()
                .filter(|entry| entry.presents_note(remote, props));
            let entry = matching.next()?;
            if matching.next().is_some() {
                return None;
            }
            let fragments = fragments();
            if fragments.is_empty()
                || fragments.len() > 2048
                || fragments.iter().map(|s| s.len() + 4).sum::<usize>() > 65536
            {
                return None;
            }
            Some(Rc::new(Request {
                epoch: (session.epoch)(),
                digest: entry.digest.clone(),
                url: entry.module_url.as_ref()?.clone(),
                note_id: note_id.to_owned(),
                fragments,
            }))
        });
    let output = use_resource(use_reactive(
        &request,
        move |request: Option<Rc<Request>>| async move {
            let request = request?;
            let mut eval = document::eval(
                r#"
            const [client, worker, scope, digest, url, texts] = await dioxus.recv();
            try {
                const runtime = await import(client);
                dioxus.send(await runtime.display(scope, digest, url, worker, texts) ?? []);
            } catch {
                dioxus.send([]);
            }
        "#,
            );
            eval.send((
                CLIENT.to_string(),
                WORKER.to_string(),
                request.epoch,
                &request.digest,
                &request.url,
                &request.fragments,
            ))
            .ok()?;
            let output: Vec<String> = eval.recv().await.ok()?;
            if output.len() != request.fragments.len() || *session.epoch.peek() != request.epoch {
                return None;
            }
            Some((request, output))
        },
    ));
    let output = output.read();
    let (completed, text) = output.as_ref()?.as_ref()?;
    (request.as_ref()? == completed).then(|| text.clone())
}
