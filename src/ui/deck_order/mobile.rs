use super::{
    DeckChange, Viewer, WidgetContents, Widgets,
    layout::{cell, cells},
    sync::{DeckAccess, DeckSync, SyncNotice, use_deck_sync},
    use_widgets,
};
use crate::{
    models::{DeckKind, DeckLayout},
    ui::{
        Route,
        i18n::Message,
        note_navigation::{Column, NotePlacement, Workspace},
        pages::{ColumnIcon, TimelineFeed, TimelineNote},
        shared::{Loading, MobileColumn, MobileColumns, popover_open, use_mobile_columns},
    },
};
use dioxus::prelude::*;
use lucide_dioxus::{Ellipsis, LayoutGrid};

const PICKER_ID: &str = "mobile-column-picker";

#[derive(Clone)]
pub(super) struct DeckSession {
    pub(super) sync: DeckSync,
    pub(super) viewer: Viewer,
    pub(super) retry: Callback<()>,
    pub(super) change: Callback<DeckChange>,
}

fn widget_ids<'a>(layout: &'a DeckLayout, id: &str) -> Option<&'a [String]> {
    match &cell(layout, id)?.kind {
        DeckKind::Widgets { widgets, .. } => Some(widgets),
        _ => None,
    }
}

#[component]
pub(in crate::ui) fn DeckScope(viewer: Viewer, desktop_visible: bool, children: Element) -> Element {
    let mut mobile = use_mobile_columns();
    let access = match (mobile.narrow)() {
        Some(true) => DeckAccess::Mobile,
        Some(false) if desktop_visible => DeckAccess::Desktop,
        _ => DeckAccess::Hidden,
    };
    let (sync, retry, change) = use_deck_sync(viewer.clone(), access);
    use_context_provider(|| mobile);
    use_context_provider(|| DeckSession { sync, viewer, retry, change });

    use_effect(move || {
        let removed = match &*mobile.selected.read() {
            MobileColumn::Widget(id) => sync.saved.read().as_ref().is_some_and(|saved| widget_ids(&saved.layout, id).is_none()),
            MobileColumn::Feed(_) => false,
        };
        if removed {
            mobile.selected.set(MobileColumn::Feed(Column::Home));
        }
    });
    children
}

#[component]
pub(in crate::ui) fn MobileMore(route: Route) -> Element {
    let mut mobile = use_context::<MobileColumns>();
    let DeckSession { sync, viewer, retry, .. } = use_context::<DeckSession>();
    let nav = navigator();
    let mut filter = use_signal(String::new);
    let mut open = use_signal(|| false);
    let timeline = matches!(route, Route::Timeline {});
    let notifications = matches!(route, Route::Notifications {});
    let composer = viewer.state.composer_open;
    use_effect(use_reactive((&route,), move |_| {
        if *open.peek() { close_picker(); }
    }));
    use_effect(move || {
        if composer() && *open.peek() { close_picker(); }
    });

    let options = use_memo(move || {
        let saved = sync.saved.read();
        let Some(saved) = saved.as_ref() else { return Vec::new(); };
        let mut names = saved.layout.widget_names(&Message::DeckWidget.text());
        cells(&saved.layout).filter_map(|cell| {
            names.remove(&cell.id).map(|name| (cell.id.clone(), name))
        }).collect::<Vec<_>>()
    });

    let query = filter.read().trim().to_lowercase();
    let selected = mobile.selected.read();
    let label = Message::MobileMore.text();
    let show_notifications = Column::Notifications.label().contains(query.as_str());
    let widgets = options.read();
    let matching = widgets.iter().filter(|(_, name)| query.is_empty() || name.to_lowercase().contains(query.as_str()));
    let loaded = sync.saved.read().is_some();
    let no_matches = loaded && !show_notifications && matching.clone().next().is_none();
    let current = notifications || (timeline && matches!(&*selected, MobileColumn::Widget(_)));

    rsx! {
        button { class: if current { "mobile-more-trigger selected" } else { "mobile-more-trigger" },
            r#type: "button", aria_label: label.clone(), aria_expanded: open(),
            aria_controls: PICKER_ID, "popovertarget": PICKER_ID,
            onclick: move |_| { if !open() { filter.set(String::new()); } },
            Ellipsis {} span { "{label}" }
        }
        div { id: PICKER_ID, class: "mobile-more-picker", popover: "auto", role: "group", aria_label: label,
            ontoggle: move |event| open.set(popover_open(event)),
            input { r#type: "search", aria_label: Message::MobileColumnSearch.text(),
                placeholder: Message::MobileColumnSearch.text(), value: "{filter}",
                oninput: move |event| filter.set(event.value()),
            }
            if show_notifications {
                button { class: "action-popover-option", r#type: "button", aria_pressed: notifications,
                    "popovertarget": PICKER_ID, "popovertargetaction": "hide",
                    onclick: move |_| { if !notifications { nav.push(Route::Notifications {}); } },
                    ColumnIcon { column: Column::Notifications } span { {Column::Notifications.label()} }
                }
            }
            for (id, name) in matching {
                {
                    let pressed = timeline && matches!(&*selected, MobileColumn::Widget(current) if current == id);
                    let id = id.clone();
                    rsx! {
                        button { key: "{id}", class: "action-popover-option", r#type: "button", aria_pressed: pressed,
                            "popovertarget": PICKER_ID, "popovertargetaction": "hide",
                            onclick: move |_| {
                                mobile.selected.set(MobileColumn::Widget(id.clone()));
                                if !timeline { nav.push(Route::Timeline {}); }
                            },
                            LayoutGrid {} span { "{name}" }
                        }
                    }
                }
            }
            if no_matches { p { class: "deck-cell-placeholder", role: "status", {Message::MobileColumnNoMatch.text()} } }
            if !loaded && !sync.failed_to_load() {
                Loading { label: Message::DeckLoading.text() }
            }
            SyncNotice { sync, retry }
        }
    }
}

