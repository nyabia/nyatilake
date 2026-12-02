use super::{CellEdit, DeckChange, Direction, Widgets, kind_key, kind_label};
use crate::{
    models::{DeckCell, DeckHeight, DeckKind, DeckLayout, DeckWidth, SavedDeck},
    ui::{i18n::Message, shared::popover_open},
};
use dioxus::prelude::*;
use lucide_dioxus::{
    ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Check, Columns2, Minimize, Pencil, Plus, RefreshCw,
    Ruler, Settings, StretchHorizontal, StretchVertical, Trash, X,
};

#[derive(Clone, PartialEq)]
struct Draft {
    kind: DeckKind,
    widget_name: String,
    widget_ids: Vec<String>,
    width_mode: WidthMode,
    width: String,
    height_mode: HeightMode,
    height: String,
}

#[derive(Clone, Copy, PartialEq)]
enum WidthMode { Auto, Fill, Fixed }

#[derive(Clone, Copy, PartialEq)]
enum HeightMode { Fill, Fit, Fixed }

impl Draft {
    fn new(cell: &DeckCell, widget_name: Option<&str>) -> Self {
        let (width_mode, width) = match cell.width {
            DeckWidth::Auto => (WidthMode::Auto, 360),
            DeckWidth::Fill => (WidthMode::Fill, 360),
            DeckWidth::Pixels(px) => (WidthMode::Fixed, px),
        };
        let (height_mode, height) = match cell.height {
            DeckHeight::Fill => (HeightMode::Fill, 320),
            DeckHeight::Fit => (HeightMode::Fit, 320),
            DeckHeight::Pixels(px) => (HeightMode::Fixed, px),
        };
        let (kind, widget_ids) = match &cell.kind {
            DeckKind::Widgets { widgets, .. } => (widget_kind(), widgets.clone()),
            kind => (kind.clone(), Vec::new()),
        };
        Self {
            kind,
            widget_name: widget_name.unwrap_or_default().to_owned(),
            widget_ids,
            width_mode,
            width: width.to_string(),
            height_mode,
            height: height.to_string(),
        }
    }

    fn width(&self) -> Option<DeckWidth> {
        Some(match self.width_mode {
            WidthMode::Auto => DeckWidth::Auto,
            WidthMode::Fill => DeckWidth::Fill,
            WidthMode::Fixed => DeckWidth::Pixels(pixel_value(&self.width, DeckLayout::WIDTH)?),
        })
    }

    fn height(&self) -> Option<DeckHeight> {
        Some(match self.height_mode {
            HeightMode::Fill => DeckHeight::Fill,
            HeightMode::Fit => DeckHeight::Fit,
            HeightMode::Fixed => DeckHeight::Pixels(pixel_value(&self.height, DeckLayout::HEIGHT)?),
        })
    }

    fn name_error(&self, layout: Option<&DeckLayout>, id: &str) -> Option<Message> {
        let name = self.widget_name.trim();
        if !self.is_widget() || name.is_empty() { return None; }
        if name.chars().count() > DeckLayout::MAX_WIDGET_NAME || name.contains('\0') {
            return Some(Message::DeckWidgetInvalidName);
        }
        if layout.is_some_and(|layout| layout.widget_name_taken(name, id)) {
            return Some(Message::DeckWidgetNameTaken);
        }
        None
    }

    fn is_widget(&self) -> bool {
        matches!(self.kind, DeckKind::Widgets { .. })
    }

    fn automatic_name(&self, layout: Option<&DeckLayout>, id: &str) -> String {
        if !self.is_widget() || !self.widget_name.trim().is_empty() {
            return String::new();
        }
        let base = Message::DeckWidget.text();
        if let Some(layout) = layout {
            layout.next_widget_name(&base, id)
        } else {
            base
        }
    }

