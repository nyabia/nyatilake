use super::{
    cell, kind_icon, kind_key, kind_label, CellEdit, DeckChange, Direction, WidgetEdit,
    WidgetPresentation, Widgets,
};
use crate::{
    models::deck::{DeckCell, DeckHeight, DeckKind, DeckLayout, DeckWidth},
    ui::{i18n::Message, shared::popover_open},
};
use dioxus::prelude::*;
use lucide_dioxus::{
    ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Check, ChevronsDownUp, Columns2, MoveHorizontal,
    MoveVertical, Plus, RefreshCw, Ruler, Settings, Trash, X,
};
use std::collections::BTreeMap;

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

#[derive(Clone, Copy, PartialEq)]
pub(super) struct WidgetDrafts {
    drafts: Signal<BTreeMap<String, WidgetDraft>>,
    pub(super) new_id: Signal<Option<String>>,
}

impl WidgetDrafts {
    pub(super) fn use_drafts() -> Self {
        Self {
            drafts: use_signal(BTreeMap::new),
            new_id: use_signal(|| None),
        }
    }

    pub(super) fn contains(self, id: &str) -> bool {
        self.drafts.read().contains_key(id)
    }

    pub(super) fn start(mut self) {
        if self.new_id.peek().is_none() {
            let id = uuid::Uuid::new_v4().to_string();
            self.open(id.clone(), String::new(), Vec::new(), true, true);
            self.new_id.set(Some(id));
        }
    }

    pub(super) fn open(
        mut self,
        id: String,
        name: String,
        ids: Vec<String>,
        focus_name: bool,
        creating: bool,
    ) {
        self.drafts
            .write()
            .entry(id)
            .or_insert_with(|| WidgetDraft {
                original_name: name.clone(),
                original_ids: ids.clone(),
                name,
                ids,
                focus_name,
                creating,
            });
    }

    pub(super) fn remove(mut self, id: &str) {
        self.drafts.write().remove(id);
        if self.new_id.peek().as_deref() == Some(id) {
            self.new_id.set(None);
        }
    }

    pub(super) fn rebase(mut self, layout: &DeckLayout) {
        if self.drafts.peek().is_empty() {
            return;
        }
        let names = layout.widget_names(&Message::DeckWidget.text());
        for (id, draft) in self
            .drafts
            .write()
            .iter_mut()
            .filter(|(_, draft)| !draft.creating)
        {
            let Some(DeckKind::Widgets { widgets, .. }) = cell(layout, id).map(|cell| &cell.kind)
            else {
                continue;
            };
            draft.rebase(&names[id], widgets);
        }
    }

    fn modify(mut self, id: &str, update: impl FnOnce(&mut WidgetDraft)) {
        if let Some(draft) = self.drafts.write().get_mut(id) {
            update(draft);
        }
    }
}

struct WidgetDraft {
    name: String,
    original_name: String,
    ids: Vec<String>,
    original_ids: Vec<String>,
    focus_name: bool,
    creating: bool,
}

impl WidgetDraft {
    fn rebase(&mut self, name: &str, widgets: &[String]) {
        if self.original_name != name {
            if !self.name_changed() {
                name.clone_into(&mut self.name);
            }
            name.clone_into(&mut self.original_name);
        }
        if self.original_ids.as_slice() != widgets {
            if self.ids == self.original_ids {
                widgets.clone_into(&mut self.ids);
            }
            widgets.clone_into(&mut self.original_ids);
        }
    }

    fn name_changed(&self) -> bool {
        self.name.trim() != self.original_name
    }

    fn rename_pending(&self, automatic_name: &str) -> bool {
        self.name_changed()
            && (!self.name.trim().is_empty() || automatic_name != self.original_name)
    }

    fn dirty(&self, automatic_name: &str) -> bool {
        self.rename_pending(automatic_name) || self.ids != self.original_ids
    }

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

    fn edit(&self, automatic_name: &str) -> WidgetEdit {
        let name = self.name.trim();
        let name = || (!name.is_empty()).then(|| name.to_owned());
        if self.creating {
            WidgetEdit::Append {
                name: name(),
                widgets: self.ids.clone(),
            }
        } else {
            WidgetEdit::Update {
                name: self.rename_pending(automatic_name).then(name),
                widgets: (self.ids != self.original_ids).then(|| self.ids.clone()),
            }
        }
    }
}

#[cfg(test)]
mod widget_tests {
    use super::*;

