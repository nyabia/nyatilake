use super::{
    kind_icon, kind_key, kind_label, CellEdit, DeckChange, Direction, WidgetPresentation, Widgets,
};
use crate::{
    models::deck::{DeckCell, DeckHeight, DeckKind, DeckLayout, DeckWidth, SavedDeck},
    ui::{i18n::Message, shared::popover_open},
};
use dioxus::prelude::*;
use lucide_dioxus::{
    ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Check, ChevronsDownUp, Columns2, MoveHorizontal,
    MoveVertical, Pencil, Plus, RefreshCw, Ruler, Settings, Trash, X,
};

#[derive(Clone, PartialEq)]
struct Draft {
    kind: DeckKind,
    width_mode: WidthMode,
    width: String,
    height_mode: HeightMode,
    height: String,
}

#[derive(Clone, Copy, PartialEq)]
enum WidthMode {
    Auto,
    Fill,
    Fixed,
}

#[derive(Clone, Copy, PartialEq)]
enum HeightMode {
    Fill,
    Fit,
    Fixed,
}

impl Draft {
    fn new(cell: &DeckCell) -> Self {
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
        let kind = match &cell.kind {
            DeckKind::Widgets { .. } => widget_kind(),
            kind => kind.clone(),
        };
        Self {
            kind,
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

    fn kind_changed(&self, cell: &DeckCell) -> bool {
        kind_key(&self.kind) != kind_key(&cell.kind)
    }

    fn edit(&self, cell: &DeckCell) -> Option<CellEdit> {
        let width = self.width()?;
        let height = self.height()?;
        let kind = self.kind_changed(cell).then(|| self.kind.clone());
        Some(CellEdit {
            kind,
            width: (width != cell.width).then_some(width),
            height: (height != cell.height).then_some(height),
        })
    }
}

struct WidgetDraft {
    name: String,
    ids: Vec<String>,
}

impl WidgetDraft {
    fn name_error(&self, layout: Option<&DeckLayout>, id: &str) -> Option<Message> {
        let name = self.name.trim();
        if name.is_empty() {
            return None;
        }
        if name.chars().count() > DeckLayout::MAX_WIDGET_NAME || name.contains('\0') {
            return Some(Message::DeckWidgetInvalidName);
        }
        if layout.is_some_and(|layout| layout.widget_name_taken(name, id)) {
            return Some(Message::DeckWidgetNameTaken);
        }
        None
    }

    fn automatic_name(&self, layout: Option<&DeckLayout>, id: &str) -> String {
        if !self.name.trim().is_empty() {
            return String::new();
        }
        let base = Message::DeckWidget.text();
        if let Some(layout) = layout {
            layout.next_widget_name(&base, id)
        } else {
            base
        }
    }

    fn display_name<'a>(&'a self, automatic: &'a str) -> &'a str {
        let name = self.name.trim();
        if name.is_empty() {
            automatic
        } else {
            name
        }
    }

    fn kind(&self) -> DeckKind {
        let name = self.name.trim();
        DeckKind::Widgets {
            name: (!name.is_empty()).then(|| name.to_owned()),
            widgets: self.ids.clone(),
        }
    }
}

fn pixel_value(text: &str, range: std::ops::RangeInclusive<u16>) -> Option<u16> {
    let value = text.parse().ok()?;
    range.contains(&value).then_some(value)
}

fn widget_kind() -> DeckKind {
    DeckKind::Widgets {
        name: None,
        widgets: Vec::new(),
    }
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
        DeckKind::Empty,
        DeckKind::Home,
        DeckKind::Local,
        DeckKind::Social,
        DeckKind::Global,
        DeckKind::Notifications,
        widget_kind(),
    ];
    let mut matches = choices
        .into_iter()
        .filter_map(|kind| {
            let value = kind_key(&kind);
            let label = kind_label(&kind);
            matches_search(&normalized, &label, value).then_some((kind, value, label))
        })
        .peekable();
    let empty = matches.peek().is_none();

    rsx! {
        fieldset { class: "deck-kind-picker",
            legend { {Message::DeckKind.text()} }
            SettingsSearch { label: Message::DeckKindSearch.text(), query }
            div { class: "deck-kind-options",
                for (kind, value, label) in matches {
                    label { class: "deck-mode-option", key: "{value}",
                        span { class: "deck-kind-icon", aria_hidden: "true", {kind_icon(&kind)} }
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
    match mode {
        WidthMode::Auto => "auto",
        WidthMode::Fill => "fill",
        WidthMode::Fixed => "fixed",
    }
}

fn height_mode_value(mode: HeightMode) -> &'static str {
    match mode {
        HeightMode::Fill => "fill",
        HeightMode::Fit => "fit",
        HeightMode::Fixed => "fixed",
    }
}

#[component]
pub(super) fn Gear(
    cell: DeckCell,
    label: String,
    editable: bool,
    can_add: bool,
    directions: [bool; 4],
    on_change: EventHandler<DeckChange>,
) -> Element {
    let mut draft = use_signal(|| Draft::new(&cell));
    let mut open = use_signal(|| false);
    let mut invalid_size = use_signal(|| false);
    let mut positioner = use_signal(|| None::<document::Eval>);
    use_drop(move || {
        if let Some(eval) = *positioner.peek() {
            let _ = eval.send(());
        }
    });

    let id = format!("deck-gear-{}", cell.id);
    let popup = format!("{id}-popup");
    let heading = format!("{popup}-title");
    let for_open = cell.clone();
    let for_submit = cell.clone();
    let popup_for_submit = popup.clone();
    let add_anchor = cell.id.clone();
    let move_anchor = cell.id.clone();
    let remove_id = cell.id.clone();

    let is_open = open();
    let form = draft.read();
    let dirty = is_open
        && (form.kind_changed(&cell)
            || form.width() != Some(cell.width)
            || form.height() != Some(cell.height));
    let can_arrange = editable && !dirty;

    rsx! {
        button { class: "icon-button deck-gear", id, r#type: "button",
            aria_label: &label, title: &label, aria_controls: &popup, aria_expanded: is_open,
            "popovertarget": &popup, Settings {}
        }
        div { class: "deck-gear-popup", id: popup.clone(), popover: "auto", role: "group", aria_labelledby: heading.clone(),
            onmounted: {
                let popup = popup.clone();
                move |_| positioner.set(Some(mount_gear_positioner(&popup)))
            },
            ontoggle: move |event| {
                let showing = popover_open(event);
                if showing {
                    draft.set(Draft::new(&for_open));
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
                        if !editable { return; }
                        let Some(edit) = current.edit(&for_submit) else { invalid_size.set(true); return; };
                        if edit.has_changes() {
                            close_gear(popup_for_submit.clone());
                            on_change.call(DeckChange::Edit { id: for_submit.id.clone(), edit });
                        }
                    },
                        fieldset { class: "deck-gear-fields", disabled: !editable,
                            KindPicker { group: format!("{popup}-kind"), draft }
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
                    disabled: !editable || !dirty,
                    Check {} span { {Message::DeckApply.text()} }
                }
            }
        }
    }
}

#[component]
pub(super) fn WidgetEditor(
    id: String,
    saved_name: String,
    ids: Vec<String>,
    deck: Signal<Option<SavedDeck>>,
    widgets: Widgets,
    editable: bool,
    on_change: EventHandler<DeckChange>,
    on_finish: EventHandler<()>,
    retry_widgets: EventHandler<()>,
) -> Element {
    let draft = use_signal(|| WidgetDraft {
        name: saved_name.clone(),
        ids: ids.clone(),
    });
    let mut submitted = use_signal(|| false);
    let form = draft.read();
    let saved = deck.read();
    let layout = saved.as_ref().map(|saved| &saved.layout);
    let name_error = form.name_error(layout, &id);
    let automatic_name = form.automatic_name(layout, &id);
    let dirty = form.display_name(&automatic_name) != saved_name || form.ids != ids;

    use_effect(use_reactive(
        (&editable, &dirty),
        move |(editable, dirty)| {
            if editable && *submitted.peek() {
                submitted.set(false);
                if !dirty {
                    on_finish.call(());
                }
            }
        },
    ));

    rsx! {
        form { class: "deck-widget-editor", aria_label: Message::DeckWidgetOptions.text(),
            onsubmit: move |event| {
                event.prevent_default();
                let form = draft.peek();
                let saved = deck.peek();
                let layout = saved.as_ref().map(|saved| &saved.layout);
                if !editable || !dirty || form.name_error(layout, &id).is_some() { return; }

                submitted.set(true);
                let edit = CellEdit { kind: Some(form.kind()), width: None, height: None };
                on_change.call(DeckChange::Edit { id: id.clone(), edit });
            },
            fieldset { class: "deck-widget-edit-fields", disabled: !editable,
                WidgetSettings { draft, widgets, automatic_name, name_error: name_error.map(Message::text), retry_widgets }
            }
            div { class: "deck-widget-edit-actions",
                button { class: "button button-small", r#type: "button", onclick: move |_| on_finish.call(()),
                    X {} span { {Message::DeckClose.text()} }
                }
                button { class: "button button-primary", r#type: "submit", disabled: !editable || !dirty || name_error.is_some(),
                    Check {} span { {Message::DeckApply.text()} }
                }
            }
        }
    }
}

#[component]
fn WidgetSettings(
    draft: Signal<WidgetDraft>,
    widgets: Widgets,
    automatic_name: String,
    name_error: Option<String>,
    retry_widgets: EventHandler<()>,
) -> Element {
    let mut draft = draft;
    let mut renaming = use_signal(|| false);
    let mut adding = use_signal(|| false);
    let form = draft.read();
    let preview = form.display_name(&automatic_name);
    let count = form.ids.len();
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
                            r#type: "text", value: form.name.as_str(), placeholder: automatic_name.as_str(),
                            aria_invalid: name_error.is_some().to_string(),
                            onmounted: focus_field, oninput: move |event| draft.write().name = event.value(),
                        }
                    }
                    button { r#type: "button", class: "button button-small",
                        onclick: move |_| draft.write().name.clear(),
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
                    for (index, id) in form.ids.iter().enumerate() {
                        {
                            let label = widgets.find(id).map_or(id.as_str(), |widget| widget.label.as_str());
                            rsx! {
                                li { class: "deck-widget-edit-item", key: "{id}",
                                    header { class: "deck-widget-edit-header",
                                        strong { "{label}" }
                                        div { class: "deck-widget-row-actions",
                                            button { r#type: "button", class: "button button-small", disabled: index == 0,
                                                onclick: move |_| draft.write().ids.swap(index - 1, index),
                                                ArrowUp {} span { {Message::DeckUp.text()} }
                                            }
                                            button { r#type: "button", class: "button button-small", disabled: index + 1 == count,
                                                onclick: move |_| draft.write().ids.swap(index, index + 1),
                                                ArrowDown {} span { {Message::DeckDown.text()} }
                                            }
                                            button { r#type: "button", class: "button button-small deck-settings-remove",
                                                onclick: move |_| { draft.write().ids.remove(index); },
                                                Trash {} span { {Message::DeckWidgetRemove.text()} }
                                            }
                                        }
                                    }
                                    div { class: "deck-widget-edit-preview",
                                        WidgetPresentation {
                                            id: id.clone(), widgets: widgets.clone(), missing: Message::DeckWidgetDisabled,
                                        }
                                    }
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
fn WidgetPicker(
    draft: Signal<WidgetDraft>,
    widgets: Widgets,
    full: bool,
    retry_widgets: EventHandler<()>,
) -> Element {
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
                                        let selected = form.ids.contains(&id);
                                        let unavailable = selected || full;
                                        rsx! {
                                            li { key: "{item.id}",
                                                button {
                                                    r#type: "button", class: "button", aria_disabled: unavailable.to_string(),
                                                    onclick: move |_| {
                                                        let mut current = draft.write();
                                                        if current.ids.len() < DeckLayout::MAX_WIDGETS && !current.ids.contains(&id) {
                                                            current.ids.push(id.clone());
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
                    (WidthMode::Fixed, Message::DeckWidthFixed),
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
                                    WidthMode::Fill => rsx! { MoveHorizontal {} },
                                    WidthMode::Fixed => rsx! { Ruler { class: "deck-ruler-width" } },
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
                    (HeightMode::Fixed, Message::DeckHeightFixed),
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
                                    HeightMode::Fill => rsx! { MoveVertical {} },
                                    HeightMode::Fit => rsx! { ChevronsDownUp {} },
                                    HeightMode::Fixed => rsx! { Ruler { class: "deck-ruler-height" } },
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
fn DirectionButtons(
    label: String,
    popup: String,
    enabled: [bool; 4],
    on_direction: EventHandler<Direction>,
) -> Element {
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

fn mount_gear_positioner(id: &str) -> document::Eval {
    // Anchor positioning translates on scroll; recompute the viewport limits as the deck moves.
    let eval = document::eval(
        r#"
        const panel = document.getElementById(await dioxus.recv());
        const trigger = panel?.previousElementSibling;
        if (!trigger) return;
        const viewport = window.visualViewport;
        const root = document.documentElement;
        let stopWatching;

        function place() {
            const rect = trigger.getBoundingClientRect();
            const x = viewport?.offsetLeft ?? 0, y = viewport?.offsetTop ?? 0;
            const width = viewport?.width ?? root.clientWidth, height = viewport?.height ?? root.clientHeight;
            const right = x + width, bottom = y + height;
            if (rect.right <= x || rect.left >= right || rect.bottom <= y || rect.top >= bottom) {
                if (panel.matches(':popover-open')) panel.hidePopover();
                return;
            }

            const margin = 8, gap = 6;
            const above = rect.top - y - margin - gap, below = bottom - rect.bottom - margin - gap;
            const rem = parseFloat(getComputedStyle(root).fontSize);
            const useAbove = below < 15 * rem && above > below;
            const room = useAbove ? above : below;
            const fullHeight = room < 3 * rem;
            const edge = fullHeight ? y + margin : useAbove ? rect.top - gap : rect.bottom + gap;

            panel.toggleAttribute('data-deck-gear-above', useAbove && !fullHeight);
            panel.style.setProperty('--deck-gear-view-left', `${x + margin}px`);
            panel.style.setProperty('--deck-gear-anchor-right', `${rect.right}px`);
            panel.style.setProperty('--deck-gear-room-x', `${Math.max(0, width - 2 * margin)}px`);
            panel.style.setProperty('--deck-gear-edge-y', `${edge}px`);
            panel.style.setProperty('--deck-gear-room-y', `${Math.max(0, fullHeight ? height - 2 * margin : room)}px`);
        }

        function watch() {
            let frame = 0;
            const schedule = () => {
                if (!frame) frame = requestAnimationFrame(() => { frame = 0; place(); });
            };
            const listeners = new AbortController();
            const options = { signal: listeners.signal, passive: true };
            window.addEventListener('scroll', schedule, { ...options, capture: true });
            window.addEventListener('resize', schedule, options);
            viewport?.addEventListener('scroll', schedule, options);
            viewport?.addEventListener('resize', schedule, options);

            const resize = new ResizeObserver(schedule);
            const cell = trigger.closest('.deck-cell');
            for (const box of [trigger, cell, cell.parentElement, cell.parentElement.parentElement]) resize.observe(box);
            const visibility = new IntersectionObserver(([entry]) => {
                if (!entry.isIntersecting && panel.matches(':popover-open')) panel.hidePopover();
            });
            visibility.observe(trigger);

            stopWatching = () => {
                listeners.abort();
                resize.disconnect();
                visibility.disconnect();
                cancelAnimationFrame(frame);
            };
            place();
        }

        function beforeToggle(event) {
            stopWatching?.();
            stopWatching = undefined;
            if (event.newState === 'open') watch();
        }
        panel.addEventListener('beforetoggle', beforeToggle);
        if (panel.matches(':popover-open')) watch();
        try { await dioxus.recv(); }
        finally {
            panel.removeEventListener('beforetoggle', beforeToggle);
            stopWatching?.();
        }
    "#,
    );
    let _ = eval.send(id);
    eval
}

fn close_gear(id: String) {
    let eval = document::eval(
        "const panel = document.getElementById(await dioxus.recv()); if (panel?.matches(':popover-open')) panel.hidePopover();",
    );
    let _ = eval.send(id);
}
