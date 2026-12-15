use super::groups::Section;
use crate::{api, models::emoji::EmojiPage};
use dioxus::prelude::*;
use std::{collections::HashMap, rc::Rc};

const MAX_CACHED_PAGES: usize = 64;
const TTL_MS: f64 = 30_000.0;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum List {
    Search(String),
    Category(Option<String>),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct PageKey {
    pub list: List,
    pub after: Option<String>,
}

#[derive(Clone)]
pub(super) enum Load<T> {
    Loading,
    Ready(T),
    Failed(Rc<str>),
}

impl<T> PartialEq for Load<Rc<T>> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Loading, Self::Loading) => true,
            (Self::Ready(a), Self::Ready(b)) => Rc::ptr_eq(a, b),
            (Self::Failed(a), Self::Failed(b)) => a == b,
            _ => false,
        }
    }
}

struct Entry<T> {
    value: Load<Rc<T>>,
    request: u64,
    loaded_at: f64,
}

impl<T> Entry<T> {
    fn loading(request: u64) -> Self {
        Self {
            value: Load::Loading,
            request,
            loaded_at: 0.0,
        }
    }

    fn idle(&self) -> bool {
        match &self.value {
            Load::Loading => false,
            Load::Ready(page) => Rc::strong_count(page) == 1,
            Load::Failed(message) => Rc::strong_count(message) == 1,
        }
    }

    fn reusable(&self, refresh: bool) -> bool {
        matches!(self.value, Load::Loading) || (!refresh && now_ms() - self.loaded_at < TTL_MS)
    }

    fn finish(&mut self, result: Result<T, ServerFnError>) {
        self.value = match result {
            Ok(data) => Load::Ready(Rc::new(data)),
            Err(error) => Load::Failed(error.to_string().into()),
        };
        self.loaded_at = now_ms();
    }
}

#[derive(Default)]
pub(in crate::ui) struct EmojiCatalogCache {
    groups: Option<Entry<Vec<Section>>>,
    pages: HashMap<PageKey, Entry<EmojiPage>>,
    request: u64,
    pub(super) generation: u64,
}

impl EmojiCatalogCache {
    pub(in crate::ui) fn invalidate(&mut self) {
        self.groups = None;
        self.pages.clear();
        self.generation += 1;
    }

    pub(super) fn groups(&self) -> Option<Load<Rc<Vec<Section>>>> {
        self.groups.as_ref().map(|entry| entry.value.clone())
    }

    pub(super) fn page(&self, key: &PageKey) -> Option<Load<Rc<EmojiPage>>> {
        self.pages.get(key).map(|entry| entry.value.clone())
    }
}

fn now_ms() -> f64 {
    #[cfg(all(feature = "web", target_arch = "wasm32"))]
    {
        web_sys::js_sys::Date::now()
    }
    #[cfg(not(all(feature = "web", target_arch = "wasm32")))]
    {
        0.0
    }
}

pub(super) fn load_groups(mut cache: Signal<EmojiCatalogCache>, refresh: bool) {
    if cache
        .peek()
        .groups
        .as_ref()
        .is_some_and(|entry| entry.reusable(refresh))
    {
        return;
    }
    let request = {
        let mut data = cache.write();
        data.request += 1;
        data.groups = Some(Entry::loading(data.request));
        data.request
    };
    dioxus::core::spawn_forever(async move {
        let result = api::emojis::local_emoji_groups()
            .await
            .map(|groups| groups.into_iter().map(Section::custom).collect());
        if let Some(entry) = cache
            .write()
            .groups
            .as_mut()
            .filter(|entry| entry.request == request)
        {
            entry.finish(result);
        }
    });
}

pub(super) fn load_page(mut cache: Signal<EmojiCatalogCache>, key: PageKey, refresh: bool) {
    if cache
        .peek()
        .pages
        .get(&key)
        .is_some_and(|entry| entry.reusable(refresh))
    {
        return;
    }
    let request = {
        let mut data = cache.write();
        // Mounted page memos hold their own Rc. Evicting one would immediately
        // refetch it and evict another open group in a large picker.
        while data.pages.len() >= MAX_CACHED_PAGES {
            let Some(oldest) = data
                .pages
                .iter()
                .filter(|(_, entry)| entry.idle())
                .min_by_key(|(_, entry)| entry.request)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            data.pages.remove(&oldest);
        }

        data.request += 1;
        let request = data.request;
        data.pages.insert(key.clone(), Entry::loading(request));
        request
    };
    dioxus::core::spawn_forever(async move {
        let result = match &key.list {
            List::Search(query) => {
                api::emojis::local_emojis(key.after.clone(), Some(query.clone())).await
            }
            List::Category(category) => {
                api::emojis::local_emoji_group(category.clone(), key.after.clone()).await
            }
        };
        if let Some(entry) = cache
            .write()
            .pages
            .get_mut(&key)
            .filter(|entry| entry.request == request)
        {
            entry.finish(result);
        }
    });
}
