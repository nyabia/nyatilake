use super::{
    layout::{cell, cells},
    sync::{use_deck_sync, DeckAccess, DeckSync, SyncNotice},
    use_widgets, DeckChange, Viewer, WidgetColumn,
};
use crate::{
    models::{
        deck::{DeckCell, DeckKind, DeckLayout},
        preferences::DisplayMode,
    },
    ui::{
        composer::publishing::{PublicationOrigin, TransferStatus},
        i18n::Message,
        note_navigation::{current_placement, Column, NotePlacement},
        pages::timeline::{ColumnIcon, TimelineFeed, TimelineNote},
        shared::{
            popover_open, use_mobile_columns, ColumnInfo, ColumnInfoKind, Loading, MobileColumn,
            MobileColumns,
        },
        Route,
    },
};
use dioxus::prelude::*;
use lucide_dioxus::{ChevronUp, LayoutGrid};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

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
    secondary: Signal<Option<MobileColumn>>,
}

impl DeckSession {
    pub(super) fn active_cell<'a>(&self, layout: &'a DeckLayout) -> Option<&'a DeckCell> {
        self.picked
            .read()
            .as_deref()
            .and_then(|id| cell(layout, id))
            .or_else(|| cells(layout).next())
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
                if let Some((id, _)) = saved
                    .as_ref()
                    .and_then(|saved| selected_widget(&saved.layout, &selected))
                {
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
                cell.map_or_else(fallback, |cell| {
                    PublicationOrigin::DeckCell(cell.id.as_str().into())
                })
            }
            Route::Timeline {} => PublicationOrigin::Feed(*session.single.peek()),
            Route::AppNote { .. } => placement
                .as_ref()
                .and_then(NotePlacement::timeline_column)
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

fn selected_widget<'a>(
    layout: &'a DeckLayout,
    selected: &'a MobileColumn,
) -> Option<(&'a str, &'a [String])> {
    let MobileColumn::Widget(id) = selected else {
        return None;
    };
    Some((id, widget_ids(layout, id)?))
}

fn mobile_feed(selected: &MobileColumn) -> Column {
    match selected {
        MobileColumn::Feed(column) => *column,
        MobileColumn::Widget(_) => Column::Home,
    }
}

fn secondary_destination<'a>(
    selected: &'a MobileColumn,
    secondary: Option<&'a MobileColumn>,
    shortcut: Column,
    names: &BTreeMap<String, String>,
    timeline: bool,
) -> Option<&'a MobileColumn> {
    let candidates = if timeline {
        [Some(selected), secondary]
    } else {
        [secondary, Some(selected)]
    };
    candidates
        .into_iter()
        .flatten()
        .find(|target| match target {
            MobileColumn::Feed(column) => *column != shortcut && *column != Column::Notifications,
            MobileColumn::Widget(id) => names.contains_key(id),
        })
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod remembered_column {
    use super::{Column, MobileColumn};

    fn key(account: &str) -> String {
        format!("nyatilake.mobile.secondary.{account}")
    }

    pub(super) fn load(account: &str) -> Option<MobileColumn> {
        let storage = web_sys::window()?.local_storage().ok()??;
        let value = storage.get_item(&key(account)).ok()??;
        if let Some(id) = value.strip_prefix("widget:") {
            return Some(MobileColumn::Widget(id.to_owned()));
        }
        Column::ALL
            .into_iter()
            .find(|column| column.key() == value)
            .map(MobileColumn::Feed)
    }

    pub(super) fn save(account: &str, target: &MobileColumn) {
        if let Some(storage) =
            web_sys::window().and_then(|window| window.local_storage().ok().flatten())
        {
            let value = match target {
                MobileColumn::Feed(column) => column.key().to_owned(),
                MobileColumn::Widget(id) => format!("widget:{id}"),
            };
            let _ = storage.set_item(&key(account), &value);
        }
    }
}

#[component]
pub(in crate::ui) fn DeckScope(
    viewer: Viewer,
    desktop_visible: bool,
    children: Element,
) -> Element {
    let mut mobile = use_mobile_columns();
    let widgets_page = matches!(use_route::<Route>(), Route::Widgets {});
    let access = match (mobile.narrow)() {
        Some(_) if widgets_page => DeckAccess::Layout,
        Some(false) if desktop_visible => DeckAccess::Layout,
        Some(true) => DeckAccess::Browse,
        _ => DeckAccess::Hidden,
    };
    let (sync, retry, change) = use_deck_sync(viewer.clone(), access);
    use_context_provider(|| mobile);

    let picked = use_signal(|| None);
    let single = use_signal(|| Column::Home);
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    let secondary = use_signal(|| remembered_column::load(&viewer.account));
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    let secondary = use_signal(|| None);
    let widget_names = use_memo(move || {
        sync.saved
            .read()
            .as_ref()
            .map_or_else(Default::default, |saved| {
                saved.layout.widget_names(&Message::DeckWidget.text())
            })
    });
    let viewer_state = viewer.state;
    use_context_provider(|| DeckSession {
        sync,
        viewer,
        retry,
        change,
        picked,
        widget_names,
        single,
        secondary,
    });

    use_effect(move || {
        let removed = match &*mobile.selected.read() {
            MobileColumn::Widget(id) => sync
                .saved
                .read()
                .as_ref()
                .is_some_and(|saved| widget_ids(&saved.layout, id).is_none()),
            MobileColumn::Feed(_) => false,
        };
        if removed {
            mobile.selected.set(MobileColumn::Feed(Column::from(
                *viewer_state.mobile_primary_feed.peek(),
            )));
        }
    });
    children
}

