use super::{CellEdit, DeckChange, Direction, Widgets, kind_key, kind_label};
use crate::{
    models::{DeckCell, DeckHeight, DeckKind, DeckLayout, DeckWidth},
    ui::{i18n::Message, shared::popover_open},
};
use dioxus::prelude::*;
use lucide_dioxus::{
    ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Check, Columns2, Minimize, RefreshCw, Ruler,
    Settings, StretchHorizontal, StretchVertical, Trash, X,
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
enum WidthMode { Auto, Fill, Fixed }

#[derive(Clone, Copy, PartialEq)]
enum HeightMode { Fill, Fit, Fixed }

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
        Self {
            kind: cell.kind.clone(),
            width_mode,
            width: width.to_string(),
            height_mode,
            height: height.to_string(),
        }
    }

    fn edit(&self, cell: &DeckCell) -> Option<CellEdit> {
        let width = match self.width_mode {
            WidthMode::Auto => DeckWidth::Auto,
            WidthMode::Fill => DeckWidth::Fill,
            WidthMode::Fixed => DeckWidth::Pixels(pixel_value(&self.width, DeckLayout::WIDTH)?),
        };
        let height = match self.height_mode {
            HeightMode::Fill => DeckHeight::Fill,
            HeightMode::Fit => DeckHeight::Fit,
            HeightMode::Fixed => DeckHeight::Pixels(pixel_value(&self.height, DeckLayout::HEIGHT)?),
        };
        Some(CellEdit {
            kind: (self.kind != cell.kind).then(|| self.kind.clone()),
            width: (width != cell.width).then_some(width),
            height: (height != cell.height).then_some(height),
        })
    }
}

fn pixel_value(text: &str, range: std::ops::RangeInclusive<u16>) -> Option<u16> {
    let value = text.parse().ok()?;
    range.contains(&value).then_some(value)
}