    fn kind_changed(&self, cell: &DeckCell, saved_name: Option<&str>, automatic_name: &str) -> bool {
        match &cell.kind {
            DeckKind::Widgets { widgets, .. } if self.is_widget() => {
                let name = self.widget_name.trim();
                let name = if name.is_empty() { automatic_name } else { name };
                saved_name != Some(name) || *widgets != self.widget_ids
            }
            _ => self.kind != cell.kind,
        }
    }

    fn edit(&self, cell: &DeckCell, kind_changed: bool) -> Option<CellEdit> {
        let width = self.width()?;
        let height = self.height()?;
        let kind = kind_changed.then(|| {
            if self.is_widget() {
                let name = self.widget_name.trim();
                DeckKind::Widgets {
                    name: (!name.is_empty()).then(|| name.to_owned()),
                    widgets: self.widget_ids.clone(),
                }
            } else {
                self.kind.clone()
            }
        });
        Some(CellEdit {
            kind,
            width: (width != cell.width).then_some(width),
            height: (height != cell.height).then_some(height),
        })
    }
}

fn pixel_value(text: &str, range: std::ops::RangeInclusive<u16>) -> Option<u16> {
    let value = text.parse().ok()?;
    range.contains(&value).then_some(value)
}

fn widget_kind() -> DeckKind {
    DeckKind::Widgets { name: None, widgets: Vec::new() }
}

fn matches_search(query: &str, label: &str, key: &str) -> bool {
    query.is_empty()
        || label.contains(query)
        || key.contains(query)
        || label.to_lowercase().contains(query)
        || key.to_ascii_lowercase().contains(query)
}

#[component]
fn SettingsSearch(label: String, query: Signal<String>, #[props(default)] focus: bool) -> Element {
    let mut query = query;
    rsx! {
        label { class: "deck-settings-field",
            span { "{label}" }
            input {
                r#type: "search", value: query(),
                onmounted: move |event| {
                    if focus { focus_field(event); }
                },
                oninput: move |event| query.set(event.value()),
                onkeydown: move |event| {
                    if event.key() == Key::Enter && !event.is_composing() {
                        event.prevent_default();
                    }
                },
            }
        }
    }
}

fn focus_field(event: MountedEvent) {
    let field = event.data();
    spawn(async move {
        let _ = field.set_focus(true).await;
    });
}

#[component]
fn KindPicker(group: String, draft: Signal<Draft>) -> Element {
    let mut draft = draft;
    let query = use_signal(String::new);
    let normalized = query.read().trim().to_lowercase();
    let selected = kind_key(&draft.read().kind);
    let choices = [
        DeckKind::Empty, DeckKind::Home, DeckKind::Local, DeckKind::Social,
        DeckKind::Notifications, widget_kind(),
    ];
    let mut matches = choices.into_iter().filter_map(|kind| {
        let value = kind_key(&kind);
        let label = kind_label(&kind);
        matches_search(&normalized, &label, value).then_some((kind, value, label))
    }).peekable();
    let empty = matches.peek().is_none();

    rsx! {
        fieldset { class: "deck-kind-picker",
            legend { {Message::DeckKind.text()} }
            SettingsSearch { label: Message::DeckKindSearch.text(), query }
            div { class: "deck-kind-options",
                for (kind, value, label) in matches {
                    label { class: "deck-mode-option", key: "{value}",
                        input {
                            r#type: "radio", name: "{group}", value, checked: selected == value,
                            onchange: move |_| draft.write().kind = kind.clone(),
                        }
                        span { "{label}" }
                    }
                }
            }
            if empty { p { role: "status", {Message::DeckNoMatches.text()} } }
        }
    }
}

fn width_mode_value(mode: WidthMode) -> &'static str {
    match mode { WidthMode::Auto => "auto", WidthMode::Fill => "fill", WidthMode::Fixed => "fixed" }
}

fn height_mode_value(mode: HeightMode) -> &'static str {
    match mode { HeightMode::Fill => "fill", HeightMode::Fit => "fit", HeightMode::Fixed => "fixed" }
}