fn use_select_column(mut mobile: MobileColumns, timeline: bool) -> Callback<MobileColumn> {
    let nav = navigator();
    let DeckSession {
        viewer,
        mut secondary,
        ..
    } = use_context::<DeckSession>();
    use_callback(move |target: MobileColumn| {
        if timeline && *mobile.selected.peek() == target {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            {
                let selector = match target {
                    MobileColumn::Feed(_) => ".mobile-workspace .feed-slot:not([hidden]) .feed-slot-list:not([hidden]) .feed-scroll",
                    MobileColumn::Widget(_) => ".mobile-workspace .mobile-widget-surface:not([hidden]) .mobile-widget-content",
                };
                let Some(doc) = web_sys::window().and_then(|window| window.document()) else {
                    return;
                };
                if let Ok(Some(surface)) = doc.query_selector(selector) {
                    surface.set_scroll_top(0);
                }
            }
            return;
        }

        if target != MobileColumn::Feed(Column::from(*viewer.state.mobile_primary_feed.peek()))
            && target != MobileColumn::Feed(Column::Notifications)
        {
            #[cfg(all(feature = "web", target_arch = "wasm32"))]
            remembered_column::save(&viewer.account, &target);
            secondary.set(Some(target.clone()));
        }
        mobile.selected.set(target);
        if !timeline {
            nav.push(Route::Timeline {});
        }
    })
}

#[component]
pub(in crate::ui) fn MobilePrimary() -> Element {
    let mobile = use_context::<MobileColumns>();
    let state = use_context::<DeckSession>().viewer.state;
    let shortcut = Column::from((state.mobile_primary_feed)());
    let timeline = matches!(use_route::<Route>(), Route::Timeline {});
    let select = use_select_column(mobile, timeline);
    let active = timeline
        && (mobile.narrow)() == Some(true)
        && *mobile.selected.read() == MobileColumn::Feed(shortcut);
    rsx! {
        button { id: "mobile-primary-feed", r#type: "button", class: if active { "nav-item active" } else { "nav-item" },
            aria_current: active.then_some("page"), onclick: move |_| select.call(MobileColumn::Feed(shortcut)),
            ColumnIcon { column: shortcut } span { {shortcut.label()} }
        }
    }
}

#[component]
pub(in crate::ui) fn MobileOtherColumns() -> Element {
    let mobile = use_context::<MobileColumns>();
    // Unmount the native top-layer popover and its help panels on a desktop resize.
    if (mobile.narrow)() != Some(true) {
        return VNode::empty();
    }
    rsx! { MobileColumnPicker {} }
}

