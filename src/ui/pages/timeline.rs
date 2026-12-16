use super::public::NoteDetail;
use super::*;
use crate::ui::deck_order::SingleWidgets;
use crate::ui::feed::{NotificationFeedScope, NotificationHeadingActions};
use crate::ui::shared::{NotificationNavIcon, NOTIFICATION_UNREAD_DESCRIPTION};

fn use_timeline_shortcuts() {
    let mut listener = use_signal(|| None::<document::Eval>);
    use_effect(move || {
        listener.set(Some(document::eval(
            r#"
            const scopeSelector = '[data-timeline-shortcuts]';
            const slotSelector = '.feed-slot:not([hidden])';
            const cardSelector = '.feed-page > article[data-timeline-entry]';
            const permalink = 'a[data-note-shortcut="open"][href]';
            const editor = 'input, textarea, select, [role="textbox"], [role="searchbox"], [role="combobox"], [role="spinbutton"]';
            const actions = new Map([['Enter', 'open'], ['r', 'reply'], ['e', 'reaction'], ['b', 'renote'], ['m', 'more']]);
            const visible = element => element?.getClientRects().length
                && !element.closest('[hidden], [inert], [aria-hidden="true"]')
                && getComputedStyle(element).visibility === 'visible';
            const enabled = element => visible(element) && !element.matches(':disabled, [aria-disabled="true"]');
            const slotFor = (columns, key) => Array.from(columns.querySelectorAll(slotSelector))
                .find(slot => slot.dataset.shortcutKey === key);
            const feedScroll = slot => slot?.querySelector('.feed-slot-list:not([hidden]) .feed-scroll');

            let returnTo, restoration;
            const remember = (columns, slot, card, viaLink) => {
                returnTo = { columns, key: slot.dataset.shortcutKey, entry: card.dataset.timelineEntry, viaLink, url: location.href };
            };
            const popstate = () => {
                restoration?.disconnect();
                if (returnTo?.url !== location.href) return;
                const { columns, key, entry, viaLink, url } = returnTo;
                returnTo = undefined;
                if (!columns.isConnected) return;

                const restore = () => {
                    if (location.href !== url || !columns.isConnected) return restoration.disconnect();
                    if (!columns.matches(scopeSelector) || !visible(columns)) return;
                    restoration.disconnect();
                    if (document.activeElement !== document.body && visible(document.activeElement)) return;
                    const scroll = feedScroll(slotFor(columns, key));
                    const original = scroll?.querySelector(`${cardSelector}[data-timeline-entry="${CSS.escape(entry)}"]`);
                    const target = viaLink ? original?.querySelector(permalink) ?? original : original;
                    if (visible(target)) target.focus({ preventScroll: true });
                };
                restoration = new MutationObserver(restore);
                restoration.observe(columns, { subtree: true, childList: true, attributeFilter: ['data-timeline-shortcuts', 'hidden'] });
                restore();
            };

            const keydown = event => {
                const { key } = event;
                const action = actions.get(key);
                const arrow = key === 'ArrowDown' || key === 'ArrowUp';
                if (!action && !arrow && key !== 'j' && key !== 'k' && key !== 'n') return;
                if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey
                    || event.shiftKey || event.isComposing || event.keyCode === 229) return;
                const target = event.target instanceof Element ? event.target : document.activeElement;
                if (target?.isContentEditable || target?.closest(editor)) return;

                const columns = target?.closest(scopeSelector)
                    ?? Array.from(document.querySelectorAll(scopeSelector)).find(visible);
                if (!visible(columns) || document.querySelector('dialog[open], :popover-open:not(.column-info-popover)')
                    || Array.from(document.querySelectorAll('[role="dialog"], [role="alertdialog"], [aria-modal="true"]')).some(visible)) return;

                if (key === 'n') {
                    if (event.repeat) return;
                    for (const launcher of document.querySelectorAll('button.compose-launch:enabled')) {
                        if (!visible(launcher)) continue;
                        event.preventDefault();
                        launcher.click();
                        break;
                    }
                    return;
                }

                const cell = target?.closest(slotSelector);
                const slot = columns.contains(cell) ? cell : slotFor(columns, columns.dataset.shortcutKey);
                const scroll = feedScroll(slot);
                if (!visible(scroll)) return;
                const bounds = scroll.getBoundingClientRect();
                const viewport = columns.getBoundingClientRect();
                if (bounds.right <= viewport.left || bounds.left >= viewport.right
                    || bounds.bottom <= viewport.top || bounds.top >= viewport.bottom) return;
                const candidate = target?.closest(cardSelector);
                const card = scroll.contains(candidate) && visible(candidate) ? candidate : null;
                const articleFocused = target === card && document.activeElement === card;
                if (action) {
                    if (!card || event.repeat) return;
                    if (!articleFocused) {
                        // Remember native keyboard activation without replacing its link behavior.
                        if (action === 'open' && target.matches(permalink)) remember(columns, slot, card, true);
                        return;
                    }
                    const control = card.querySelector(action === 'open' ? permalink : `button[data-note-shortcut="${action}"]`);
                    if (!enabled(control) || control.closest('article.note-card') !== card) return;
                    if (action === 'open') remember(columns, slot, card, false);
                    else control.focus({ preventScroll: true }); // Native popovers restore to the invoker.
                    event.preventDefault();
                    control.click();
                    return;
                }
                if (arrow && !articleFocused) return;

                const top = bounds.top + scroll.clientTop;
                const bottom = top + scroll.clientHeight;
                const cards = scroll.querySelectorAll(cardSelector);
                const current = Array.prototype.indexOf.call(cards, card);
                const direction = key === 'j' || key === 'ArrowDown' ? 1 : -1;
                const start = current < 0 ? (direction > 0 ? -1 : cards.length) : current;
                for (let index = start + direction; index >= 0 && index < cards.length; index += direction) {
                    const next = cards[index];
                    if (!visible(next)) continue;
                    const rect = next.getBoundingClientRect();
                    if (current < 0 && (rect.bottom <= top || rect.top >= bottom)) continue;
                    event.preventDefault();
                    next.focus({ preventScroll: true });
                    if (rect.top < top || rect.bottom > bottom) {
                        const offset = rect.top < top || rect.height > scroll.clientHeight
                            ? rect.top - top : rect.bottom - bottom;
                        scroll.scrollBy({ top: offset, behavior: 'instant' });
                    }
                    return;
                }
                if (current >= 0 && direction > 0 && !event.repeat) {
                    const more = scroll.querySelector(':scope > button[data-timeline-load-more]');
                    if (enabled(more)) {
                        event.preventDefault();
                        more.click();
                    }
                }
            };
            document.addEventListener('keydown', keydown);
            window.addEventListener('popstate', popstate);
            try { await dioxus.recv(); }
            finally {
                restoration?.disconnect();
                document.removeEventListener('keydown', keydown);
                window.removeEventListener('popstate', popstate);
            }
        "#,
        )));
    });
    use_drop(move || {
        if let Some(eval) = *listener.peek() {
            let _ = eval.send(());
        }
    });
}