fn close_picker() {
    let eval = document::eval(r#"
        const popup = document.getElementById(await dioxus.recv());
        if (popup?.matches(':popover-open')) popup.hidePopover();
    "#);
    let _ = eval.send(PICKER_ID);
}

#[component]
pub(in crate::ui) fn MobileWorkspace(
    note_id: Option<String>,
    placement: Option<NotePlacement>,
    shown: bool,
    notifications: bool,
) -> Element {
    let mobile = use_context::<MobileColumns>();
    let selected = mobile.selected.read();
    let DeckSession { sync, viewer, .. } = use_context::<DeckSession>();
    let saved = sync.saved.read();
    let detail = note_id.is_some();
    let timeline_origin = placement.as_ref().filter(|place| place.from == Workspace::Timeline);
    let widget = match &*selected {
        MobileColumn::Widget(id) => saved.as_ref().and_then(|saved| {
            widget_ids(&saved.layout, id).map(|ids| (id, ids))
        }),
        MobileColumn::Feed(_) => None,
    };

    let column = if detail {
        timeline_origin.map(|place| place.column)
    } else if notifications {
        Some(Column::Notifications)
    } else if let MobileColumn::Feed(column) = &*selected {
        Some(*column)
    } else {
        widget.is_none().then_some(Column::Home)
    };
    let show_feed = shown && !detail;
    let widget = widget.filter(|_| show_feed && !notifications);
    let (widgets, retry_widgets) = use_widgets(viewer.clone(), widget.is_some_and(|(_, ids)| !ids.is_empty()));
    let retry = matches!(&widgets, Widgets::Failed);
    let shortcuts = show_feed && (viewer.state.interactive)();
    if !shown { return VNode::empty(); }

    rsx! {
        div { class: "workspace mobile-workspace",
            super::TimelineTransferStatus {}
            div { class: "feed-columns", "data-timeline-shortcuts": shortcuts.then_some(""),
                "data-shortcut-key": column.map(Column::key),
                if let Some(column) = column {
                    div { key: "{column.key()}", class: "feed-slot", "data-shortcut-key": column.key(), hidden: !show_feed,
                        TimelineFeed { column, active: show_feed, shown: show_feed }
                    }
                }
                if let Some(id) = note_id {
                    TimelineNote { id, column: placement.as_ref().map_or(Column::Home, |place| place.column), placement }
                }
                if let Some((id, ids)) = widget {
                    div { key: "{id}", class: "mobile-widget-surface",
                        WidgetContents { widgets, ids: ids.to_vec() }
                        if retry && !ids.is_empty() {
                            button { class: "button button-small mobile-widget-retry", r#type: "button",
                                onclick: move |_| retry_widgets.call(()), {Message::DeckRetry.text()}
                            }
                        }
                    }
                }
            }
        }
    }
}