#[component]
fn MobileColumnPicker() -> Element {
    let mobile = use_context::<MobileColumns>();
    let DeckSession {
        viewer,
        widget_names,
        secondary,
        ..
    } = use_context::<DeckSession>();
    let state = viewer.state;
    let route = use_route::<Route>();
    let shortcut = Column::from((state.mobile_primary_feed)());
    let timeline = matches!(route, Route::Timeline {});

    let selected = mobile.selected.read();
    let names = widget_names.read();
    let remembered = secondary.read();
    let destination =
        secondary_destination(&selected, remembered.as_ref(), shortcut, &names, timeline)
            .cloned()
            .unwrap_or(MobileColumn::Feed(if shortcut == Column::Local {
                Column::Home
            } else {
                Column::Local
            }));
    let active = timeline && destination == *selected;
    let (column, name) = match &destination {
        MobileColumn::Feed(column) => (Some(*column), column.label()),
        MobileColumn::Widget(id) => (None, names[id].as_str()),
    };
    let name = name.to_owned();
    let select = use_select_column(mobile, timeline);
    let current = match route {
        Route::Notifications {} => Some(Column::Notifications),
        Route::Timeline {} if *selected == MobileColumn::Feed(shortcut) => Some(shortcut),
        _ => None,
    };

    let mut open = use_signal(|| false);
    use_effect(use_reactive((&route,), move |_| {
        if *open.peek() {
            close_picker();
        }
    }));
    use_effect(move || {
        if (state.composer_open)() && *open.peek() {
            close_picker();
        }
    });

    let action = Message::MobileColumns.text();
    let label = format!("{action}: {name}");
    rsx! {
        button { id: "mobile-other-columns", class: if active { "nav-item active" } else { "nav-item" }, r#type: "button",
            aria_current: active.then_some("page"), aria_label: label.clone(), title: label,
            aria_expanded: open(), aria_controls: PICKER_ID, "popovertarget": PICKER_ID,
            onclick: move |event| {
                if !active {
                    event.prevent_default();
                    select.call(destination.clone());
                } else if *open.peek() {
                    event.prevent_default();
                    close_picker();
                    select.call(mobile.selected.peek().clone());
                }
            },
            ChevronUp { class: "mobile-column-caret" }
            if let Some(column) = column { ColumnIcon { column } } else { LayoutGrid {} }
            span { class: "mobile-column-trigger-label", "{name}" }
        }
        div { id: PICKER_ID, class: "mobile-more-picker", popover: "auto", role: "group", aria_label: action,
            ontoggle: move |event| open.set(popover_open(event)),
            if open() { MobilePickerContents { shortcut, current, timeline } }
        }
    }
}

#[component]
fn MobilePickerContents(shortcut: Column, current: Option<Column>, timeline: bool) -> Element {
    let mobile = use_context::<MobileColumns>();
    let select = use_select_column(mobile, timeline);
    let DeckSession {
        sync,
        retry,
        widget_names,
        ..
    } = use_context::<DeckSession>();
    let mut filter = use_signal(String::new);
    let query = filter.read().trim().to_lowercase();
    let matches = |name: &str| query.is_empty() || name.to_lowercase().contains(query.as_str());

    let mut feeds = Column::ALL
        .into_iter()
        .filter(|&column| {
            column != Column::Notifications && column != shortcut && matches(column.label())
        })
        .peekable();
    let saved = sync.saved.read();
    let names = widget_names.read();
    let mut widgets = saved
        .iter()
        .flat_map(|saved| cells(&saved.layout))
        .filter_map(|cell| {
            let name = names.get(&cell.id)?;
            matches(name).then_some((&cell.id, name))
        })
        .peekable();
    let no_matches = saved.is_some() && feeds.peek().is_none() && widgets.peek().is_none();
    let selected = mobile.selected.read();

    rsx! {
        if let Some(column) = current {
            div { class: "mobile-column-picker-heading",
                span { {column.label()} }
                ColumnInfo { key: "{column.key()}", label: column.label(), kind: ColumnInfoKind::Feed(column) }
            }
        }
        input { r#type: "search", aria_label: Message::MobileColumnSearch.text(),
            placeholder: Message::MobileColumnSearch.text(), value: "{filter}", oninput: move |event| filter.set(event.value()),
        }
        for column in feeds {
            MobilePickerRow { key: "{column.key()}", target: MobileColumn::Feed(column), label: column.label(),
                pressed: timeline && *selected == MobileColumn::Feed(column), select }
        }
        for (id, name) in widgets {
            MobilePickerRow { key: "{id}", target: MobileColumn::Widget(id.clone()), label: name.clone(),
                pressed: timeline && matches!(&*selected, MobileColumn::Widget(current) if current == id), select }
        }
        if no_matches { p { class: "deck-cell-placeholder", role: "status", {Message::MobileColumnNoMatch.text()} } }
        if saved.is_none() && !sync.failed_to_load() { Loading { label: Message::DeckLoading.text() } }
        SyncNotice { sync, retry }
    }
}

#[component]
fn MobilePickerRow(
    target: MobileColumn,
    label: String,
    pressed: bool,
    select: Callback<MobileColumn>,
) -> Element {
    let (icon, kind) = match &target {
        MobileColumn::Feed(column) => (
            rsx! { ColumnIcon { column: *column } },
            ColumnInfoKind::Feed(*column),
        ),
        MobileColumn::Widget(_) => (rsx! { LayoutGrid {} }, ColumnInfoKind::Widgets),
    };
    rsx! {
        div { class: "mobile-column-picker-row",
            button { class: "action-popover-option", r#type: "button", aria_pressed: pressed,
                "popovertarget": PICKER_ID, "popovertargetaction": "hide", onclick: move |_| select.call(target.clone()),
                {icon} span { "{label}" }
            }
            ColumnInfo { label, kind }
        }
    }
}

