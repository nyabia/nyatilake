use super::{catalog::Choice, editor::SelectedEditor, *};
use crate::models::emoji::{EmojiAdminPage, EmojiMetadata};
use lucide_dioxus::{ArrowLeft, ChevronRight, FaceGrinning};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct View {
    cursors: Vec<String>,
    version: u64,
}

enum Navigate {
    Previous,
    Next(String),
    Reload,
}

#[component]
pub(super) fn LocalCatalog(mut busy: Signal<bool>, query: EmojiQuery) -> Element {
    let nav = navigator();
    let mut view = use_signal(View::default);
    let mut selection = use_signal(BTreeSet::<String>::new);
    let mut group_members = use_signal(|| None::<Vec<String>>);
    let mut target = use_signal(String::new);
    let mut saved = use_signal(|| None::<String>);
    let mut error = use_signal(|| None::<String>);
    let mut mutating = use_signal(|| false);
    let mut counts_version = use_signal(|| 0_u64);
    let mut picker = use_context::<AppState>().emoji_catalog;

    let requested = query.clone();
    let page = use_resource(move || {
        let state = view.read();
        let (q, category, uncategorized) = requested.local_params();
        let after = state.cursors.last().cloned();
        let version = state.version;
        async move {
            (
                version,
                api::emojis::admin_emojis(after, q, category, uncategorized).await,
            )
        }
    });
    let mut counts = use_resource(move || {
        counts_version();
        async move { api::emojis::admin_emoji_category_counts().await }
    });

    let navigate = use_callback(move |action: Navigate| {
        if busy() {
            return;
        }
        let mut state = view.write();
        match action {
            Navigate::Previous => {
                state.cursors.pop();
            }
            Navigate::Next(next) => state.cursors.push(next),
            Navigate::Reload => {}
        }
        state.version += 1;
        selection.write().clear();
        group_members.set(None);
        error.set(None);
        saved.set(None);
    });

    let apply = use_callback(move |(version, category): (u64, Option<String>)| {
        if busy() || view.peek().version != version || selection.peek().is_empty() {
            return;
        }
        let names = selection.peek().iter().cloned().collect();
        busy.set(true);
        mutating.set(true);
        error.set(None);
        saved.set(None);
        // A route change can unmount the editor before the server commits.
        // The picker still needs invalidation after a successful write.
        dioxus::core::spawn_forever(async move {
            let result = api::emojis::update_emoji_categories(names, category.clone()).await;
            if result.is_ok() {
                if let Ok(mut cache) = picker.try_write() {
                    cache.invalidate();
                }
            }
            if mutating.try_peek().is_err() {
                if let Ok(mut value) = busy.try_write() {
                    *value = false;
                }
                return;
            }
            match result {
                Ok(count) => {
                    let label = category.unwrap_or_else(|| Message::EmojiUncategorized.text());
                    saved.set(Some(i18n::emoji_categories_applied(count, &label)));
                    selection.write().clear();
                    group_members.set(None);
                    let mut state = view.write();
                    state.cursors.clear();
                    state.version += 1;
                    counts_version += 1;
                }
                Err(err) => {
                    if matches!(&err, ServerFnError::ServerError { code: 409, .. }) {
                        selection.write().clear();
                        group_members.set(None);
                        view.write().version += 1;
                        counts_version += 1;
                    }
                    error.set(Some(error_text(&err)));
                }
            }
            mutating.set(false);
            busy.set(false);
        });
    });

    if let Some(choice) = Choice::parse(&query.selected) {
        let back = query.list_route();
        return rsx! {
            Link { key: "{query.selected}", class: "button button-small emoji-back", to: back.clone(),
                ArrowLeft {} {Message::EmojiCatalogReturn.text()} }
            SelectedEditor { choice, on_saved: move |name: String| {
                nav.replace(back.clone());
                navigate.call(Navigate::Reload);
                counts_version += 1;
                saved.set(Some(i18n::emoji_metadata_saved(&name)));
            } }
        };
    }

    let state = view.read();
    let version = state.version;
    let group = query.group.as_str();
    let search_query = query.clone();
    let filter_query = query.clone();
    let group_query = query.clone();
    let search = Message::EmojiLocalSearch.text();
    let uncategorized = Message::EmojiUncategorized.text();
    let counts_state = counts.read();
    let groups = counts_state
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .map(Vec::as_slice)
        .unwrap_or_default();
    let uncategorized_count = groups
        .iter()
        .find(|item| item.category.is_none())
        .map_or(0, |item| item.count);
    let selected_group = group.strip_prefix("c:");
    let current_group_known = selected_group.is_some_and(|name| {
        groups
            .iter()
            .any(|item| item.category.as_deref() == Some(name))
    });
    let page_state = page.read();
    let current = page_state
        .as_ref()
        .filter(|(loaded, _)| *loaded == version)
        .map(|(_, result)| result);
    let disabled = busy();

    rsx! {
        section { id: "emoji-local-catalog", class: "settings-card emoji-browser emoji-local-browser", aria_label: Message::EmojiLocalCatalog.text(),
            h2 { {Message::EmojiLocalCatalog.text()} }
            QuerySearchForm { id: "emoji-local-search", label: search, initial: query.q.clone(), disabled,
                on_submit: move |q| {
                    if !busy() { nav.push(EmojiQuery { q, ..search_query.clone() }.route()); }
                }
            }
            div { class: "settings-field emoji-category-field",
                label { r#for: "emoji-category-filter", {Message::EmojiCategoryFilter.text()} }
                select { id: "emoji-category-filter", value: group, disabled,
                    onchange: move |event| {
                        if !busy() { nav.push(EmojiQuery { group: event.value(), ..filter_query.clone() }.route()); }
                    },
                    option { value: "", selected: group.is_empty(), {Message::EmojiAllCategories.text()} }
                    option { value: "u", selected: group == "u", {i18n::emoji_group_count(&uncategorized, uncategorized_count)} }
                    if let Some(name) = selected_group.filter(|_| !current_group_known) {
                        option { value: "c:{name}", selected: true, "{name}" }
                    }
                    for item in groups {
                        if let Some(name) = item.category.as_deref() {
                            option { key: "{name}", value: "c:{name}", selected: selected_group == Some(name), {i18n::emoji_group_count(name, item.count)} }
                        }
                    }
                }
            }
            match counts_state.as_ref() {
                Some(Err(err)) => rsx! {
                    ErrorNotice { message: error_text(err) }
                    button { class: "button button-small", r#type: "button", disabled, onclick: move |_| counts.restart(), {Message::EmojiRetry.text()} }
                },
                _ if counts.pending() => rsx! { p { role: "status", {Message::EmojiLoading.text()} } },
                _ => rsx! {},
            }
            if let Some(message) = saved() { p { class: "save-success", role: "status", Check {} "{message}" } }
            if let Some(message) = error() { ErrorNotice { message } }
            if mutating() { p { role: "status", {Message::EmojiBatchApplying.text()} } }
            else if disabled { p { role: "status", {Message::EmojiLoading.text()} } }
            match current {
                None => rsx! { p { role: "status", {Message::EmojiLoading.text()} } },
                Some(Err(err)) => rsx! {
                    ErrorNotice { message: error_text(err) }
                    button { class: "button button-small", r#type: "button", disabled, onclick: move |_| navigate.call(Navigate::Reload), {Message::EmojiRetry.text()} }
                },
                Some(Ok(data)) => {
                    let checked = selection.read();
                    let page_selected = data.emojis.iter().filter(|item| checked.contains(&item.name)).count();
                    let total_selected = checked.len();
                    let (group_selected, group_total) = group_members.read().as_ref().map_or((0, 0), |members| {
                        (members.iter().filter(|name| checked.contains(*name)).count(), members.len())
                    });
                    let group_all = group_total != 0 && group_selected == group_total;
                    let edit_query = query.clone();
                    let edit = move |name| {
                        if !busy() && view.peek().version == version {
                            nav.push(edit_query.select(name));
                        }
                    };
                    let check = move |(names, add): (Vec<String>, bool)| {
                        if !busy() && view.peek().version == version {
                            let mut checked = selection.write();
                            for name in names {
                                if add { checked.insert(name); } else { checked.remove(&name); }
                            }
                        }
                    };
                    rsx! {
                        div { class: "emoji-batch-form",
                            p { class: "section-description", {Message::EmojiSelectionHint.text()} }
                            p { id: "emoji-batch-count", class: "emoji-selection-count", role: "status",
                                {i18n::emoji_selection_count(total_selected, total_selected.saturating_sub(page_selected))} }
                            div { class: "emoji-batch-tools",
                                {page_selection(data, page_selected, disabled, check)}
                                if !group.is_empty() && !data.emojis.is_empty() {
                                    button { id: "emoji-batch-select-group", class: "button button-small", r#type: "button", disabled,
                                        aria_pressed: if group_all { "true" } else if group_selected != 0 { "mixed" } else { "false" },
                                        onclick: move |_| {
                                            if busy() || view.peek().version != version { return; }
                                            if group_all {
                                                selection.write().clear();
                                                return;
                                            }
                                            let (q, category, uncategorized) = group_query.local_params();
                                            busy.set(true);
                                            error.set(None);
                                            dioxus::core::spawn_forever(async move {
                                                let result = api::emojis::admin_emoji_category_members(q, category, uncategorized).await;
                                                if view.try_peek().is_ok_and(|state| state.version == version) {
                                                    match result {
                                                        Ok(names) => {
                                                            selection.set(names.iter().cloned().collect());
                                                            group_members.set(Some(names));
                                                        }
                                                        Err(err) => error.set(Some(error_text(&err))),
                                                    }
                                                }
                                                if let Ok(mut value) = busy.try_write() { *value = false; }
                                            });
                                        },
                                        {if group_all { Message::EmojiClearWholeGroup } else { Message::EmojiSelectWholeGroup }.text()}
                                    }
                                }
                                button { id: "emoji-batch-clear", class: "button button-small", r#type: "button", disabled: disabled || total_selected == 0,
                                    onclick: move |_| { if !busy() && view.peek().version == version { selection.write().clear(); } }, {Message::EmojiClearSelection.text()} }
                            }
                            label { r#for: "emoji-batch-category", {Message::EmojiBatchTarget.text()} }
                            input { id: "emoji-batch-category", list: "emoji-batch-options", value: target(), disabled,
                                oninput: move |event| target.set(event.value()) }
                            datalist { id: "emoji-batch-options",
                                for category in groups.iter().filter_map(|item| item.category.as_deref()) {
                                    option { key: "{category}", value: "{category}" }
                                }
                            }
                            div { class: "emoji-batch-tools",
                                button { id: "emoji-batch-apply", class: "button button-primary", r#type: "button",
                                    disabled: disabled || total_selected == 0 || target.read().trim().is_empty(),
                                    onclick: move |_| {
                                        let category = target();
                                        if !category.trim().is_empty() { apply.call((version, Some(category))); }
                                    }, {Message::EmojiBatchApply.text()}
                                }
                                button { id: "emoji-batch-uncategorize", class: "button", r#type: "button",
                                    disabled: disabled || total_selected == 0,
                                    onclick: move |_| apply.call((version, None)), {Message::EmojiBatchUncategorize.text()}
                                }
                            }
                        }
                        if data.emojis.is_empty() {
                            p { class: "section-description", {if query.q.is_empty() && group.is_empty() { Message::EmojiCustomEmpty } else { Message::EmojiNoResults }.text()} }
                        } else {
                            {grouped_rows(&data.emojis, &checked, disabled, check, edit)}
                        }
                        div { class: "emoji-pagination",
                            if !state.cursors.is_empty() {
                                button { id: "emoji-admin-previous", class: "button button-small", r#type: "button", disabled,
                                    onclick: move |_| { if view.peek().version == version { navigate.call(Navigate::Previous); } }, {Message::EmojiPrevious.text()} }
                            }
                            if let Some(next) = &data.next_cursor {
                                button { id: "emoji-admin-next", class: "button button-small", r#type: "button", disabled, onclick: {
                                    let next = next.clone();
                                    move |_| { if view.peek().version == version { navigate.call(Navigate::Next(next.clone())); } }
                                }, {Message::EmojiNext.text()} }
                            }
                        }
                    }
                }
            }
        }
    }
}

type CheckNames = (Vec<String>, bool);

fn page_selection(
    page: &EmojiAdminPage,
    selected: usize,
    disabled: bool,
    check: impl FnMut(CheckNames) + Copy + 'static,
) -> Element {
    let names: Vec<_> = page.emojis.iter().map(|item| item.name.clone()).collect();
    let all = selected == names.len();
    let mut select = check;
    let mut clear = check;
    rsx! {
        button { id: "emoji-batch-select-page", class: "button button-small", r#type: "button", disabled: disabled || all,
            onclick: { let names = names.clone(); move |_| select((names.clone(), true)) }, {Message::EmojiSelectPage.text()} }
        button { id: "emoji-batch-clear-page", class: "button button-small", r#type: "button", disabled: disabled || selected == 0,
            onclick: move |_| clear((names.clone(), false)), {Message::EmojiClearPage.text()} }
    }
}

fn grouped_rows(
    rows: &[EmojiMetadata],
    checked: &BTreeSet<String>,
    disabled: bool,
    check: impl FnMut(CheckNames) + Copy + 'static,
    edit: impl FnMut(String) + Clone + 'static,
) -> Element {
    let mut groups = BTreeMap::<Option<&str>, Vec<&EmojiMetadata>>::new();
    for row in rows {
        groups.entry(row.category.as_deref()).or_default().push(row);
    }
    let uncategorized = groups.remove(&None);
    rsx! {
        for (category, rows) in groups.into_iter().chain(uncategorized.map(|rows| (None, rows))) {
            {
                let label = category.map(str::to_owned).unwrap_or_else(|| Message::EmojiUncategorized.text());
                let selected = rows.iter().filter(|item| checked.contains(&item.name)).count();
                let all = selected == rows.len();
                let names: Vec<_> = rows.iter().map(|item| item.name.clone()).collect();
                let mut toggle_group = check;
                rsx! {
                    section { key: "{category:?}", class: "emoji-admin-group", aria_label: &label,
                        div { class: "emoji-group-heading",
                            h3 { "{label}" }
                            span { class: "section-description", {i18n::emoji_group_selection(selected, rows.len())} }
                            button { class: "button button-small", r#type: "button", disabled,
                                aria_pressed: if all { "true" } else if selected > 0 { "mixed" } else { "false" },
                                onclick: move |_| toggle_group((names.clone(), !all)),
                                {if all { Message::EmojiClearPageGroup } else { Message::EmojiSelectPageGroup }.text()}
                            }
                        }
                        ul { class: "emoji-results",
                            for row in rows {
                                li { key: "{row.name}", class: "emoji-select-row",
                                    input { r#type: "checkbox", "data-emoji-select": &row.name,
                                        checked: checked.contains(&row.name), aria_label: i18n::emoji_select_row(&row.name), disabled,
                                        onchange: {
                                            let mut toggle = check;
                                            let name = row.name.clone();
                                            move |event| toggle((vec![name.clone()], event.checked()))
                                        }
                                    }
                                    button { class: "emoji-result", r#type: "button", "data-emoji-edit": &row.name, disabled, onclick: {
                                        let name = row.name.clone();
                                        let mut open = edit.clone();
                                        move |_| open(name.clone())
                                    },
                                        if row.has_preview { img { src: "/emoji-icons/{row.name}", loading: "lazy", alt: "", class: "emoji-catalog-image" } }
                                        else { span { class: "emoji-catalog-image", aria_hidden: true, FaceGrinning {} } }
                                        span { class: "emoji-result-name", strong { ":{row.name}:" }
                                            if !row.has_preview { small { {Message::EmojiPreviewUnavailable.text()} } }
                                        }
                                        span { class: "emoji-result-action", {Message::EmojiEdit.text()} ChevronRight {} }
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
