use super::{
    DeckChange, Viewer, WidgetContents, Widgets,
    layout::{cell, cells},
    sync::{DeckAccess, DeckSync, SyncNotice, use_deck_sync},
    use_widgets,
};
use crate::{
    models::{DeckCell, DeckKind, DeckLayout, DisplayMode},
    ui::{
        Route,
        composer::publishing::{PublicationOrigin, TransferStatus},
        i18n::Message,
        note_navigation::{Column, NotePlacement, current_placement},
        pages::{ColumnIcon, TimelineFeed, TimelineNote},
        shared::{ColumnInfo, ColumnInfoKind, Loading, MobileColumn, MobileColumns, popover_open, use_mobile_columns},
    },
};
use dioxus::prelude::*;
use lucide_dioxus::{Ellipsis, LayoutGrid};
use std::collections::BTreeMap;

const PICKER_ID: &str = "mobile-column-picker";

#[derive(Clone)]
pub(super) struct DeckSession {
    pub(super) sync: DeckSync,
    pub(super) viewer: Viewer,
    pub(super) retry: Callback<()>,
    pub(super) change: Callback<DeckChange>,
    pub(super) picked: Signal<Option<String>>,
    pub(super) widget_names: Memo<BTreeMap<String, String>>,
    single: Signal<Column>,
}

impl DeckSession {
    pub(super) fn active_cell<'a>(&self, layout: &'a DeckLayout) -> Option<&'a DeckCell> {
        self.picked.read().as_deref().and_then(|id| cell(layout, id)).or_else(|| cells(layout).next())
    }
}

pub(in crate::ui) fn use_single_column() -> Signal<Column> {
    use_context::<DeckSession>().single
}

pub(in crate::ui) fn use_global_publication_origin() -> impl Fn() -> PublicationOrigin {
    let route = use_route::<Route>();
    let placement = current_placement();
    let mobile = use_context::<MobileColumns>();
    let session = use_context::<DeckSession>();
    move || {
        let narrow = *mobile.narrow.peek() == Some(true);
        let deck = !narrow && *session.viewer.state.mode.peek() == DisplayMode::Deck;
        let fallback = || PublicationOrigin::Page(route.clone());
        match &route {
            Route::Notifications {} => PublicationOrigin::Feed(Column::Notifications),
            Route::Timeline {} if narrow => {
                let saved = session.sync.saved.peek();
                let selected = mobile.selected.peek();
                if let Some((id, _)) = saved.as_ref().and_then(|saved| selected_widget(&saved.layout, &selected)) {
                    PublicationOrigin::MobileWidget(id.into())
                } else {
                    PublicationOrigin::Feed(mobile_feed(&selected))
                }
            }
            Route::Timeline {} | Route::AppNote { .. } if deck => {
                let saved = session.sync.saved.peek();
                let cell = saved.as_ref().and_then(|saved| {
                    if matches!(route, Route::AppNote { .. }) {
                        super::layout::note_cell(&saved.layout, placement.as_ref())?;
                    }
                    session.active_cell(&saved.layout)
                });
                cell.map_or_else(fallback, |cell| PublicationOrigin::DeckCell(cell.id.as_str().into()))
            }
            Route::Timeline {} => PublicationOrigin::Feed(*session.single.peek()),
            Route::AppNote { .. } => placement.as_ref().and_then(NotePlacement::timeline_column)
                .map_or_else(fallback, PublicationOrigin::Feed),
            _ => fallback(),
        }
    }
}

fn widget_ids<'a>(layout: &'a DeckLayout, id: &str) -> Option<&'a [String]> {
    match &cell(layout, id)?.kind {
        DeckKind::Widgets { widgets, .. } => Some(widgets),
        _ => None,
    }
}

fn selected_widget<'a>(layout: &'a DeckLayout, selected: &'a MobileColumn) -> Option<(&'a str, &'a [String])> {
    let MobileColumn::Widget(id) = selected else { return None; };
    Some((id, widget_ids(layout, id)?))
}

