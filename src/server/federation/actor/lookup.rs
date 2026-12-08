//! Explicit account lookup only. Inbox and signed-object validation never use this cache.
use super::{store_person_in, verify_person, Person};
use crate::server::accounts::{AccountRow, UserRow};
use crate::server::{
    auth, db,
    federation::{
        discovery::{authority, Handle, WebFingerFailure},
        featured,
        fetch::FetchBudget,
        inbox,
        instance::InstanceActor,
        network,
        outgoing::blocked_by_either,
    },
    schema::{accounts, federation_actors},
    sql::{federation_contact_allowed, federation_has_rule},
};
use diesel::{
    dsl::{not, now, IntervalDsl},
    prelude::*,
    sql_types::Timestamptz,
    upsert::excluded,
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;
use futures_util::future::{BoxFuture, FutureExt, Shared};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::Duration,
};
use tokio::{
    sync::Semaphore,
    time::{timeout, Instant},
};
use url::Url;

diesel::table! {
    federation_actor_lookup_handles (handle_key) {
        handle_key -> Text,
        actor_uri -> Text,
        actor_name -> Text,
        verified_at -> Timestamptz,
    }
}
diesel::allow_tables_to_appear_in_same_query!(federation_actors, federation_actor_lookup_handles);
diesel::allow_tables_to_appear_in_same_query!(accounts, federation_actor_lookup_handles);
use federation_actor_lookup_handles as handles;