#[component]
pub fn Timeline(
    deck: bool,
    note_id: Option<String>,
    placement: Option<NotePlacement>,
    shown: bool,
) -> Element {
    let state = use_context::<AppState>();
    let route = use_route::<Route>();
    let notifications = matches!(route, Route::Notifications {});
    let widgets_page = matches!(route, Route::Widgets {});
    let timeline_shown = shown && !notifications && !widgets_page;
    let narrow = (use_context::<MobileColumns>().narrow)();
    let desktop = narrow == Some(false);
    let viewer = (state.viewer_revision)();
    use_timeline_shortcuts();

    rsx! {
        if deck {
            DeckWorkspace { key: "{viewer}",
                note_id: if notifications { None } else { note_id.clone() },
                placement: placement.clone(), shown: timeline_shown,
            }
        }
        if narrow == Some(true) {
            MobileWorkspace { key: "{viewer}", note_id: note_id.clone(), placement: placement.clone(), shown: shown && !widgets_page, notifications }
        } else if narrow.is_none() && shown {
            Loading {}
        }
        if !deck {
            SingleTimeline { key: "{viewer}", note_id, placement, desktop, shown: shown && !notifications, widgets_page }
        }
        if widgets_page && (narrow == Some(true) || (deck && desktop)) {
            div { class: if desktop { "workspace single-mode" } else { "workspace mobile-workspace" },
                SingleWidgets { shown }
            }
        }
        if notifications && desktop {
            div { class: "workspace notifications-mode",
                div { class: "feed-columns",
                    div { class: "feed-slot",
                        TimelineFeed { key: "{viewer}", column: Column::Notifications, active: true, shown }
                    }
                }
            }
        }
    }
}

