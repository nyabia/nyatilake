mod fetch;
mod store;

use super::{
    config, db, emojis, extensions, federation, note_access,
    schema::{mutes, notes},
};
use crate::models::{
    note::{LinkCard, Note, Visibility},
    note_html::HtmlBody,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use diesel::{pg::Pg, prelude::*};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use std::{collections::HashSet, sync::LazyLock};
use tokio::sync::mpsc;
use url::{Host, Url};

mod limits {
    pub const HTML: usize = 256 * 1024;
    pub const IMAGE: usize = 1024 * 1024;
    pub const THUMB: usize = 8192;
}

fn loopback(url: &Url) -> bool {
    matches!(url.host(), Some(Host::Ipv4(ip)) if ip.is_loopback())
        || matches!(url.host(), Some(Host::Ipv6(ip)) if ip.is_loopback())
        || url.domain() == Some("localhost")
}

struct Destinations {
    app: Url,
    storage: Vec<Url>,
    fixtures: Vec<String>,
}

impl Destinations {
    fn new() -> Self {
        let cfg = config();
        let app = Url::parse(&cfg.public_url).expect("validated public origin");
        let fixtures = if loopback(&app) {
            cfg.federation_test_origins.clone()
        } else {
            Vec::new()
        };
        let storage = cfg
            .s3_public_base_url
            .0
            .iter()
            .cloned()
            .chain(cfg.s3_endpoint.as_deref().and_then(|s| Url::parse(s).ok()))
            .collect();
        Self {
            app,
            storage,
            fixtures,
        }
    }

    fn candidate(&self, raw: &str) -> Option<Url> {
        if raw.len() > 2048
            || raw.contains('\\')
            || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return None;
        }
        let url = Url::parse(raw).ok()?;
        if url.as_str().len() > 2048
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.origin() == self.app.origin()
            || self.storage.iter().any(|u| u.origin() == url.origin())
        {
            return None;
        }
        if self.fixture(&url) {
            return Some(url);
        }
        let host = url.domain()?.trim_end_matches('.');
        if url.port().is_some()
            || url.scheme() != "https"
            || host == self.app.host_str()?.trim_end_matches('.')
            || self
                .storage
                .iter()
                .any(|u| u.domain().is_some_and(|d| d.trim_end_matches('.') == host))
            || !psl::suffix(host.as_bytes()).is_some_and(|s| s.is_known())
            || psl::domain_str(host).is_none()
            || crate::youtube_url::youtube_video_id(raw).is_some()
        {
            return None;
        }
        federation::attachments::direct_https_url(raw)
    }

    fn fixture(&self, url: &Url) -> bool {
        loopback(&self.app)
            && loopback(url)
            && self
                .fixtures
                .iter()
                .any(|s| s.trim_end_matches('/') == url.origin().ascii_serialization())
    }
}

fn destinations() -> &'static Destinations {
    static POLICY: LazyLock<Destinations> = LazyLock::new(Destinations::new);
    &POLICY
}
fn safe_url(raw: &str) -> Option<Url> {
    destinations().candidate(raw)
}

fn first(text: &str, is_mfm: bool, html: Option<&HtmlBody>) -> Option<Url> {
    if html.is_none() && !is_mfm {
        return first_plain(text, safe_url);
    }
    let links = if let Some(body) = html {
        body.link_urls()
    } else if text.contains("://") {
        crate::mfm_view::document_links(&nyatilake_mfm::parse(text))
    } else {
        return None;
    };
    links.iter().find_map(|raw| safe_url(raw))
}

fn first_plain(text: &str, eligible: impl Fn(&str) -> Option<Url>) -> Option<Url> {
    if !text.contains("://") {
        return None;
    }
    let body = text
        .rsplit_once("\n\n")
        .filter(|(_, tail)| nyatilake_mfm::is_safe_url(tail))
        .map_or(text, |(body, _)| body);
    let mut url = None;
    super::profile_fields::visit_plain_parts(body, |_, href| {
        url = href.and_then(&eligible);
        url.is_none()
    });
    url
}

fn guest_notes() -> notes::BoxedQuery<'static, Pg> {
    note_access::visible_notes(None)
        .filter(notes::visibility.eq("public"))
        .filter(notes::cw.is_null())
        .filter(notes::reference_only.eq(false))
        .filter(notes::pure_renote.eq(false))
}