#[component]
pub(super) fn Gear(
    cell: DeckCell,
    deck: Signal<Option<SavedDeck>>,
    widget_name: Option<String>,
    label: String,
    widgets: Widgets,
    editable: bool,
    can_add: bool,
    directions: [bool; 4],
    on_change: EventHandler<DeckChange>,
    retry_widgets: EventHandler<()>,
) -> Element {
    let mut draft = use_signal(|| Draft::new(&cell, widget_name.as_deref()));
    let mut open = use_signal(|| false);
    let mut invalid_size = use_signal(|| false);
    let id = format!("deck-gear-{}", cell.id);
    let popup = format!("{id}-popup");
    let heading = format!("{popup}-title");
    let for_open = cell.clone();
    let name_for_open = widget_name.clone();
    let for_submit = cell.clone();
    let name_for_submit = widget_name.clone();
    let popup_for_submit = popup.clone();
    let add_anchor = cell.id.clone();
    let move_anchor = cell.id.clone();
    let remove_id = cell.id.clone();

    let is_open = open();
    let form = draft.read();
    let saved = deck.read();
    let layout = saved.as_ref().map(|saved| &saved.layout);
    let automatic_name = if is_open { form.automatic_name(layout, &cell.id) } else { String::new() };
    let kind_changed = form.kind_changed(&cell, widget_name.as_deref(), &automatic_name);
    let dirty = is_open && (kind_changed || form.width() != Some(cell.width) || form.height() != Some(cell.height));
    let name_error = if is_open { form.name_error(layout, &cell.id) } else { None };
    let can_arrange = editable && !dirty;

    rsx! {
        button { class: "button button-small deck-gear", id, r#type: "button",
            aria_label: label, aria_controls: popup.clone(), "popovertarget": popup.clone(),
            Settings {} span { {Message::DeckOptions.text()} }
        }
        div { class: "deck-gear-popup", id: popup.clone(), popover: "auto", role: "group", aria_labelledby: heading.clone(),
            ontoggle: move |event| {
                let showing = popover_open(event);
                if showing {
                    draft.set(Draft::new(&for_open, name_for_open.as_deref()));
                    invalid_size.set(false);
                }
                open.set(showing);
            },
            div { class: "deck-gear-heading",
                strong { id: heading, {Message::DeckOptions.text()} }
                button { class: "button button-small", r#type: "button", autofocus: true,
                    "popovertarget": popup.clone(), "popovertargetaction": "hide",
                    X {} span { {Message::DeckClose.text()} }
                }
            }
            div { class: "deck-gear-scroll",
                if is_open {
                    form { class: "deck-gear-form", id: "{popup}-form", onsubmit: move |event| {
                        event.prevent_default();
                        let current = draft.peek();
                        let saved = deck.peek();
                        let layout = saved.as_ref().map(|saved| &saved.layout);
                        if !editable || current.name_error(layout, &for_submit.id).is_some() { return; }

                        let automatic = current.automatic_name(layout, &for_submit.id);
                        let changed = current.kind_changed(&for_submit, name_for_submit.as_deref(), &automatic);
                        let Some(edit) = current.edit(&for_submit, changed) else { invalid_size.set(true); return; };
                        if edit.has_changes() {
                            close_gear(popup_for_submit.clone());
                            on_change.call(DeckChange::Edit { id: for_submit.id.clone(), edit });
                        }
                    },
                        fieldset { class: "deck-gear-fields", disabled: !editable,
                            KindPicker { group: format!("{popup}-kind"), draft }
                            if form.is_widget() {
                                WidgetSettings {
                                    draft, widgets: widgets.clone(), automatic_name,
                                    name_error: name_error.map(Message::text), retry_widgets,
                                }
                            }
                            SizeFields { group: popup.clone(), draft, invalid_size }
                        }
                    }
                    DirectionButtons { label: Message::DeckInsert.text(), popup: popup.clone(), enabled: [can_arrange && can_add; 4], on_direction: move |direction| {
                        on_change.call(DeckChange::Insert { anchor: add_anchor.clone(), direction, id: uuid::Uuid::new_v4().to_string() });
                    } }
                    DirectionButtons { label: Message::DeckMove.text(), popup: popup.clone(), enabled: directions.map(|allowed| can_arrange && allowed), on_direction: move |direction| {
                        on_change.call(DeckChange::Move { id: move_anchor.clone(), direction });
                    } }
                    if dirty { p { class: "deck-settings-hint", {Message::DeckApplyBeforeArrange.text()} } }
                }
            }
            div { class: "deck-gear-actions",
                button { r#type: "button", class: "button button-small deck-settings-remove", disabled: !can_arrange,
                    "popovertarget": popup.clone(), "popovertargetaction": "hide",
                    onclick: move |_| on_change.call(DeckChange::Remove { id: remove_id.clone() }),
                    Trash {} span { {Message::DeckRemove.text()} }
                }
                button { r#type: "submit", form: "{popup}-form", class: "button button-primary",
                    disabled: !editable || !dirty || name_error.is_some(),
                    Check {} span { {Message::DeckApply.text()} }
                }
            }
        }
    }
}