fn close_picker() {
    let eval = document::eval(
        r#"
        const popup = document.getElementById(await dioxus.recv());
        if (popup?.matches(':popover-open')) popup.hidePopover();
    "#,
    );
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
    let DeckSession {
        sync,
        viewer,
        retry,
        widget_names,
        ..
    } = use_context::<DeckSession>();
    let saved = sync.saved.read();
    let names = widget_names.read();
    let detail = note_id.is_some();
    let timeline_origin = placement.as_ref().and_then(NotePlacement::timeline_column);
    let widget = saved
        .as_ref()
        .and_then(|saved| selected_widget(&saved.layout, &selected));

    let visited_feeds = use_hook(|| Rc::new(RefCell::new(Vec::<Column>::new())));
    let visited_widgets = use_hook(|| Rc::new(RefCell::new(Vec::<String>::new())));

    let column = if detail {
        timeline_origin
    } else if notifications {
        Some(Column::Notifications)
    } else {
        match &*selected {
            MobileColumn::Feed(column) => Some(*column),
            MobileColumn::Widget(_) => None,
        }
    };
    let show_feed = shown && !detail;
    let widget = widget.filter(|_| show_feed && !notifications);
    if show_feed {
        if let Some(column) = column {
            let mut visited = visited_feeds.borrow_mut();
            if !visited.contains(&column) {
                visited.push(column);
            }
        }
        if let Some((id, _)) = widget {
            let mut visited = visited_widgets.borrow_mut();
            if !visited.iter().any(|current| current == id) {
                visited.push(id.to_owned());
            }
        }
    }
    if let Some(saved) = saved.as_ref() {
        visited_widgets
            .borrow_mut()
            .retain(|id| widget_ids(&saved.layout, id).is_some());
    }

    let feeds = visited_feeds.borrow();
    let widget_ids_seen = visited_widgets.borrow();
    let (widgets, retry_widgets) = use_widgets(viewer.clone(), widget.is_some());
    let shortcuts = show_feed && (viewer.state.interactive)();

    rsx! {
        div { class: "workspace mobile-workspace", hidden: !shown,
            if shown && (widget.is_some() || !sync.failed_to_load()) { SyncNotice { sync, retry } }
            div { class: "feed-columns", "data-timeline-shortcuts": shortcuts.then_some(""),
                "data-shortcut-key": column.map(Column::key),
                for feed in feeds.iter().copied() {
                    div { key: "{feed.key()}", class: "feed-slot", "data-shortcut-key": feed.key(), hidden: !show_feed || column != Some(feed),
                        TimelineFeed { column: feed, active: show_feed && column == Some(feed), shown: show_feed && column == Some(feed) }
                    }
                }
                if let Some(id) = note_id {
                    {
                        let origin = timeline_origin.map_or_else(|| PublicationOrigin::Page(route), PublicationOrigin::Feed);
                        rsx! {
                            TimelineNote { id, column: placement.as_ref().map_or(Column::Home, |place| place.column), placement, origin }
                        }
                    }
                }
                for id in widget_ids_seen.iter() {
                    if let Some(ids) = saved.as_ref().and_then(|saved| widget_ids(&saved.layout, id)) {
                        {
                            let visible = widget.is_some_and(|(selected, _)| selected == id.as_str());
                            rsx! {
                                section { key: "{id}", class: "mobile-widget-surface", hidden: !visible, "data-widget-column": id.as_str(),
                                    WidgetColumn {
                                        id: id.clone(), name: names[id].clone(), info_label: names[id].clone(), shown: visible,
                                        ids: ids.to_vec(), body_class: "mobile-widget-content", widgets: widgets.clone(), retry_widgets,
                                        if visible { TransferStatus { origin: PublicationOrigin::MobileWidget(id.as_str().into()) } }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_destination_tracks_selection_and_validity() {
        let home = MobileColumn::Feed(Column::Home);
        let local = MobileColumn::Feed(Column::Local);
        let widget = MobileColumn::Widget("widget".into());
        let notifications = MobileColumn::Feed(Column::Notifications);
        let mut names = BTreeMap::from([("widget".into(), "위젯".into())]);

        assert_eq!(
            secondary_destination(&home, None, Column::Home, &names, true),
            None
        );
        assert_eq!(
            secondary_destination(&home, Some(&local), Column::Home, &names, true),
            Some(&local)
        );
        assert_eq!(
            secondary_destination(&local, Some(&widget), Column::Home, &names, true),
            Some(&local)
        );
        assert_eq!(
            secondary_destination(&local, Some(&widget), Column::Home, &names, false),
            Some(&widget)
        );

        names.clear();
        assert_eq!(
            secondary_destination(&home, Some(&widget), Column::Home, &names, false),
            None
        );
        assert_eq!(
            secondary_destination(&home, Some(&local), Column::Local, &names, false),
            Some(&home)
        );
        assert_eq!(
            secondary_destination(&home, Some(&notifications), Column::Home, &names, false),
            None
        );
    }
}