fn mobile_feed(selected: &MobileColumn) -> Column {
    match selected {
        MobileColumn::Feed(column) => *column,
        MobileColumn::Widget(_) => Column::Home,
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
    let picked = use_signal(|| None);
    let single = use_signal(|| Column::Home);
    let widget_names = use_memo(move || sync.saved.read().as_ref().map_or_else(Default::default, |saved| {
        saved.layout.widget_names(&Message::DeckWidget.text())
    }));
    use_context_provider(|| DeckSession { sync, viewer, retry, change, picked, widget_names, single });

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
    let DeckSession { sync, viewer, retry, widget_names, .. } = use_context::<DeckSession>();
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
        let names = widget_names.read();
        cells(&saved.layout).filter_map(|cell| {
            names.get(&cell.id).map(|name| (cell.id.clone(), name.clone()))
        }).collect::<Vec<_>>()
    });

    let query = filter.read().trim().to_lowercase();
    let selected = mobile.selected.read();
    let label = Message::NavigationMore.text();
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

#[component]
pub(in crate::ui) fn MobileColumnInfo(route: Route) -> Element {
    let mobile = use_context::<MobileColumns>();
    let names = use_context::<DeckSession>().widget_names;
    if (mobile.narrow)() != Some(true) { return VNode::empty(); }
    let column = match route {
        Route::Timeline {} => {
            let selected = mobile.selected.read();
            if let MobileColumn::Widget(id) = &*selected {
                if let Some(name) = names.read().get(id) {
                    return rsx! { ColumnInfo { key: "{id}", label: name.clone(), kind: ColumnInfoKind::Widgets } };
                }
            }
            mobile_feed(&selected)
        }
        Route::Notifications {} => Column::Notifications,
        _ => return VNode::empty(),
    };
    rsx! { ColumnInfo { key: "{column.key()}", label: column.label(), kind: ColumnInfoKind::Feed(column) } }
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
    let route = use_route::<Route>();
    let selected = mobile.selected.read();
    let DeckSession { sync, viewer, .. } = use_context::<DeckSession>();
    let saved = sync.saved.read();
    let detail = note_id.is_some();
    let timeline_origin = placement.as_ref().and_then(NotePlacement::timeline_column);
    let widget = saved.as_ref().and_then(|saved| selected_widget(&saved.layout, &selected));

    let column = if detail {
        timeline_origin
    } else if notifications {
        Some(Column::Notifications)
    } else {
        widget.is_none().then(|| mobile_feed(&selected))
    };
    let show_feed = shown && !detail;
    let widget = widget.filter(|_| show_feed && !notifications);
    let (widgets, retry_widgets) = use_widgets(viewer.clone(), widget.is_some_and(|(_, ids)| !ids.is_empty()));
    let retry = matches!(&widgets, Widgets::Failed);
    let shortcuts = show_feed && (viewer.state.interactive)();
    if !shown { return VNode::empty(); }

    rsx! {
        div { class: "workspace mobile-workspace",
            div { class: "feed-columns", "data-timeline-shortcuts": shortcuts.then_some(""),
                "data-shortcut-key": column.map(Column::key),
                for column in column.iter().copied() {
                    div { key: "{column.key()}", class: "feed-slot", "data-shortcut-key": column.key(), hidden: !show_feed,
                        if show_feed { TransferStatus { origin: PublicationOrigin::Feed(column) } }
                        TimelineFeed { column, active: show_feed, shown: show_feed }
                    }
                }
                if let Some(id) = note_id {
                    {
                        let origin = timeline_origin.map_or_else(|| PublicationOrigin::Page(route), PublicationOrigin::Feed);
                        rsx! {
                            TransferStatus { origin: origin.clone() }
                            TimelineNote { id, column: placement.as_ref().map_or(Column::Home, |place| place.column), placement, origin }
                        }
                    }
                }
                if let Some((id, ids)) = widget {
                    div { key: "{id}", class: "mobile-widget-surface",
                        TransferStatus { origin: PublicationOrigin::MobileWidget(id.into()) }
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