#[component]
fn WidgetSettings(
    draft: Signal<Draft>,
    widgets: Widgets,
    automatic_name: String,
    name_error: Option<String>,
    retry_widgets: EventHandler<()>,
) -> Element {
    let mut draft = draft;
    let mut renaming = use_signal(|| false);
    let mut adding = use_signal(|| false);
    let form = draft.read();
    let name = form.widget_name.trim();
    let preview = if name.is_empty() { &automatic_name } else { name };
    let count = form.widget_ids.len();
    let full = count >= DeckLayout::MAX_WIDGETS;

    rsx! {
        section { class: "deck-widget-settings",
            div { class: "deck-widget-settings-heading",
                div {
                    span { {Message::DeckWidgetName.text()} }
                    strong { "{preview}" }
                }
                button { r#type: "button", class: "button button-small", aria_expanded: renaming().to_string(),
                    onclick: move |_| { renaming.set(true); }, disabled: renaming(),
                    Pencil {} span { {Message::DeckWidgetRename.text()} }
                }
            }
            if renaming() {
                div { class: "deck-widget-rename",
                    label { class: "deck-settings-field",
                        span { {Message::DeckWidgetName.text()} }
                        input {
                            r#type: "text", value: form.widget_name.as_str(), placeholder: automatic_name.as_str(),
                            aria_invalid: name_error.is_some().to_string(),
                            onmounted: focus_field, oninput: move |event| draft.write().widget_name = event.value(),
                        }
                    }
                    button { r#type: "button", class: "button button-small",
                        onclick: move |_| draft.write().widget_name.clear(),
                        {Message::DeckWidgetResetName.text()}
                    }
                }
                p { class: "deck-settings-hint", {Message::DeckWidgetNameHint.text()} }
            }
            if let Some(error) = name_error { p { role: "alert", class: "deck-settings-error", "{error}" } }
            if count == 0 {
                p { class: "deck-settings-hint", {Message::DeckWidgetEmpty.text()} }
            } else {
                ol { class: "deck-widget-edit-list", aria_label: Message::DeckWidgetOrder.text(),
                    for (index, id) in form.widget_ids.iter().enumerate() {
                        li { key: "{id}",
                            if let Some(item) = widgets.find(id) {
                                strong { "{item.label}" }
                            } else {
                                strong { "{id}" }
                                small { match widgets {
                                    Widgets::Loading => Message::DeckWidgetLoading.text(),
                                    Widgets::Failed => Message::DeckWidgetLoadError.text(),
                                    Widgets::Ready { .. } => Message::DeckWidgetDisabled.text(),
                                } }
                            }
                            div { class: "deck-widget-row-actions",
                                button { r#type: "button", class: "button button-small", disabled: index == 0,
                                    onclick: move |_| draft.write().widget_ids.swap(index - 1, index),
                                    ArrowUp {} span { {Message::DeckUp.text()} }
                                }
                                button { r#type: "button", class: "button button-small", disabled: index + 1 == count,
                                    onclick: move |_| draft.write().widget_ids.swap(index, index + 1),
                                    ArrowDown {} span { {Message::DeckDown.text()} }
                                }
                                button { r#type: "button", class: "button button-small deck-settings-remove",
                                    onclick: move |_| { draft.write().widget_ids.remove(index); },
                                    Trash {} span { {Message::DeckWidgetRemove.text()} }
                                }
                            }
                        }
                    }
                }
            }
            button { r#type: "button", class: "button button-small", aria_expanded: adding().to_string(),
                onclick: move |_| adding.toggle(),
                Plus {} span { {Message::DeckWidgetAdd.text()} }
            }
            if full { p { class: "deck-settings-hint", role: "status", {Message::DeckWidgetFull.text()} } }
            if adding() { WidgetPicker { draft, widgets, full, retry_widgets } }
        }
    }
}

