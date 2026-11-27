use super::{
    i18n::{deck_move_label, Message},
    note_navigation::Column,
    AppState,
};
use dioxus::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct DeckOrder(pub [Column; 4]);

impl Default for DeckOrder {
    fn default() -> Self {
        Self(Column::ALL)
    }
}

impl DeckOrder {
    pub(super) fn position(self, column: Column) -> usize {
        self.0
            .iter()
            .position(|&item| item == column)
            .expect("complete column order")
    }

    #[cfg(any(test, all(feature = "web", target_arch = "wasm32")))]
    fn parse(value: &str) -> Option<Self> {
        let mut order = Self::default();
        let mut keys = value.split(',');
        for i in 0..order.0.len() {
            let key = keys.next()?;
            let column = Column::ALL.into_iter().find(|c| c.key() == key)?;
            if order.0[..i].contains(&column) {
                return None;
            }
            order.0[i] = column;
        }
        keys.next().is_none().then_some(order)
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn storage(account: &str) -> Option<(web_sys::Storage, String)> {
    Some((
        web_sys::window()?.local_storage().ok()??,
        format!("nyatilake:deck:{account}"),
    ))
}

pub(super) fn use_saved_order() {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        let mut state = use_context::<AppState>();
        let viewer = use_memo(move || state.account.read().as_ref().map(|a| a.id.clone()));
        use_effect(move || {
            let order = viewer()
                .and_then(|id| storage(&id))
                .and_then(|(store, key)| store.get_item(&key).ok().flatten())
                .and_then(|value| DeckOrder::parse(&value))
                .unwrap_or_default();
            state.deck_order.set(order);
        });
    }
}

#[component]
pub(super) fn OrderSettings() -> Element {
    let mut state = use_context::<AppState>();
    let order = (state.deck_order)();
    let swap = use_callback(move |(i, j): (usize, usize)| {
        let mut order = *state.deck_order.peek();
        order.0.swap(i, j);
        state.deck_order.set(order);
        #[cfg(all(feature = "web", target_arch = "wasm32"))]
        if let Some((store, key)) = state.account.peek().as_ref().and_then(|a| storage(&a.id)) {
            let _ = store.set_item(&key, &order.0.map(Column::key).join(","));
        }
    });
    rsx! {
        section { class: "settings-card", h2 { {Message::DeckOrder.text()} }
            ol { for (i, column) in order.0.into_iter().enumerate() {
                li { key: "{column.key()}", "{column.label()} "
                    button { class: "button", r#type: "button", disabled: i == 0,
                        aria_label: deck_move_label(column.label(), true), onclick: move |_| swap.call((i, i.saturating_sub(1))), {Message::DeckEarlier.text()} }
                    button { class: "button", r#type: "button", disabled: i + 1 == order.0.len(),
                        aria_label: deck_move_label(column.label(), false), onclick: move |_| swap.call((i, (i+1).min(order.0.len()-1))), {Message::DeckLater.text()} }
                }
            } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persisted_order_has_every_column_exactly_once() {
        let order = DeckOrder::parse("social,local,notifications,home").unwrap();
        assert_eq!(order.position(Column::Home), 3);
        assert!(DeckOrder::parse("social,local,home,home").is_none());
        assert!(DeckOrder::parse("social,local,home").is_none());
    }
}