/// Note reads cannot enqueue work. A saturated worker keeps the original link.
pub(super) fn published(id: &str) {
    static QUEUE: LazyLock<mpsc::Sender<String>> = LazyLock::new(|| {
        let (tx, mut rx) = mpsc::channel::<String>(64);
        tokio::spawn(async move {
            while let Some(id) = rx.recv().await {
                if fill(&id).await.is_err() {
                    tracing::warn!("Link card cache unavailable");
                }
            }
        });
        tx
    });
    if let Ok(slot) = QUEUE.try_reserve() {
        slot.send(id.to_owned());
    }
}

async fn fill(id: &str) -> Result<(), ServerFnError> {
    let mut conn = db::connection().await?;
    let Some((text, mfm, local)) = guest_notes()
        .filter(notes::id.eq(id.to_owned()))
        .select((notes::text, notes::is_mfm, notes::local_author))
        .first::<(String, bool, bool)>(&mut conn)
        .await
        .optional()
        .map_err(db::internal)?
    else {
        return Ok(());
    };
    let body = if local || mfm {
        None
    } else {
        emojis::body::by_note(&mut conn, &[id])
            .await
            .map_err(db::internal)?
            .remove(id)
            .and_then(|b| b.body)
    };
    let Some(url) = first(&text, mfm, body.as_ref()) else {
        return Ok(());
    };
    let policy = destinations();
    if !policy.fixtures.is_empty() && !policy.fixture(&url) {
        return Ok(());
    }
    if extensions::link_providers(&mut conn)
        .await?
        .iter()
        .any(|p| p.title(&url).is_some())
    {
        return Ok(());
    }
    if !store::reserve(&mut conn, url.as_str())
        .await
        .map_err(db::internal)?
    {
        return Ok(());
    }
    drop(conn);

    if let Some(card) = fetch::fetch(&url).await {
        let mut conn = db::connection().await?;
        store::save(&mut conn, url.as_str(), card)
            .await
            .map_err(db::internal)?;
    }
    Ok(())
}

pub(super) async fn project(
    conn: &mut AsyncPgConnection,
    notes: &mut [Note],
    viewer: Option<&str>,
) -> Result<(), ServerFnError> {
    let candidates: Vec<_> = notes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.visibility == Visibility::Public && n.cw.is_none() && !n.pure_renote)
        .filter_map(|(i, n)| first(&n.text, n.is_mfm, n.html.as_ref()).map(|url| (i, url)))
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let mut query = guest_notes().filter(
        notes::id.eq_any(
            candidates
                .iter()
                .map(|(i, _)| notes[*i].id.clone())
                .collect::<Vec<_>>(),
        ),
    );
    if let Some(viewer) = viewer {
        query = query.filter(
            notes::author_id.ne_all(
                mutes::table
                    .filter(mutes::muter_id.eq(viewer.to_owned()))
                    .select(mutes::muted_id),
            ),
        );
    }
    let visible: HashSet<String> = query
        .select(notes::id)
        .load::<String>(conn)
        .await
        .map_err(db::internal)?
        .into_iter()
        .collect();
    let candidates: Vec<_> = candidates
        .into_iter()
        .filter(|(i, _)| visible.contains(&notes[*i].id))
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let allowed = store::allowed_hosts(conn, &candidates)
        .await
        .map_err(db::internal)?;
    let cache = store::load(conn, candidates.iter().map(|(_, u)| u.as_str()).collect())
        .await
        .map_err(db::internal)?;
    let providers = extensions::link_providers(conn).await?;
    for (i, url) in candidates {
        if !allowed.contains(&url[url::Position::BeforeHost..url::Position::AfterPort]) {
            continue;
        }
        let host = url.host_str().unwrap_or_default();
        let (title, description, thumbnail) =
            if let Some(label) = providers.iter().find_map(|p| p.title(&url)) {
                (label, String::new(), None)
            } else if let Some((title, summary, bytes)) = cache.get(url.as_str()) {
                (
                    title.clone(),
                    summary.clone(),
                    bytes
                        .as_ref()
                        .map(|b| format!("data:image/jpeg;base64,{}", STANDARD.encode(b))),
                )
            } else {
                continue;
            };
        notes[i].link_card = Some(LinkCard {
            host: host.to_owned(),
            url: url.into(),
            title,
            description,
            thumbnail,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
