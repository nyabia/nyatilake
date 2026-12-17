mod controls;
mod layout;
mod mobile;
mod scroll;
mod sync;

use self::{
    controls::{focus_field, Gear, WidgetEditor},
    layout::*,
    mobile::DeckSession,
    sync::SyncNotice,
};
use crate::{
    extensions::DeckWidget,
    models::deck::{DeckCell, DeckHeight, DeckKind, DeckLayout, DeckWidth},
};
use dioxus::prelude::*;
use lucide_dioxus::{LayoutGrid, Menu, Pencil, Plus, SquareDashed};
pub(super) use mobile::{
    use_global_publication_origin, use_single_column, DeckScope, MobileOtherColumns, MobilePrimary,
    MobileWorkspace,
};
use std::{borrow::Cow, cell::RefCell, cmp::Reverse, rc::Rc};
use {
    super::composer::publishing::PublicationOrigin, super::composer::publishing::TransferStatus,
    super::deck_widgets::WidgetView, super::feed::NotificationFeedScope,
    super::feed::NotificationRefresh, super::i18n::deck_cell_label, super::i18n::deck_gear_label,
    super::i18n::Message, super::note_navigation::Column, super::note_navigation::NotePlacement,
    super::pages::timeline::ColumnIcon, super::pages::timeline::TimelineFeed,
    super::pages::timeline::TimelineNote, super::shared::ColumnInfo, super::shared::ColumnInfoKind,
    super::shared::Loading, super::shared::MobileColumns, super::AppState, super::Route,
};

#[derive(Clone)]
pub(super) struct Viewer {
    state: AppState,
    revision: u64,
    account: Rc<str>,
}

impl PartialEq for Viewer {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision && self.account == other.account
    }
}

impl Viewer {
    pub(super) fn new(state: AppState, revision: u64, account: &str) -> Self {
        Self {
            state,
            revision,
            account: Rc::from(account),
        }
    }

    fn current(&self) -> bool {
        *self.state.viewer_revision.peek() == self.revision
            && self
                .state
                .account
                .peek()
                .as_ref()
                .is_some_and(|account| account.id.as_str() == self.account.as_ref())
    }
}

#[derive(Clone, PartialEq)]
pub(super) enum Widgets {
    Loading,
    Failed,
    Ready { items: Rc<Vec<DeckWidget>> },
}

impl Widgets {
    fn find(&self, key: &str) -> Option<&DeckWidget> {
        match self {
            Self::Ready { items } => items.iter().find(|widget| widget.id == key),
            _ => None,
        }
    }
}

fn use_widgets(_viewer: Viewer, _shown: bool) -> (Widgets, Callback<()>) {
    super::deck_widgets::use_widget_catalog()
}

fn kind_key(kind: &DeckKind) -> &'static str {
    match kind {
        DeckKind::Widgets { .. } => "widgets",
        DeckKind::Empty => "empty",
        _ => column_for(kind).expect("built-in feed").key(),
    }
}

fn kind_label(kind: &DeckKind) -> Cow<'static, str> {
    match kind {
        DeckKind::Widgets { .. } => Cow::Owned(Message::DeckWidgetContainer.text()),
        DeckKind::Empty => Cow::Owned(Message::DeckEmpty.text()),
        _ => Cow::Borrowed(column_for(kind).expect("built-in feed").label()),
    }
}

#[derive(Default)]
struct StackKeys {
    next: usize,
    previous: Vec<(usize, Vec<String>)>,
}

