use crate::ui::{
    i18n::{column_info_label, Message},
    note_navigation::Column,
};
use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub(in crate::ui) enum ColumnInfoKind {
    Feed(Column),
    Widgets,
    Empty,
    EmptyDeck,
}

impl ColumnInfoKind {
    fn description(self) -> Message {
        match self {
            Self::Feed(Column::Home) => Message::ColumnInfoHome,
            Self::Feed(Column::Local) => Message::ColumnInfoLocal,
            Self::Feed(Column::Social) => Message::ColumnInfoSocial,
            Self::Feed(Column::Global) => Message::ColumnInfoGlobal,
            Self::Feed(Column::Notifications) => Message::ColumnInfoNotifications,
            Self::Widgets => Message::ColumnInfoWidgets,
            Self::Empty => Message::ColumnInfoEmpty,
            Self::EmptyDeck => Message::ColumnInfoEmptyDeck,
        }
    }
}

#[component]
pub(in crate::ui) fn ColumnInfo(label: String, kind: ColumnInfoKind) -> Element {
    let scope = dioxus::core::current_scope_id().0;
    let panel = format!("column-info-panel-{scope}");
    let mut behavior = use_signal(|| None::<document::Eval>);
    use_drop(move || {
        if let Some(eval) = *behavior.peek() {
            let _ = eval.send(());
        }
    });

    rsx! {
        span { class: "column-info",
            button { id: "column-info-{scope}", class: "icon-button column-info-trigger", r#type: "button",
                aria_label: column_info_label(&label), aria_describedby: &panel, aria_controls: &panel, aria_expanded: "false",
                svg { "aria-hidden": "true", view_box: "0 0 24 24", fill: "none", stroke: "currentColor",
                    stroke_width: "2", stroke_linecap: "round",
                    circle { cx: "12", cy: "12", r: "10" }
                    path { d: "M12 11v5m0-8h.01" }
                }
            }
            span { id: &panel, class: "column-info-popover", popover: "manual", role: "tooltip",
                onmounted: move |_| {
                    let eval = document::eval(include_str!("column_info.js"));
                    let _ = eval.send(&panel);
                    behavior.set(Some(eval));
                },
                {kind.description().text()}
            }
        }
    }
}