#[component]
fn WidgetPicker(draft: Signal<Draft>, widgets: Widgets, full: bool, retry_widgets: EventHandler<()>) -> Element {
    let mut draft = draft;
    let query = use_signal(String::new);
    let normalized = query.read().trim().to_lowercase();
    let form = draft.read();

    rsx! {
        div { class: "deck-widget-picker",
            SettingsSearch { label: Message::DeckWidgetSearch.text(), query, focus: true }
            match &widgets {
                Widgets::Loading => rsx! { p { role: "status", {Message::DeckWidgetLoading.text()} } },
                Widgets::Failed => rsx! {
                    p { role: "status", {Message::DeckWidgetLoadError.text()} }
                    button { r#type: "button", class: "button button-small", onclick: move |_| retry_widgets.call(()),
                        RefreshCw {} span { {Message::DeckRetry.text()} }
                    }
                },
                Widgets::Ready { items } => {
                    let mut results = items.iter().filter(|item| matches_search(&normalized, &item.label, &item.id)).peekable();
                    if results.peek().is_none() {
                        let status = if items.is_empty() { Message::DeckWidgetNoCatalog } else { Message::DeckNoMatches };
                        rsx! { p { role: "status", {status.text()} } }
                    } else {
                        rsx! {
                            ul { class: "deck-widget-results",
                                for item in results {
                                    {
                                        let id = item.id.clone();
                                        let selected = form.widget_ids.contains(&id);
                                        let unavailable = selected || full;
                                        rsx! {
                                            li { key: "{item.id}",
                                                button {
                                                    r#type: "button", class: "button", aria_disabled: unavailable.to_string(),
                                                    onclick: move |_| {
                                                        let mut current = draft.write();
                                                        if current.widget_ids.len() < DeckLayout::MAX_WIDGETS && !current.widget_ids.contains(&id) {
                                                            current.widget_ids.push(id.clone());
                                                        }
                                                    },
                                                    if selected { Check {} } else { Plus {} }
                                                    span { "{item.label}" }
                                                    if selected { small { {Message::DeckWidgetAdded.text()} } }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn SizeFields(group: String, draft: Signal<Draft>, invalid_size: Signal<bool>) -> Element {
    let mut draft = draft;
    let mut invalid_size = invalid_size;
    let form = draft.read();
    let width_group = format!("{group}-width");
    let height_group = format!("{group}-height");
    rsx! {
        fieldset { class: "deck-mode-fieldset",
            legend { {Message::DeckWidth.text()} }
            div { class: "deck-mode-options",
                for (mode, label) in [
                    (WidthMode::Auto, Message::DeckWidthAuto),
                    (WidthMode::Fill, Message::DeckWidthFill),
                    (WidthMode::Fixed, Message::DeckFixed),
                ] {
                    {
                        let value = width_mode_value(mode);
                        rsx! {
                            label { key: "{value}", class: "deck-mode-option",
                                input {
                                    r#type: "radio", name: "{width_group}", value, checked: form.width_mode == mode,
                                    onchange: move |_| { draft.write().width_mode = mode; invalid_size.set(false); },
                                }
                                match mode {
                                    WidthMode::Auto => rsx! { Columns2 {} },
                                    WidthMode::Fill => rsx! { StretchHorizontal {} },
                                    WidthMode::Fixed => rsx! { Ruler {} },
                                }
                                span { {label.text()} }
                            }
                        }
                    }
                }
            }
            if form.width_mode == WidthMode::Fixed {
                label { class: "deck-settings-field",
                    span { {Message::DeckWidthPixels.text()} }
                    input {
                        r#type: "number", required: true, min: DeckLayout::WIDTH.start().to_string(), max: DeckLayout::WIDTH.end().to_string(),
                        value: form.width.as_str(),
                        oninput: move |event| { draft.write().width = event.value(); invalid_size.set(false); },
                    }
                }
            }
        }
        fieldset { class: "deck-mode-fieldset",
            legend { {Message::DeckHeight.text()} }
            div { class: "deck-mode-options",
                for (mode, label) in [
                    (HeightMode::Fill, Message::DeckHeightFill),
                    (HeightMode::Fit, Message::DeckHeightFit),
                    (HeightMode::Fixed, Message::DeckFixed),
                ] {
                    {
                        let value = height_mode_value(mode);
                        rsx! {
                            label { key: "{value}", class: "deck-mode-option",
                                input {
                                    r#type: "radio", name: "{height_group}", value, checked: form.height_mode == mode,
                                    onchange: move |_| { draft.write().height_mode = mode; invalid_size.set(false); },
                                }
                                match mode {
                                    HeightMode::Fill => rsx! { StretchVertical {} },
                                    HeightMode::Fit => rsx! { Minimize {} },
                                    HeightMode::Fixed => rsx! { Ruler {} },
                                }
                                span { {label.text()} }
                            }
                        }
                    }
                }
            }
            if form.height_mode == HeightMode::Fixed {
                label { class: "deck-settings-field",
                    span { {Message::DeckHeightPixels.text()} }
                    input {
                        r#type: "number", required: true, min: DeckLayout::HEIGHT.start().to_string(), max: DeckLayout::HEIGHT.end().to_string(),
                        value: form.height.as_str(),
                        oninput: move |event| { draft.write().height = event.value(); invalid_size.set(false); },
                    }
                }
            }
        }
        if invalid_size() { p { role: "alert", class: "deck-settings-error", {Message::DeckInvalidSize.text()} } }
    }
}

#[component]
fn DirectionButtons(label: String, popup: String, enabled: [bool; 4], on_direction: EventHandler<Direction>) -> Element {
    rsx! {
        fieldset { class: "deck-direction",
            legend { "{label}" }
            div {
                for (direction, enabled) in Direction::ALL.into_iter().zip(enabled) {
                    button { r#type: "button", class: "button button-small", disabled: !enabled,
                        "popovertarget": popup.clone(), "popovertargetaction": "hide",
                        onclick: move |_| on_direction.call(direction),
                        match direction {
                            Direction::Up => rsx! { ArrowUp {} },
                            Direction::Down => rsx! { ArrowDown {} },
                            Direction::Left => rsx! { ArrowLeft {} },
                            Direction::Right => rsx! { ArrowRight {} },
                        }
                        span { {direction.label()} }
                    }
                }
            }
        }
    }
}

fn close_gear(id: String) {
    let eval = document::eval(
        "const panel = document.getElementById(await dioxus.recv()); if (panel?.matches(':popover-open')) panel.hidePopover();",
    );
    let _ = eval.send(id);
}