impl StackKeys {
    fn update(&mut self, layout: &DeckLayout) -> Vec<usize> {
        let mut overlap = Vec::new();
        for (old, (key, ids)) in self.previous.iter().enumerate() {
            for (new, stack) in layout.stacks.iter().enumerate() {
                let matched = stack.iter().filter(|cell| ids.contains(&cell.id)).count();
                if matched > 0 {
                    overlap.push((Reverse(matched), old, new, *key));
                }
            }
        }
        overlap.sort_unstable();
        let mut taken = vec![false; self.previous.len()];
        let mut keys = vec![None; layout.stacks.len()];
        for (_, old, new, key) in overlap {
            if !taken[old] && keys[new].is_none() {
                taken[old] = true;
                keys[new] = Some(key);
            }
        }
        self.previous = layout
            .stacks
            .iter()
            .zip(keys)
            .map(|(stack, key)| {
                let key = key.unwrap_or_else(|| {
                    self.next += 1;
                    self.next
                });
                (key, stack.iter().map(|cell| cell.id.clone()).collect())
            })
            .collect();
        self.previous.iter().map(|(key, _)| *key).collect()
    }
}

#[component]
pub(super) fn DeckWorkspace(
    note_id: Option<String>,
    placement: Option<NotePlacement>,
    shown: bool,
) -> Element {
    let session = use_context::<DeckSession>();
    let DeckSession {
        sync,
        viewer,
        retry,
        change: on_change,
        picked,
        widget_names,
        ..
    } = &session;
    let (sync, retry, on_change, mut picked) = (*sync, *retry, *on_change, *picked);
    let desktop = (use_context::<MobileColumns>().narrow)() == Some(false);
    let shown = shown && desktop;
    let route = use_route::<Route>();
    let nav = navigator();
    let mut jump = use_signal(|| None::<String>);
    let select = use_callback(move |id: String| {
        if picked.peek().as_ref() != Some(&id) {
            picked.set(Some(id));
        }
    });
    let select_and_jump = use_callback(move |id: String| {
        select.call(id.clone());
        jump.set(Some(id));
    });
    let mount_track = scroll::use_scroll_watch(desktop, select);

    let key_map = use_hook(|| Rc::new(RefCell::new(StackKeys::default())));
    let stack_keys = use_memo(move || {
        sync.saved
            .read()
            .as_ref()
            .map_or_else(Vec::new, |saved| key_map.borrow_mut().update(&saved.layout))
    });
    let names = widget_names.read();
    let keys = stack_keys.read();
    let receipt = sync.saved.read();
    let layout = receipt.as_ref().map(|receipt| &receipt.layout);
    let note_target = note_id
        .as_ref()
        .and_then(|_| note_cell(layout?, placement.as_ref()))
        .map(|cell| cell.id.clone());
    let detail = note_id.is_some();
    let loaded = layout.is_some() || sync.failed_to_load();
    let fallback_note = detail && loaded && note_target.is_none();
    let track_shown = shown && !fallback_note;
    let has_cards = layout.is_some_and(|layout| !layout.stacks.is_empty());
    let (widgets, retry_widgets) = use_widgets(viewer.clone(), track_shown && has_cards);
    let can_add = layout.is_some_and(|layout| cells(layout).count() < DeckLayout::MAX_CELLS);
    let stacks = layout
        .into_iter()
        .flat_map(|layout| layout.stacks.iter())
        .zip(keys.iter())
        .scan(1, |number, (stack, key)| {
            let first = *number;
            *number += stack.len();
            Some((stack, key, first))
        });
    let active = layout.and_then(|layout| session.active_cell(layout));
    let active_id = active.map(|cell| cell.id.as_str());
    let editable = sync.editable();

    use_effect(use_reactive(
        (&track_shown, &note_target),
        move |(shown, note_target)| {
            if !shown {
                return;
            }
            if let Some(id) = note_target.or_else(|| picked.peek().clone()) {
                select_and_jump.call(id);
            }
        },
    ));
    use_effect(move || {
        if let Some(id) = jump() {
            jump.set(None);
            scroll::jump(id, false);
        }
    });

    let mut move_focus = sync.focus;
    use_effect(use_reactive((&desktop,), move |(desktop,)| {
        if let Some(id) = move_focus() {
            move_focus.set(None);
            if !id.is_empty() {
                select.call(id.clone());
            }
            if desktop {
                scroll::jump(id, true);
            }
        }
    }));

    let shortcuts = shown && !detail && (viewer.state.interactive)();
    if !desktop {
        return VNode::empty();
    }
    rsx! {
        div { class: "workspace deck-mode", hidden: !shown,
            SyncNotice { sync, retry }
            if track_shown && !has_cards { TransferStatus { origin: PublicationOrigin::Page(Route::Timeline {}) } }
            if shown && !fallback_note {
                if layout.is_some() {
                    if track_shown && !has_cards {
                        div { class: "deck-empty-layout", "data-timeline-shortcuts": shortcuts.then_some(""),
                            div { class: "deck-empty-layout-label",
                                p { {Message::DeckEmptyLayout.text()} }
                                ColumnInfo { label: Message::DeckStart.text(), kind: ColumnInfoKind::EmptyDeck }
                            }
                            div { class: "deck-empty-layout-actions",
                                button { id: "deck-start", r#type: "button", class: "button button-primary", disabled: !editable,
                                    onclick: move |_| on_change.call(DeckChange::Start { id: uuid::Uuid::new_v4().to_string() }),
                                    Plus {} {Message::DeckStart.text()}
                                }
                                button { class: "button deck-widget-create", r#type: "button", disabled: !editable,
                                    onclick: move |_| {
                                        sync.widget_drafts.start();
                                        nav.push(Route::Widgets {});
                                    },
                                    LayoutGrid {} {Message::DeckWidgetCreate.text()}
                                }
                            }
                        }
                    }
                } else if !sync.failed_to_load() {
                    Loading { label: Message::DeckLoading.text() }
                }
            }
            div { id: "deck-track", class: "feed-columns deck-track", hidden: !track_shown || !has_cards,
                "data-timeline-shortcuts": (shortcuts && track_shown && has_cards).then_some(""),
                "data-track-selection": (track_shown && !detail).then_some(""),
                "data-shortcut-key": active_id, onmounted: mount_track,
                if let Some(layout) = layout {
                    for (stack_index, (stack, key, first_number)) in stacks.enumerate() {
                        {
                            let mut fill = false;
                            let mut widest = 0_u16;
                            for cell in stack {
                                match cell.width {
                                    DeckWidth::Fill => fill = true,
                                    DeckWidth::Pixels(width) => widest = widest.max(width),
                                    DeckWidth::Auto => {}
                                }
                            }
                            let stack_style = if fill && widest > 0 { format!("--deck-stack-width:{widest}px;") } else { String::new() };
                            rsx! {
                                div { key: "{key}", class: if fill { "deck-stack deck-stack-fill" } else { "deck-stack" }, style: stack_style,
                                    for (row, cell) in stack.iter().enumerate() {
                                        {
                                            let expanded = note_target.as_deref() == Some(cell.id.as_str());
                                            rsx! {
                                                DeckCard { key: "{cell.id}", cell: cell.clone(), number: first_number + row, widgets: widgets.clone(),
                                                    widget_name: names.get(&cell.id).cloned(),
                                                    editable, can_add,
                                                    directions: Direction::ALL.map(|direction| can_move(layout, stack_index, row, direction)),
                                                    shown: track_shown, note_id: if expanded { note_id.clone() } else { None },
                                                    placement: if expanded { placement.clone() } else { None },
                                                    select, on_change, retry_widgets,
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
            if shown && fallback_note {
                if let Some(id) = note_id {
                    div { class: "deck-fallback",
                        TimelineNote { id, column: placement.as_ref().map_or(Column::Home, |place| place.column), placement,
                            origin: PublicationOrigin::Page(route) }
                    }
                }
            }
        }
    }
}

fn kind_icon(kind: &DeckKind) -> Element {
    match kind {
        DeckKind::Empty => rsx! { SquareDashed {} },
        DeckKind::Widgets { .. } => rsx! { LayoutGrid {} },
        _ => rsx! { ColumnIcon { column: column_for(kind).expect("built-in feed") } },
    }
}

#[component]
fn DeckCard(
    cell: DeckCell,
    widget_name: Option<String>,
    number: usize,
    widgets: Widgets,
    editable: bool,
    can_add: bool,
    directions: [bool; 4],
    shown: bool,
    note_id: Option<String>,
    placement: Option<NotePlacement>,
    select: Callback<String>,
    on_change: EventHandler<DeckChange>,
    retry_widgets: EventHandler<()>,
) -> Element {
    let rendering_key = kind_key(&cell.kind);
    let label = widget_name
        .as_deref()
        .map_or_else(|| kind_label(&cell.kind), Cow::Borrowed);
    let cell_label = deck_cell_label(&label, number);
    let column = column_for(&cell.kind);
    let origin = use_hook(|| PublicationOrigin::DeckCell(cell.id.as_str().into()));

    let mut style = String::new();
    let mut width_class = "";
    match cell.width {
        DeckWidth::Auto => {}
        DeckWidth::Fill => width_class = "deck-width-fill",
        DeckWidth::Pixels(width) => style = format!("--deck-cell-width:{width}px;"),
    }
    let height = match cell.height {
        DeckHeight::Fill => "deck-fill",
        DeckHeight::Fit => "deck-fit",
        DeckHeight::Pixels(height) => {
            use std::fmt::Write;
            let _ = write!(style, "--deck-cell-height:{height}px;");
            "deck-fixed"
        }
    };
    let opened = note_id.is_some();
    let pointer_id = cell.id.clone();
    let focus_id = cell.id.clone();

    let settings = rsx! {
        Gear { cell: cell.clone(), label: deck_gear_label(cell_label.clone()), editable, can_add, directions, on_change }
    };
    let card = rsx! {
        section { id: "deck-cell-{cell.id}", class: "feed-slot deck-cell {height} {width_class}", style, "data-shortcut-key": "{cell.id}",
            onpointerdown: move |_| select.call(pointer_id.clone()), onfocusin: move |_| select.call(focus_id.clone()),
            "data-widget-column": matches!(&cell.kind, DeckKind::Widgets { .. }).then_some(cell.id.as_str()),
            if let DeckKind::Widgets { widgets: ids, .. } = &cell.kind {
                if shown {
                    WidgetColumn {
                        id: cell.id.clone(), name: label.to_string(), info_label: cell_label, ids: ids.clone(),
                        body_class: "deck-cell-body", widgets, retry_widgets, settings,
                        TransferStatus { origin }
                    }
                }
            } else {
                header { class: "deck-cell-heading",
                    super::shared::ColumnTitle {
                        label: label.to_string(), notifications: column == Some(Column::Notifications),
                        {kind_icon(&cell.kind)}
                    }
                    div { class: "deck-cell-heading-actions",
                        if shown && column == Some(Column::Notifications) && !opened {
                            NotificationRefresh {}
                        }
                        if shown {
                            ColumnInfo { key: "{rendering_key}", label: cell_label,
                                kind: column.map_or(ColumnInfoKind::Empty, ColumnInfoKind::Feed),
                            }
                        }
                        {settings}
                    }
                }
                if shown && column.is_none() && !opened { TransferStatus { origin: origin.clone() } }
                div { class: "deck-cell-body",
                    if let Some(column) = column {
                        for column in [column] {
                            TimelineFeed { key: "{rendering_key}", column, active: shown, shown: shown && !opened, deck_cell: Some(cell.id.clone()) }
                        }
                    } else {
                        p { class: "deck-cell-placeholder", {Message::DeckEmptyCell.text()} }
                    }
                    if let Some(id) = note_id {
                        TimelineNote { id, column: column.unwrap_or_default(), placement, origin }
                    }
                }
            }
        }
    };
    if column == Some(Column::Notifications) {
        rsx! { NotificationFeedScope { shown: shown && !opened, {card} } }
    } else {
        card
    }
}

#[component]
fn WidgetColumn(
    id: String,
    name: String,
    info_label: String,
    ids: Vec<String>,
    body_class: &'static str,
    widgets: Widgets,
    retry_widgets: Callback<()>,
    #[props(default = true)] shown: bool,
    settings: Option<Element>,
    #[props(default = VNode::empty())] create_action: Element,
    children: Element,
) -> Element {
    let DeckSession {
        sync, widget_names, ..
    } = use_context::<DeckSession>();
    let editable = sync.editable();
    let drafts = sync.widget_drafts;
    let editing = use_memo({
        let id = id.clone();
        move || drafts.contains(&id)
    });
    let mut return_focus = use_signal(|| None::<bool>);
    let open = use_callback({
        let id = id.clone();
        move |rename: bool| {
            let saved = sync.saved.peek();
            let names = widget_names.peek();
            let Some(DeckKind::Widgets { widgets, .. }) = saved
                .as_ref()
                .and_then(|saved| cell(&saved.layout, &id))
                .map(|cell| &cell.kind)
            else {
                return;
            };
            return_focus.set(Some(rename));
            drafts.open(
                id.clone(),
                names[&id].clone(),
                widgets.clone(),
                rename,
                false,
            );
        }
    });
    if shown && editing() {
        return rsx! { WidgetEditor { id, body_class, widgets, retry_widgets, {children} } };
    }

    let has_settings = settings.is_some();
    rsx! {
        header { class: "deck-cell-heading deck-widget-heading",
            if has_settings {
                super::shared::ColumnTitle { label: name, LayoutGrid {} }
            } else {
                h3 { class: "deck-widget-heading-title", title: &name,
                    LayoutGrid {} span { "{name}" }
                }
            }
            div { class: "deck-cell-heading-actions",
                button { class: "icon-button deck-widget-rename-toggle", r#type: "button", disabled: !editable,
                    aria_label: Message::DeckWidgetRename.text(), title: Message::DeckWidgetRename.text(),
                    onmounted: move |event| {
                        if shown && *return_focus.peek() == Some(true) {
                            return_focus.set(None);
                            focus_field(event);
                        }
                    },
                    onclick: move |_| open.call(true), Pencil {}
                }
                if shown { ColumnInfo { label: info_label, kind: ColumnInfoKind::Widgets } }
                button { class: "icon-button deck-widget-toggle", r#type: "button", disabled: !editable,
                    aria_label: Message::DeckWidgetOptions.text(), title: Message::DeckWidgetOptions.text(),
                    onmounted: move |event| {
                        if shown && *return_focus.peek() == Some(false) {
                            return_focus.set(None);
                            focus_field(event);
                        }
                    },
                    onclick: move |_| open.call(false), Menu {}
                }
                {settings}
                {create_action}
            }
        }
        div { class: body_class,
            {children}
            WidgetContents { widgets, ids, retry_widgets }
        }
    }
}

#[component]
pub(super) fn SingleWidgets(shown: bool) -> Element {
    let DeckSession {
        sync,
        viewer,
        retry,
        widget_names,
        ..
    } = use_context::<DeckSession>();
    let saved = sync.saved.read();
    let names = widget_names.read();
    let groups = saved
        .iter()
        .flat_map(|saved| cells(&saved.layout))
        .filter_map(|cell| match &cell.kind {
            DeckKind::Widgets { widgets, .. } => Some((&cell.id, widgets)),
            _ => None,
        });
    let has_groups = !names.is_empty();
    let single_mobile = (use_context::<MobileColumns>().narrow)() == Some(true) && names.len() == 1;
    let can_add = saved
        .as_ref()
        .is_some_and(|saved| cells(&saved.layout).count() < DeckLayout::MAX_CELLS);
    let (widgets, retry_widgets) = use_widgets(viewer, shown);

    let new_id = sync.widget_drafts.new_id.read();
    let mut restore_create = use_signal(|| false);
    if !shown {
        return VNode::empty();
    }

    let create_action = rsx! {
        if can_add {
            button { class: if single_mobile { "icon-button deck-widget-create" } else { "button button-small deck-widget-create" }, r#type: "button", disabled: !sync.editable(),
                title: Message::DeckWidgetCreate.text(), aria_label: Message::DeckWidgetCreate.text(),
                onmounted: move |event| {
                    if *restore_create.peek() {
                        restore_create.set(false);
                        focus_field(event);
                    }
                },
                onclick: move |_| {
                    restore_create.set(true);
                    sync.widget_drafts.start();
                },
                Plus {}
                if !single_mobile { {Message::DeckWidgetCreate.text()} }
            }
        }
    };

    rsx! {
        section { class: "feed-column single-widget-panel",
            if let Some(id) = new_id.as_ref() {
                WidgetEditor { key: "{id}", id: id.clone(), body_class: "feed-scroll single-widget-scroll",
                    widgets, retry_widgets,
                    SyncNotice { sync, retry }
                    TransferStatus { origin: PublicationOrigin::Page(Route::Widgets {}) }
                }
            } else {
                if !single_mobile {
                    header { class: "column-heading single-widget-heading",
                        h2 { LayoutGrid {} {Message::DeckWidget.text()} }
                        {create_action.clone()}
                    }
                }
                SyncNotice { sync, retry }
                div { class: "feed-scroll single-widget-scroll",
                    TransferStatus { origin: PublicationOrigin::Page(Route::Widgets {}) }
                    if saved.is_none() && !sync.failed_to_load() {
                        Loading { label: Message::DeckLoading.text() }
                    } else if saved.is_some() && !has_groups {
                        div { class: "empty-state",
                            span { class: "empty-icon", LayoutGrid {} }
                            h3 { {Message::WidgetTabEmpty.text()} }
                            if !can_add { p { {Message::DeckWidgetColumnsFull.text()} } }
                        }
                    } else {
                        for (id, ids) in groups {
                            section { class: "single-widget-group", key: "{id}", "data-widget-column": id.as_str(),
                                WidgetColumn {
                                    id: id.clone(), name: names[id].clone(), info_label: names[id].clone(),
                                    ids: ids.clone(), body_class: "single-widget-content", widgets: widgets.clone(), retry_widgets,
                                    create_action: if single_mobile { create_action.clone() } else { VNode::empty() },
                                    children: rsx! {},
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn WidgetContents(widgets: Widgets, ids: Vec<String>, retry_widgets: Callback<()>) -> Element {
    if ids.is_empty() {
        return rsx! { p { class: "deck-cell-placeholder", {Message::DeckWidgetEmpty.text()} } };
    }
    let status = match widgets {
        Widgets::Loading => Some(Message::DeckWidgetLoading),
        Widgets::Failed => Some(Message::DeckWidgetLoadError),
        Widgets::Ready { .. } => None,
    };
    if let Some(status) = status {
        return rsx! {
            p { class: "deck-cell-placeholder", role: "status", {status.text()} }
            if matches!(widgets, Widgets::Failed) {
                button { class: "button button-small deck-widget-retry", r#type: "button",
                    onclick: move |_| retry_widgets.call(()), {Message::DeckRetry.text()}
                }
            }
        };
    }

    rsx! {
        div { class: "deck-widget-contents",
            for id in &ids {
                WidgetPresentation { key: "{id}", id: id.clone(), widgets: widgets.clone(), missing: Message::DeckWidgetUnavailable }
            }
        }
    }
}

#[component]
fn WidgetPresentation(id: String, widgets: Widgets, missing: Message) -> Element {
    if let Some(widget) = widgets.find(&id) {
        return rsx! { WidgetView { widget: widget.clone() } };
    }
    let status = match widgets {
        Widgets::Loading => Message::DeckWidgetLoading,
        Widgets::Failed => Message::DeckWidgetLoadError,
        Widgets::Ready { .. } => missing,
    };
    rsx! { p { class: "deck-cell-placeholder", title: id, role: "status", {status.text()} } }
}