    #[test]
    fn a_retained_name_edit_rebases_the_untouched_widget_list() {
        let mut draft = WidgetDraft {
            original_name: "기존 이름".into(),
            name: "  내 이름  ".into(),
            original_ids: vec!["old:widget".into()],
            ids: vec!["old:widget".into()],
            focus_name: true,
            creating: false,
        };
        draft.rebase("다른 이름", &["new:widget".into()]);

        assert!(draft.dirty(""));
        assert_eq!(draft.ids, ["new:widget"]);
        assert!(matches!(
            draft.edit(""),
            WidgetEdit::Update { name: Some(Some(name)), widgets: None } if name == "내 이름"
        ));
    }

    #[test]
    fn reset_only_emits_a_change_if_the_automatic_name_differs() {
        let draft = WidgetDraft {
            original_name: "위젯 2".into(),
            name: String::new(),
            original_ids: Vec::new(),
            ids: Vec::new(),
            focus_name: true,
            creating: false,
        };
        assert!(!draft.dirty("위젯 2"));
        assert!(draft.dirty("위젯"));
        assert!(matches!(
            draft.edit("위젯"),
            WidgetEdit::Update {
                name: Some(None),
                widgets: None
            }
        ));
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

pub(super) fn focus_field(event: MountedEvent) {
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

#[derive(Clone, Copy)]
enum WidgetAction {
    Up(usize),
    Down(usize),
    Remove(usize),
}

#[component]
pub(super) fn WidgetEditor(
    id: String,
    body_class: &'static str,
    widgets: Widgets,
    retry_widgets: Callback<()>,
    children: Element,
) -> Element {
    let super::DeckSession { sync, change, .. } = use_context::<super::DeckSession>();
    let drafts = sync.widget_drafts;
    let mut confirming = use_signal(|| false);
    let mut cancel = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let restore_cancel = move |_| {
        confirming.set(false);
        if let Some(button) = cancel.peek().clone() {
            spawn(async move {
                let _ = button.set_focus(true).await;
            });
        }
    };
    let set_name = use_callback({
        let id = id.clone();
        move |name| drafts.modify(&id, |draft| draft.name = name)
    });
    let reorder = use_callback({
        let id = id.clone();
        move |action| {
            drafts.modify(&id, |draft| match action {
                WidgetAction::Up(index) => draft.ids.swap(index - 1, index),
                WidgetAction::Down(index) => draft.ids.swap(index, index + 1),
                WidgetAction::Remove(index) => {
                    draft.ids.remove(index);
                }
            })
        }
    });
    let add = use_callback({
        let id = id.clone();
        move |widget: String| {
            drafts.modify(&id, |draft| {
                if draft.ids.len() < DeckLayout::MAX_WIDGETS && !draft.ids.contains(&widget) {
                    draft.ids.push(widget);
                }
            })
        }
    });

    let state = drafts.drafts.read();
    let Some(form) = state.get(&id) else {
        return VNode::empty();
    };
    let saved = sync.saved.read();
    let layout = saved.as_ref().map(|saved| &saved.layout);
    let name_error = form.name_error(layout, &id);
    let automatic_name = form.automatic_name(layout, &id);
    let dirty = form.dirty(&automatic_name);
    let creating = form.creating;
    let focus_name = form.focus_name;
    let editable = sync.editable();
    let discardable = sync.widget_discardable();
    let full_layout = creating
        && layout.is_some_and(|layout| super::cells(layout).count() >= DeckLayout::MAX_CELLS);
    let apply =
        editable && !confirming() && !full_layout && (dirty || creating) && name_error.is_none();
    let form_id = format!("deck-widget-form-{id}");
    let confirmation_id = format!("{form_id}-discard");
    let submit_id = id.clone();
    let submit_automatic_name = automatic_name.clone();
    let cancel_id = id.clone();
    rsx! {
        header { class: "deck-cell-heading deck-widget-edit-heading",
            button { class: "button button-small deck-widget-cancel", r#type: "button",
                disabled: !discardable,
                aria_expanded: confirming(),
                aria_controls: confirming().then_some(confirmation_id.as_str()),
                onmounted: move |event| {
                    if !focus_name { focus_field(event.clone()); }
                    cancel.set(Some(event.data()));
                },
                onclick: move |_| {
                    if dirty {
                        confirming.set(true);
                    } else {
                        sync.discard_widget(&cancel_id);
                    }
                },
                X {} span { {Message::DeckClose.text()} }
            }
            button { class: "button button-primary deck-widget-apply", r#type: "submit",
                form: form_id.clone(), disabled: !apply,
                Check {} span { {Message::DeckApply.text()} }
            }
        }
        div { class: body_class,
            {children}
            form { id: form_id, class: "deck-widget-editor", "data-widget-editing": "",
                aria_label: Message::DeckWidgetOptions.text(),
                onsubmit: move |event| {
                    event.prevent_default();
                    if !apply { return; }
                    let state = drafts.drafts.peek();
                    if let Some(form) = state.get(&submit_id) {
                        change.call(DeckChange::Widgets {
                            id: submit_id.clone(), edit: form.edit(&submit_automatic_name),
                        });
                    }
                },
                if confirming() {
                    div { class: "deck-widget-discard", role: "group", id: &confirmation_id, aria_label: Message::DeckWidgetDiscardPrompt.text(),
                        p { {Message::DeckWidgetDiscardPrompt.text()} }
                        div { class: "deck-widget-discard-actions",
                            button { class: "button button-small", r#type: "button", onmounted: focus_field, onclick: restore_cancel,
                                {Message::DeckWidgetContinueEditing.text()}
                            }
                            button { class: "button button-small deck-settings-remove deck-widget-discard-confirm",
                                r#type: "button", disabled: !discardable, onclick: move |_| sync.discard_widget(&id),
                                {Message::DeckWidgetDiscard.text()}
                            }
                        }
                    }
                }
                fieldset { class: "deck-widget-edit-fields", disabled: !editable || confirming(),
                    div { class: "deck-widget-name-fields",
                        label { class: "deck-settings-field",
                            span { {Message::DeckWidgetName.text()} }
                            input {
                                r#type: "text", value: form.name.as_str(), placeholder: automatic_name.as_str(),
                                aria_invalid: name_error.is_some(),
                                onmounted: move |event| { if focus_name { focus_field(event); } },
                                oninput: move |event| set_name.call(event.value()),
                            }
                        }
                        button { r#type: "button", class: "button button-small", disabled: form.name.is_empty(),
                            onclick: move |_| set_name.call(String::new()),
                            {Message::DeckWidgetResetName.text()}
                        }
                    }
                    p { class: "deck-settings-hint", {Message::DeckWidgetNameHint.text()} }
                    if let Some(error) = name_error {
                        p { role: "alert", class: "deck-settings-error", {error.text()} }
                    }
                    if full_layout {
                        p { role: "alert", class: "deck-settings-error", {Message::DeckWidgetColumnsFull.text()} }
                    }
                    WidgetSettings { ids: form.ids.clone(), widgets, reorder, add, retry_widgets }
                }
            }
        }
    }
}

#[component]
fn WidgetSettings(
    ids: Vec<String>,
    widgets: Widgets,
    reorder: Callback<WidgetAction>,
    add: Callback<String>,
    retry_widgets: Callback<()>,
) -> Element {
    let mut adding = use_signal(|| false);
    let count = ids.len();
    let full = count >= DeckLayout::MAX_WIDGETS;

    rsx! {
        div { class: "deck-widget-settings",
            if count == 0 {
                p { class: "deck-settings-hint", {Message::DeckWidgetEmpty.text()} }
            } else {
                ol { class: "deck-widget-edit-list", aria_label: Message::DeckWidgetOrder.text(),
                    for (index, id) in ids.iter().enumerate() {
                        {
                            let label = widgets.find(id).map_or(id.as_str(), |widget| widget.label.as_str());
                            rsx! {
                                li { class: "deck-widget-edit-item", key: "{id}",
                                    header { class: "deck-widget-edit-header",
                                        strong { "{label}" }
                                        div { class: "deck-widget-row-actions",
                                            button { r#type: "button", class: "button button-small", disabled: index == 0,
                                                onclick: move |_| reorder.call(WidgetAction::Up(index)),
                                                ArrowUp {} span { {Message::DeckUp.text()} }
                                            }
                                            button { r#type: "button", class: "button button-small", disabled: index + 1 == count,
                                                onclick: move |_| reorder.call(WidgetAction::Down(index)),
                                                ArrowDown {} span { {Message::DeckDown.text()} }
                                            }
                                            button { r#type: "button", class: "button button-small deck-settings-remove",
                                                onclick: move |_| reorder.call(WidgetAction::Remove(index)),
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
            button { r#type: "button", class: "button button-small deck-widget-add", aria_expanded: adding(),
                onclick: move |_| adding.toggle(),
                Plus {} span { {Message::DeckWidgetAdd.text()} }
            }
            if full { p { class: "deck-settings-hint", role: "status", {Message::DeckWidgetFull.text()} } }
            if adding() { WidgetPicker { ids, widgets, full, add, retry_widgets } }
        }
    }
}

#[component]
fn WidgetPicker(
    ids: Vec<String>,
    widgets: Widgets,
    full: bool,
    add: Callback<String>,
    retry_widgets: Callback<()>,
) -> Element {
    let query = use_signal(String::new);
    let normalized = query.read().trim().to_lowercase();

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
                                        let selected = ids.contains(&id);
                                        let unavailable = selected || full;
                                        rsx! {
                                            li { key: "{item.id}",
                                                button {
                                                    r#type: "button", class: "button", aria_disabled: unavailable.to_string(),
                                                    onclick: move |_| add.call(id.clone()),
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
