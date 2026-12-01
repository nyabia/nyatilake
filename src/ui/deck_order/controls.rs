use super::{CellEdit, DeckChange, Direction, Widgets, kind_key, kind_label};
use crate::{models::{DeckCell, DeckHeight, DeckKind, DeckLayout}, ui::{i18n::Message, shared::popover_open}};
use dioxus::prelude::*;
use lucide_dioxus::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Settings, Trash, X};

#[derive(Clone, PartialEq)]
struct Draft {
    kind: DeckKind,
    fixed_width: bool,
    width: String,
    height_mode: HeightMode,
    height: String,
}

#[derive(Clone, Copy, PartialEq)]
enum HeightMode { Fill, Fit, Fixed }

impl Draft {
    fn new(cell: &DeckCell) -> Self {
        let (height_mode, height) = match cell.height {
            DeckHeight::Fill => (HeightMode::Fill, 320),
            DeckHeight::Fit => (HeightMode::Fit, 320),
            DeckHeight::Pixels(px) => (HeightMode::Fixed, px),
        };
        Self {
            kind: cell.kind.clone(),
            fixed_width: cell.width.is_some(),
            width: cell.width.unwrap_or(360).to_string(),
            height_mode,
            height: height.to_string(),
        }
    }

    fn edit(&self, cell: &DeckCell) -> Option<CellEdit> {
        let width = if self.fixed_width { Some(pixel_value(&self.width, DeckLayout::WIDTH)?) } else { None };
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
    let width_mode = if form.fixed_width { "fixed" } else { "auto" };
    let height_mode = match form.height_mode { HeightMode::Fill => "fill", HeightMode::Fit => "fit", HeightMode::Fixed => "fixed" };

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
                button { class: "icon-button", r#type: "button", aria_label: Message::DeckClose.text(),
                    "popovertarget": popup.clone(), "popovertargetaction": "hide", X {}
                }
            }
            form { class: "deck-gear-form", onsubmit: move |event| {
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
                        button { r#type: "button", class: "button button-small", onclick: move |_| retry_widgets.call(()), {Message::DeckWidgetLoadError.text()} {Message::DeckRetry.text()} }
                    }
                    label { {Message::DeckWidth.text()}
                        select { value: width_mode, onchange: move |event| draft.write().fixed_width = event.value() == "fixed",
                            option { value: "auto", selected: !form.fixed_width, {Message::DeckWidthAuto.text()} }
                            option { value: "fixed", selected: form.fixed_width, {Message::DeckFixed.text()} }
                        }
                    }
                    if form.fixed_width {
                        label { {Message::DeckWidthPixels.text()}
                            input { r#type: "number", required: true, min: DeckLayout::WIDTH.start().to_string(), max: DeckLayout::WIDTH.end().to_string(),
                                value: "{form.width}", oninput: move |event| { draft.write().width = event.value(); invalid.set(false); }
                            }
                        }
                    }
                    label { {Message::DeckHeight.text()}
                        select { value: height_mode, onchange: move |event| {
                            draft.write().height_mode = match event.value().as_str() { "fit" => HeightMode::Fit, "fixed" => HeightMode::Fixed, _ => HeightMode::Fill };
                        },
                            option { value: "fill", selected: form.height_mode == HeightMode::Fill, {Message::DeckHeightFill.text()} }
                            option { value: "fit", selected: form.height_mode == HeightMode::Fit, {Message::DeckHeightFit.text()} }
                            option { value: "fixed", selected: form.height_mode == HeightMode::Fixed, {Message::DeckFixed.text()} }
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
                    button { class: "button button-primary button-small", r#type: "submit", disabled: !can_apply, {Message::DeckApply.text()} }
                }
            }
            DirectionButtons { label: Message::DeckInsert.text(), popup: popup.clone(), enabled: [editable && can_add; 4], on_direction: move |direction| {
                on_change.call(DeckChange::Insert { anchor: add_anchor.clone(), direction, id: uuid::Uuid::new_v4().to_string() });
            } }
            DirectionButtons { label: Message::DeckMove.text(), popup: popup.clone(), enabled: directions.map(|allowed| editable && allowed), on_direction: move |direction| {
                on_change.call(DeckChange::Move { id: move_anchor.clone(), direction });
            } }
            button { r#type: "button", class: "button button-small deck-remove", disabled: !editable,
                "popovertarget": popup, "popovertargetaction": "hide",
                onclick: move |_| on_change.call(DeckChange::Remove { id: remove_id.clone() }),
                Trash {} {Message::DeckRemove.text()}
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