const FRESH_HOURS: i32 = 24;
const MAX_FLIGHTS: usize = 32;
const WEBFINGER_TIME: Duration = Duration::from_secs(8);
// Both existing network budgets fit, with time left for storage and signing-key reads.
const MAX_LOOKUP_TIME: Duration = Duration::from_secs(30);
static NETWORK_SLOTS: Semaphore = Semaphore::const_new(8);
static FLIGHTS: LazyLock<Flights> = LazyLock::new(Flights::default);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Failure(u16, &'static str);
impl From<Failure> for ServerFnError {
    fn from(Failure(code, message): Failure) -> Self {
        auth::error(code, message)
    }
}
type LookupResult<T> = Result<T, Failure>;
const BUSY: Failure = Failure(
    503,
    "원격 계정 조회가 많습니다. 잠시 후 다시 시도해 주세요.",
);
const TIMED_OUT: Failure = Failure(503, "원격 계정 조회 시간이 초과되었습니다.");
const RETRY: Failure = Failure(503, "원격 계정 조회를 다시 시도해 주세요.");
const BAD_ADDRESS: Failure = Failure(400, "원격 계정 주소를 확인할 수 없습니다.");
const BAD_ACTOR: Failure = Failure(400, "원격 actor를 확인할 수 없습니다.");
const DENIED: Failure = Failure(403, "이 서버에는 연합 조회를 보낼 수 없습니다.");
const NOT_VISIBLE: Failure = Failure(404, "사용자를 찾을 수 없습니다.");

#[derive(Eq, Hash, PartialEq)]
enum Target {
    Url(Url),
    Handle(Handle),
}

impl Target {
    fn parse(input: &str, fixture_origins: &[String]) -> LookupResult<Self> {
        let target = if input.split_once("://").is_some_and(|(scheme, _)| {
            scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
        }) {
            Self::Url(Url::parse(input).map_err(|_| BAD_ADDRESS)?)
        } else {
            Self::Handle(Handle::parse(input, fixture_origins).map_err(|_| BAD_ADDRESS)?)
        };
        Ok(target)
    }

    fn source(&self) -> &Url {
        match self {
            Self::Url(url) => url,
            Self::Handle(handle) => &handle.origin,
        }
    }
}

#[derive(Debug)]
struct ActorIdentity {
    account_id: String,
    uri: Url,
}

type FlightResult = LookupResult<Arc<ActorIdentity>>;

#[derive(Default)]
struct Flights(Mutex<HashMap<Arc<Target>, Weak<Flight>>>);
struct Flight {
    registry: &'static Flights,
    target: Arc<Target>,
    work: Shared<BoxFuture<'static, FlightResult>>,
}

impl Flights {
    fn join(
        &'static self,
        target: Arc<Target>,
        work: impl FnOnce(Arc<Target>) -> BoxFuture<'static, FlightResult>,
    ) -> LookupResult<Arc<Flight>> {
        let mut entries = self.0.lock().unwrap();
        if let Some(flight) = entries.get(&target).and_then(Weak::upgrade) {
            return Ok(flight);
        }
        if entries.len() >= MAX_FLIGHTS {
            return Err(BUSY);
        }
        let flight = Arc::new(Flight {
            registry: self,
            work: work(Arc::clone(&target)).shared(),
            target,
        });
        entries.insert(Arc::clone(&flight.target), Arc::downgrade(&flight));
        Ok(flight)
    }
}

impl Flight {
    async fn wait(&self) -> FlightResult {
        self.work.clone().await
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        // The registry does not retain the work: dropping the last waiter cancels it and
        // releases any network slot. A replacement may already have registered this key.
        let mut entries = self.registry.0.lock().unwrap();
        if entries
            .get(&self.target)
            .is_some_and(|entry| std::ptr::eq(entry.as_ptr(), self))
        {
            entries.remove(&self.target);
        }
    }
}

pub(super) async fn discover(input: &str, user: &UserRow) -> Result<AccountRow, ServerFnError> {
    auth::ensure_local_actor(user)?;
    let config = crate::server::config();
    if !config.federation_enabled {
        return Err(auth::error(503, "연합이 비활성화되어 있습니다."));
    }
    if input.len() > 2048 {
        return Err(auth::error(400, "원격 계정 주소가 너무 깁니다."));
    }
    let target = Arc::new(Target::parse(
        input.trim(),
        &config.federation_test_origins,
    )?);
    let local = Url::parse(&super::super::origin())
        .map_err(|_| auth::error(500, "서버 주소가 올바르지 않습니다."))?;
    verify_destination(target.source(), &local, &config.federation_test_origins)?;

    let mut conn = db::connection().await?;
    let candidate = cached(&mut conn, &target).await.map_err(db::internal)?;
    let actor = match candidate {
        Some(actor) => {
            verify_destination(&actor.uri, &local, &config.federation_test_origins)?;
            Arc::new(actor)
        }
        None => {
            drop(conn);
            let flight = FLIGHTS.join(Arc::clone(&target), |target| {
                async move {
                    timeout(
                        MAX_LOOKUP_TIME,
                        lookup(&target, &local, &config.federation_test_origins),
                    )
                    .await
                    .map_err(|_| TIMED_OUT)?
                }
                .boxed()
            })?;
            let actor = flight.wait().await?;
            conn = db::connection().await?;
            actor
        }
    };
    // Every caller (including every waiter) checks their own visibility and current
    // moderation rules. The shared future returns only a canonical actor identity.
    visible(&mut conn, &target, &actor, &user.id)
        .await
        .map_err(Into::into)
}

fn verify_destination(url: &Url, local: &Url, fixture_origins: &[String]) -> LookupResult<()> {
    if url.origin() == local.origin() || url.fragment().is_some() || url.as_str().len() > 2048 {
        return Err(BAD_ADDRESS);
    }
    if !network::allowed_url(url, |origin| {
        fixture_origins.iter().any(|item| item == origin)
    }) {
        return Err(DENIED);
    }
    Ok(())
}

fn handle_key(handle: &Handle) -> String {
    // The normalized origin URL has a trailing slash and the name cannot contain one.
    format!("{}{}", handle.origin, handle.name)
}

enum CacheKey<'a> {
    Url(&'a Url),
    Handle(&'a Handle),
}

struct CachedActor {
    actor: ActorIdentity,
    name: String,
}

async fn cached(
    conn: &mut AsyncPgConnection,
    target: &Target,
) -> anyhow::Result<Option<ActorIdentity>> {
    let key = match target {
        Target::Url(url) => CacheKey::Url(url),
        Target::Handle(handle) => CacheKey::Handle(handle),
    };
    Ok(cached_document(conn, key).await?.map(|entry| entry.actor))
}

async fn cached_document(
    conn: &mut AsyncPgConnection,
    target: CacheKey<'_>,
) -> anyhow::Result<Option<CachedActor>> {
    let raw = federation_actors::raw_json;
    let candidates = federation_actors::table
        .inner_join(accounts::table)
        .filter(accounts::host.is_not_null())
        .filter(
            federation_actors::fetched_at.gt(now.into_sql::<Timestamptz>() - FRESH_HOURS.hours()),
        );
    let selection = (
        federation_actors::account_id,
        federation_actors::actor_uri,
        raw.retrieve_as_text("id").nullable(),
        raw.retrieve_as_text("preferredUsername").nullable(),
    );
    type Row = (String, String, Option<String>, Option<String>);
    let row = match target {
        CacheKey::Url(url) => candidates
            .filter(federation_actors::actor_uri.eq(url.as_str()))
            .select(selection)
            .first::<Row>(conn)
            .await
            .optional()?,
        CacheKey::Handle(handle) => candidates
            .inner_join(handles::table.on(handles::actor_uri.eq(federation_actors::actor_uri)))
            .filter(handles::handle_key.eq(handle_key(handle)))
            .filter(handles::verified_at.gt(now.into_sql::<Timestamptz>() - FRESH_HOURS.hours()))
            .filter(
                raw.retrieve_as_text("preferredUsername")
                    .nullable()
                    .eq(handles::actor_name.nullable()),
            )
            .select(selection)
            .first::<Row>(conn)
            .await
            .optional()?,
    };
    let Some((account_id, uri, Some(document_id), Some(name))) = row else {
        return Ok(None);
    };
    // Imports store an incomplete profile, and their fetched_at may be recent. Only
    // the canonical document writer stores the Person ID in raw_json.
    let actor = ActorIdentity {
        account_id,
        uri: uri.parse()?,
    };
    if Url::parse(&document_id).ok().as_ref() != Some(&actor.uri) {
        return Ok(None);
    }
    Ok(Some(CachedActor { actor, name }))
}

async fn visible(
    conn: &mut AsyncPgConnection,
    target: &Target,
    actor: &ActorIdentity,
    viewer: &str,
) -> LookupResult<AccountRow> {
    let allowed = federation_contact_allowed(authority(target.source()), false)
        .and(federation_contact_allowed(authority(&actor.uri), false))
        .and(not(federation_has_rule(accounts::host, "blocked")));
    let row = accounts::table
        .find(&actor.account_id)
        .filter(accounts::host.is_not_null())
        .filter(not(accounts::is_suspended))
        .filter(not(blocked_by_either(viewer)))
        .select((AccountRow::as_select(), allowed))
        .first::<(AccountRow, bool)>(conn)
        .await
        .optional()
        .map_err(|_| RETRY)?;
    match row {
        Some((user, true)) => Ok(user),
        Some((_, false)) => Err(DENIED),
        None => Err(NOT_VISIBLE),
    }
}

async fn lookup(target: &Target, local: &Url, fixture_origins: &[String]) -> FlightResult {
    let mut conn = db::connection().await.map_err(|_| RETRY)?;
    // Close the race with a previous flight or another HTTP node publishing its result.
    if let Some(actor) = cached(&mut conn, target).await.map_err(|_| RETRY)? {
        verify_destination(&actor.uri, local, fixture_origins)?;
        return Ok(Arc::new(actor));
    }
    drop(conn);
    // Only the shared miss takes a network slot, never an individual waiter or a hit.
    let _permit = NETWORK_SLOTS.try_acquire().map_err(|_| BUSY)?;
    let client = network::client(fixture_origins)
        .map_err(|_| Failure(503, "연합 연결을 준비할 수 없습니다."))?;
    let mut webfinger_remaining = WEBFINGER_TIME;
    let discovered;
    let (uri, handle) = match target {
        Target::Url(uri) => (uri, None),
        Target::Handle(handle) => {
            let start = Instant::now();
            discovered = timeout(webfinger_remaining, handle.actor_url(&client))
                .await
                .map_err(|_| TIMED_OUT)?
                .map_err(webfinger_failure)?;
            webfinger_remaining = webfinger_remaining.saturating_sub(start.elapsed());
            (&discovered, Some(handle))
        }
    };
    verify_destination(uri, local, fixture_origins)?;
    if let Some(handle) = handle {
        if handle.origin.origin() == uri.origin() {
            // A fresh canonical document can finish a same-origin WebFinger lookup
            // without a second HTTP hop. Cross-origin aliases require actor-side proof.
            let mut conn = db::connection().await.map_err(|_| RETRY)?;
            if let Some(CachedActor { actor, name }) =
                cached_document(&mut conn, CacheKey::Url(uri))
                    .await
                    .map_err(|_| RETRY)?
            {
                if name.eq_ignore_ascii_case(&handle.name) {
                    remember_handle(&mut conn, handle, uri, &name)
                        .await
                        .map_err(|_| RETRY)?;
                    return Ok(Arc::new(actor));
                }
            }
        }
    }
    let mut budget = FetchBudget::default();
    let signer = InstanceActor::get()
        .await
        .map_err(|_| Failure(503, "인스턴스 서명 키를 사용할 수 없습니다."))?;
    let raw = budget
        .canonical(&client, uri, 0, signer)
        .await
        .map_err(|error| {
            if inbox::is_retryable(&error) {
                RETRY
            } else {
                BAD_ACTOR
            }
        })?;
    let person = Person::deserialize(&raw)
        .map_err(|_| Failure(400, "원격 actor 형식이 올바르지 않습니다."))?;
    verify_person(&person, uri).map_err(|_| BAD_ACTOR)?;
    if let Some(handle) = handle {
        if !person.preferred_username.eq_ignore_ascii_case(&handle.name) {
            return Err(Failure(
                400,
                "계정 주소와 원격 프로필 이름이 일치하지 않습니다.",
            ));
        }
        if handle.origin.origin() != uri.origin() && !handle.claimed_by(&raw) {
            timeout(
                webfinger_remaining,
                handle.confirm_alias(&client, uri, &person.preferred_username),
            )
            .await
            .map_err(|_| TIMED_OUT)?
            .map_err(|error| match webfinger_failure(error) {
                DENIED => DENIED,
                RETRY => RETRY,
                _ => Failure(400, "원격 서버에서 계정 주소를 확인하지 못했습니다."),
            })?;
        }
    }
    let actor = persist(
        &raw,
        uri,
        handle.map(|h| (h, person.preferred_username.as_str())),
    )
    .await
    .map_err(|_| Failure(503, "원격 계정을 저장할 수 없습니다."))?;
    if let Err(error) = featured::refresh(&raw, &actor, true, &client, &mut budget, signer).await {
        tracing::debug!(
            retryable = inbox::is_retryable(&error),
            "remote pins were not refreshed"
        );
    }
    Ok(Arc::new(ActorIdentity {
        account_id: actor.account_id,
        uri: actor.uri,
    }))
}

fn webfinger_failure(error: anyhow::Error) -> Failure {
    match error.downcast_ref::<WebFingerFailure>() {
        Some(WebFingerFailure::NotFound) => Failure(404, "원래 서버에서 계정을 찾을 수 없습니다."),
        Some(WebFingerFailure::Denied) => DENIED,
        None if inbox::is_retryable(&error) => RETRY,
        None => BAD_ADDRESS,
    }
}

async fn persist(
    raw: &serde_json::Value,
    uri: &Url,
    handle: Option<(&Handle, &str)>,
) -> anyhow::Result<super::FederatedActor> {
    let mut conn = db::connection().await.map_err(|_| inbox::Retryable)?;
    conn.transaction(async |conn| {
        let actor = store_person_in(conn, raw, uri).await?;
        if let Some((handle, verified_name)) = handle {
            remember_handle(conn, handle, &actor.uri, verified_name).await?;
        }
        Ok(actor)
    })
    .await
}

async fn remember_handle(
    conn: &mut AsyncPgConnection,
    handle: &Handle,
    actor_uri: &Url,
    actor_name: &str,
) -> QueryResult<usize> {
    diesel::insert_into(handles::table)
        .values((
            handles::handle_key.eq(handle_key(handle)),
            handles::actor_uri.eq(actor_uri.as_str()),
            handles::actor_name.eq(actor_name),
        ))
        .on_conflict(handles::handle_key)
        .do_update()
        .set((
            handles::actor_uri.eq(excluded(handles::actor_uri)),
            handles::actor_name.eq(excluded(handles::actor_name)),
            handles::verified_at.eq(now),
        ))
        .execute(conn)
        .await
}

pub(super) async fn expire_handles(conn: &mut AsyncPgConnection) -> QueryResult<usize> {
    let old = diesel::alias!(handles as expired_lookup);
    let expired = old
        .select(old.field(handles::handle_key))
        .filter(
            old.field(handles::verified_at)
                .le(now.into_sql::<Timestamptz>() - FRESH_HOURS.hours()),
        )
        .order(old.field(handles::verified_at))
        .limit(256)
        .for_update()
        .skip_locked();
    diesel::delete(handles::table.filter(handles::handle_key.eq_any(expired)))
        .execute(conn)
        .await
}

#[cfg(test)]
mod tests;