fn kind_from_key(key: &str) -> Option<DeckKind> {
    Some(match key {
        "empty" => DeckKind::Empty,
        "home" => DeckKind::Home,
        "local" => DeckKind::Local,
        "social" => DeckKind::Social,
        "notifications" => DeckKind::Notifications,
        other => DeckKind::Widget(other.strip_prefix("widget:")?.to_owned()),
    })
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
    label: String,
    widgets: Widgets,
    editable: bool,
    can_add: bool,
    directions: [bool; 4],
    on_change: EventHandler<DeckChange>,
    retry_widgets: EventHandler<()>,
) -> Element {
    let mut draft = use_signal(|| Draft::new(&cell));
    let mut invalid = use_signal(|| false);
    let id = format!("deck-gear-{}", cell.id);
    let popup = format!("{id}-popup");
    let heading = format!("{popup}-title");
    let width_group = format!("{popup}-width");
    let height_group = format!("{popup}-height");
    let for_open = cell.clone();
    let for_submit = cell.clone();
    let popup_for_submit = popup.clone();
    let add_anchor = cell.id.clone();
    let move_anchor = cell.id.clone();
    let remove_id = cell.id.clone();
    let form = draft.read();
    let kind = kind_key(&form.kind);
    let unknown = matches!(&form.kind, DeckKind::Widget(key) if widgets.find(key).is_none());
    let can_apply = form.edit(&cell).is_none_or(|edit| edit.has_changes());

    rsx! {
        button { class: "icon-button deck-gear", id, r#type: "button", title: Message::DeckOptions.text(),
            aria_label: label, aria_controls: popup.clone(), "popovertarget": popup.clone(), Settings {}
        }
        div { class: "note-action-popover deck-gear-popup", id: popup.clone(), popover: "auto", role: "group", aria_labelledby: heading.clone(),
            ontoggle: move |event| {
                if popover_open(event) { draft.set(Draft::new(&for_open)); invalid.set(false); }
            },
            div { class: "deck-gear-heading",
                strong { id: heading, {Message::DeckOptions.text()} }
                button { class: "icon-button", r#type: "button", title: Message::DeckClose.text(), aria_label: Message::DeckClose.text(),
                    "popovertarget": popup.clone(), "popovertargetaction": "hide", X {}
                }
            }
            form { class: "deck-gear-form", id: "{popup}-form", onsubmit: move |event| {
                event.prevent_default();
                let Some(edit) = draft.peek().edit(&for_submit) else { invalid.set(true); return; };
                if editable && edit.has_changes() {
                    close_gear(popup_for_submit.clone());
                    on_change.call(DeckChange::Edit { id: for_submit.id.clone(), edit });
                }
            },
                fieldset { disabled: !editable,
                    label { {Message::DeckKind.text()}
                        select { value: "{kind}", onchange: move |event| {
                            if let Some(kind) = kind_from_key(&event.value()) { draft.write().kind = kind; }
                        },
                            for choice in [DeckKind::Empty, DeckKind::Home, DeckKind::Local, DeckKind::Social, DeckKind::Notifications] {
                                {
                                    let value = kind_key(&choice);
                                    let label = kind_label(&choice, &widgets);
                                    rsx! { option { value: "{value}", selected: form.kind == choice, "{label}" } }
                                }
                            }
                            if unknown {
                                option { value: "{kind}", selected: true, {Message::DeckWidget.text()} }
                            }
                            if let Widgets::Ready { items, .. } = &widgets {
                                for widget in items.iter() {
                                    option { key: "{widget.id}", value: "widget:{widget.id}", selected: matches!(&form.kind, DeckKind::Widget(id) if id == &widget.id), "{widget.label}" }
                                }
                            }
                        }
                    }
                    if matches!(widgets, Widgets::Failed) {
                        div { role: "status", {Message::DeckWidgetLoadError.text()} }
                        button { r#type: "button", class: "icon-button", title: Message::DeckRetry.text(), aria_label: Message::DeckRetry.text(),
                            onclick: move |_| retry_widgets.call(()),
                            RefreshCw {}
                        }
                    }
                    div { class: "deck-mode-fieldset", role: "group", aria_labelledby: "{width_group}",
                        span { id: "{width_group}", class: "deck-mode-legend", {Message::DeckWidth.text()} }
                        div { class: "deck-mode-options",
                            for mode in [WidthMode::Auto, WidthMode::Fill, WidthMode::Fixed] {
                                {
                                    let (option_label, name) = match mode {
                                        WidthMode::Auto => (Message::DeckWidthAuto.text(), width_group.clone()),
                                        WidthMode::Fill => (Message::DeckWidthFill.text(), width_group.clone()),
                                        WidthMode::Fixed => (Message::DeckFixed.text(), width_group.clone()),
                                    };
                                    let value = width_mode_value(mode);
                                    rsx! {
                                        label { key: "{value}", class: "deck-mode-option", title: option_label.clone(),
                                            input { r#type: "radio", name: "{name}", value: "{value}", checked: form.width_mode == mode,
                                                onchange: move |event| {
                                                    if event.value() == value { draft.write().width_mode = mode; invalid.set(false); }
                                                }
                                            }
                                            match mode {
                                                WidthMode::Auto => rsx! { Columns2 {} },
                                                WidthMode::Fill => rsx! { StretchHorizontal {} },
                                                WidthMode::Fixed => rsx! { Ruler {} },
                                            }
                                            span { class: "sr-only", "{option_label}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if form.width_mode == WidthMode::Fixed {
                        label { {Message::DeckWidthPixels.text()}
                            input { r#type: "number", required: true, min: DeckLayout::WIDTH.start().to_string(), max: DeckLayout::WIDTH.end().to_string(),
                                value: "{form.width}", oninput: move |event| { draft.write().width = event.value(); invalid.set(false); }
                            }
                        }
                    }
                    div { class: "deck-mode-fieldset", role: "group", aria_labelledby: "{height_group}",
                        span { id: "{height_group}", class: "deck-mode-legend", {Message::DeckHeight.text()} }
                        div { class: "deck-mode-options",
                            for mode in [HeightMode::Fill, HeightMode::Fit, HeightMode::Fixed] {
                                {
                                    let (option_label, name) = match mode {
                                        HeightMode::Fill => (Message::DeckHeightFill.text(), height_group.clone()),
                                        HeightMode::Fit => (Message::DeckHeightFit.text(), height_group.clone()),
                                        HeightMode::Fixed => (Message::DeckFixed.text(), height_group.clone()),
                                    };
                                    let value = height_mode_value(mode);
                                    rsx! {
                                        label { key: "{value}", class: "deck-mode-option", title: option_label.clone(),
                                            input { r#type: "radio", name: "{name}", value: "{value}", checked: form.height_mode == mode,
                                                onchange: move |event| {
                                                    if event.value() != value { return; }
                                                    draft.write().height_mode = mode;
                                                    invalid.set(false);
                                                }
                                            }
                                            match mode {
                                                HeightMode::Fill => rsx! { StretchVertical {} },
                                                HeightMode::Fit => rsx! { Minimize {} },
                                                HeightMode::Fixed => rsx! { Ruler {} },
                                            }
                                            span { class: "sr-only", "{option_label}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if form.height_mode == HeightMode::Fixed {
                        label { {Message::DeckHeightPixels.text()}
                            input { r#type: "number", required: true, min: DeckLayout::HEIGHT.start().to_string(), max: DeckLayout::HEIGHT.end().to_string(),
                                value: "{form.height}", oninput: move |event| { draft.write().height = event.value(); invalid.set(false); }
                            }
                        }
                    }
                    if invalid() { p { role: "alert", {Message::DeckInvalidSize.text()} } }
                }
            }
            DirectionButtons { label: Message::DeckInsert.text(), popup: popup.clone(), enabled: [editable && can_add; 4], on_direction: move |direction| {
                on_change.call(DeckChange::Insert { anchor: add_anchor.clone(), direction, id: uuid::Uuid::new_v4().to_string() });
            } }
            DirectionButtons { label: Message::DeckMove.text(), popup: popup.clone(), enabled: directions.map(|allowed| editable && allowed), on_direction: move |direction| {
                on_change.call(DeckChange::Move { id: move_anchor.clone(), direction });
            } }
            div { class: "deck-gear-actions",
                button { r#type: "button", class: "icon-button", title: Message::DeckRemove.text(), aria_label: Message::DeckRemove.text(), disabled: !editable,
                    "popovertarget": popup.clone(), "popovertargetaction": "hide",
                    onclick: move |_| on_change.call(DeckChange::Remove { id: remove_id.clone() }),
                    Trash {}
                }
                button { r#type: "submit", form: "{popup}-form", class: "button button-primary", title: Message::DeckApply.text(), aria_label: Message::DeckApply.text(), disabled: !editable || !can_apply,
                    Check {}
                }
            }
        }
    }
}

#[component]
fn DirectionButtons(label: String, popup: String, enabled: [bool; 4], on_direction: EventHandler<Direction>) -> Element {
    rsx! {
        fieldset { class: "deck-direction",
            legend { "{label}" }
            div {
                for (direction, enabled) in Direction::ALL.into_iter().zip(enabled) {
                    button { r#type: "button", class: "icon-button", disabled: !enabled,
                        title: direction.label(), aria_label: direction.label(),
                        "popovertarget": popup.clone(), "popovertargetaction": "hide",
                        onclick: move |_| on_direction.call(direction),
                        match direction {
                            Direction::Up => rsx! { ArrowUp {} },
                            Direction::Down => rsx! { ArrowDown {} },
                            Direction::Left => rsx! { ArrowLeft {} },
                            Direction::Right => rsx! { ArrowRight {} },
                        }
                    }
                }
            }
        }
    }
}

fn close_gear(id: String) {
    let eval = document::eval("document.getElementById(await dioxus.recv())?.hidePopover();");
    let _ = eval.send(id);
}