#[component]
fn SingleTimeline(
    note_id: Option<String>,
    placement: Option<NotePlacement>,
    desktop: bool,
    shown: bool,
    widgets_page: bool,
) -> Element {
    let state = use_context::<AppState>();
    let interactive = (state.interactive)();
    let mut selected = use_single_column();
    let route = use_route::<Route>();
    let nav = navigator();
    let feeds_shown = shown && !widgets_page;

    let detail = note_id.is_some();
    let target = placement
        .as_ref()
        .map_or(Column::Home, |place| place.column);
    let active = if detail { target } else { selected() };
    let origin = if detail
        && placement
            .as_ref()
            .and_then(NotePlacement::timeline_column)
            .is_none()
    {
        PublicationOrigin::Page(route)
    } else {
        PublicationOrigin::Feed(active)
    };
    let shortcuts = feeds_shown && !detail && interactive;
    if !desktop {
        return VNode::empty();
    }
    let unread = !detail && (state.unread_notifications)();

    let workspace = rsx! {
        div { class: "workspace single-mode", hidden: !shown,
            if !detail {
                nav { class: "feed-tabs", aria_label: Message::SingleColumnNavigation.text(),
                    for column in Column::ALL {
                        button { key: "{column.key()}", r#type: "button", aria_label: column.label(), title: column.label(),
                            aria_describedby: (column == Column::Notifications && unread).then_some(NOTIFICATION_UNREAD_DESCRIPTION),
                            class: if !widgets_page && active == column { "selected" } else { "" }, aria_pressed: !widgets_page && active == column,
                            onclick: move |_| {
                                selected.set(column);
                                if widgets_page {
                                    nav.push(Route::Timeline {});
                                }
                            },
                            if column == Column::Notifications { NotificationNavIcon { unread, Bell {} } } else { ColumnIcon { column } }
                            "{column.label()}"
                        }
                    }
                    Link { to: Route::Widgets {}, class: if widgets_page { "selected" } else { "" },
                        aria_current: widgets_page.then_some("page"),
                        LayoutGrid {} {Message::DeckWidget.text()}
                    }
                    if feeds_shown {
                        if active == Column::Notifications {
                            NotificationHeadingActions {}
                        } else {
                            ColumnInfo { key: "{active.key()}", label: active.label(), kind: ColumnInfoKind::Feed(active) }
                        }
                    }
                }
            }
            div { class: "feed-columns", hidden: widgets_page, "data-timeline-shortcuts": shortcuts.then_some(""),
                "data-shortcut-key": active.key(),
                for column in Column::ALL {
                    div { key: "{column.key()}", class: "feed-slot", "data-shortcut-key": column.key(), hidden: active != column,
                        TimelineFeed { column, active: feeds_shown && active == column, shown: feeds_shown && !detail && active == column }
                        if active == column {
                            if let Some(id) = &note_id {
                                TimelineNote { id: id.clone(), column, placement: placement.clone(), origin: origin.clone() }
                            }
                        }
                    }
                }
            }
            SingleWidgets { shown: shown && widgets_page }
        }
    };
    rsx! { NotificationFeedScope { shown: feeds_shown && !detail && active == Column::Notifications, {workspace} } }
}

#[component]
pub(in crate::ui) fn ColumnIcon(column: Column) -> Element {
    match column {
        Column::Home => rsx! { House {} },
        Column::Local => {
            rsx! { crate::ui::site_icon::LocalSiteIcon { class: "local-column-icon", fallback: rsx! { Server {} } } }
        }
        Column::Social => rsx! { Users {} },
        Column::Global => rsx! { Globe {} },
        Column::Notifications => rsx! { Bell {} },
    }
}

#[component]
pub(in crate::ui) fn TimelineFeed(
    column: Column,
    active: bool,
    shown: bool,
    deck_cell: Option<String>,
) -> Element {
    use_context_provider(|| {
        deck_cell
            .as_deref()
            .map_or(PublicationOrigin::Feed(column), |id| {
                PublicationOrigin::DeckCell(id.into())
            })
    });
    use_context_provider(|| NotePlacement {
        column,
        deck_cell,
        from: Workspace::Timeline,
    });
    rsx! {
        div { class: "feed-slot-list", hidden: !shown,
            match column {
                Column::Home => rsx! { FeedColumn { active, shown, kind: FeedKind::Home } },
                Column::Local => rsx! { FeedColumn { active, shown, kind: FeedKind::Local } },
                Column::Social => rsx! { FeedColumn { active, shown, kind: FeedKind::Social } },
                Column::Global => rsx! { FeedColumn { active, shown, kind: FeedKind::Global } },
                Column::Notifications => rsx! { NotificationsColumn { active, shown } },
            }
        }
    }
}

#[component]
pub(in crate::ui) fn TimelineNote(
    id: String,
    column: Column,
    placement: Option<NotePlacement>,
    origin: PublicationOrigin,
) -> Element {
    let nav = navigator();
    let can_pop = placement.is_some();
    let mut interacted = use_signal(|| false);
    use_context_provider(|| super::super::note_navigation::NoteScrollInteracted(interacted));
    rsx! {
        div { class: "feed-slot-detail",
            section { class: "feed-column app-note-column", aria_label: "노트",
                header { class: "app-note-header",
                    button { class: "back-link", aria_label: "뒤로", r#type: "button", onclick: move |_| {
                        if can_pop { nav.go_back(); }
                        else { nav.replace(Route::Timeline {}); }
                    },
                        ArrowLeft {} span { "노트" } span { class: "app-note-origin", ColumnIcon { column } "{column.label()}" }
                    }
                }
                for (id, placement) in [(id, placement)] {
                    div { key: "{id}-{placement:?}", class: "feed-scroll app-note-scroll",
                        onmounted: move |_| interacted.set(false),
                        onwheel: move |_| interacted.set(true),
                        ontouchmove: move |_| interacted.set(true),
                        onkeydown: move |_| interacted.set(true),
                        TransferStatus { origin: origin.clone() }
                        SuspenseBoundary { fallback: |_| rsx! { Loading {} },
                            AppNoteDetail { id, placement: placement.unwrap_or_default(), origin: origin.clone() }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn AppNoteDetail(id: String, placement: NotePlacement, origin: PublicationOrigin) -> Element {
    use_context_provider(|| placement);
    use_context_provider(|| origin);
    rsx! { NoteDetail { id } }
}
