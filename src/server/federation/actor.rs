use super::{db, identity, public_key};
use anyhow::{anyhow, ensure};
use diesel::{
    prelude::*,
    sql_types::{Jsonb, Nullable, Text},
};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct FederatedActor {
    pub account_id: String,
    pub uri: Url,
    pub inbox: Url,
    pub followers: Option<Url>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub id: Url,
    #[serde(rename = "type")]
    pub kind: String,
    pub preferred_username: String,
    pub inbox: Url,
    pub public_key: PublicKey,
    #[serde(default)]
    pub followers: Option<Url>,
    #[serde(default)]
    pub endpoints: Option<Endpoints>,
    #[serde(default)]
    pub name: Option<String>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicKey {
    pub id: String,
    pub owner: Url,
    pub public_key_pem: String,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoints {
    pub shared_inbox: Option<Url>,
}

#[derive(QueryableByName)]
struct RemoteRow {
    #[diesel(sql_type = Text)]
    account_id: String,
    #[diesel(sql_type = Text)]
    actor_uri: String,
    #[diesel(sql_type = Text)]
    inbox_uri: String,
    #[diesel(sql_type = Nullable<Text>)]
    followers_uri: Option<String>,
}
impl TryFrom<RemoteRow> for FederatedActor {
    type Error = anyhow::Error;
    fn try_from(r: RemoteRow) -> Result<Self, Self::Error> {
        Ok(Self {
            account_id: r.account_id,
            uri: r.actor_uri.parse()?,
            inbox: r.inbox_uri.parse()?,
            followers: r.followers_uri.map(|s| s.parse()).transpose()?,
        })
    }
}

async fn find_remote_with(
    conn: &mut AsyncPgConnection,
    uri: &Url,
) -> anyhow::Result<Option<FederatedActor>> {
    let row = diesel::sql_query("SELECT f.account_id, f.actor_uri, f.inbox_uri, f.followers_uri FROM federation_actors f JOIN accounts a ON a.id = f.account_id WHERE f.actor_uri = $1 AND a.host IS NOT NULL")
        .bind::<Text,_>(uri.as_str()).get_result::<RemoteRow>(conn).await.optional()?;
    row.map(TryInto::try_into).transpose()
}

pub fn verify_person(person: &Person, expected: &Url) -> anyhow::Result<()> {
    ensure!(
        person.id == *expected,
        "actor id does not match fetched URL"
    );
    ensure!(
        matches!(
            person.kind.as_str(),
            "Person" | "Service" | "Application" | "Group" | "Organization"
        ),
        "unsupported actor type"
    );
    ensure!(
        person.public_key.owner == person.id,
        "actor key owner differs from actor"
    );
    let key_id = Url::parse(&person.public_key.id)?;
    ensure!(
        key_id.scheme() == person.id.scheme()
            && key_id.host_str() == person.id.host_str()
            && key_id.port_or_known_default() == person.id.port_or_known_default(),
        "key is not on actor origin"
    );

    ensure!(
        !person.preferred_username.is_empty()
            && person.preferred_username.chars().count() <= 64
            && !person.preferred_username.contains('@'),
        "invalid actor username"
    );
    ensure!(
        person.public_key.public_key_pem.len() <= 16384,
        "actor key too large"
    );
    Ok(())
}
pub(super) async fn lock_person(conn: &mut AsyncPgConnection, uri: &str) -> anyhow::Result<()> {
    diesel::sql_query("SELECT pg_advisory_xact_lock(hashtextextended($1, 48112057))")
        .bind::<Text, _>(uri)
        .execute(conn)
        .await?;
    Ok(())
}
pub(crate) async fn store_person_in(
    conn: &mut AsyncPgConnection,
    raw: serde_json::Value,
    expected: &Url,
) -> anyhow::Result<FederatedActor> {
    super::context::validate(&raw)?;
    let person: Person = serde_json::from_value(raw.clone())?;
    verify_person(&person, expected)?;
    ensure!(
        serde_json::to_vec(&raw)?.len() <= 204_800,
        "actor document too large"
    );

    let uri = person.id.to_string();
    let host = match person.id.port() {
        Some(p) => format!(
            "{}:{p}",
            person
                .id
                .host_str()
                .ok_or_else(|| anyhow!("actor lacks host"))?
        ),
        None => person
            .id
            .host_str()
            .ok_or_else(|| anyhow!("actor lacks host"))?
            .to_owned(),
    };

    let inbox = person.inbox.to_string();
    let followers = person.followers.as_ref().map(Url::to_string);
    let shared = person
        .endpoints
        .as_ref()
        .and_then(|e| e.shared_inbox.as_ref())
        .map(Url::to_string);
    let username = person.preferred_username.clone();
    let display = person.name.clone().unwrap_or_else(|| username.clone());
    #[derive(QueryableByName)]
    struct Id {
        #[diesel(sql_type=Text)]
        account_id: String,
    }

    lock_person(conn, &uri).await?;
    let existing = diesel::sql_query(
        "SELECT account_id FROM federation_actors WHERE actor_uri = $1 FOR UPDATE",
    )
    .bind::<Text, _>(&uri)
    .get_result::<Id>(conn)
    .await
    .optional()?;
    let id = if let Some(existing) = existing {
        existing.account_id
    } else {
        let id = Uuid::now_v7().to_string();
        diesel::sql_query("INSERT INTO accounts (id, username, host, display_name, password_hash) VALUES ($1, $2, $3, $4, '!')")
                    .bind::<Text,_>(&id).bind::<Text,_>(&username).bind::<Text,_>(&host).bind::<Text,_>(&display).execute(conn).await?;
        id
    };
    diesel::sql_query("INSERT INTO federation_actors (account_id, actor_uri, inbox_uri, shared_inbox_uri, public_key_id, public_key, followers_uri, raw_json) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT (account_id) DO UPDATE SET inbox_uri=EXCLUDED.inbox_uri, shared_inbox_uri=EXCLUDED.shared_inbox_uri, public_key_id=EXCLUDED.public_key_id, public_key=EXCLUDED.public_key, followers_uri=EXCLUDED.followers_uri, raw_json=EXCLUDED.raw_json, fetched_at=now() WHERE federation_actors.actor_uri=EXCLUDED.actor_uri")
                .bind::<Text,_>(&id).bind::<Text,_>(&uri).bind::<Text,_>(&inbox).bind::<Nullable<Text>,_>(&shared)
                .bind::<Text,_>(&person.public_key.id).bind::<Text,_>(&person.public_key.public_key_pem).bind::<Nullable<Text>,_>(&followers).bind::<Jsonb,_>(&raw).execute(conn).await?;
    diesel::sql_query("INSERT INTO federation_site_profiles (host) VALUES ($1)
        ON CONFLICT (host) DO UPDATE SET pending=true
        WHERE NOT federation_site_profiles.pending AND federation_site_profiles.next_attempt <= now()")
        .bind::<Text, _>(&host).execute(conn).await?;
    find_remote_with(conn, &person.id)
        .await?
        .ok_or_else(|| anyhow!("actor was not saved"))
}

pub async fn store_person(
    raw: serde_json::Value,
    expected: &Url,
) -> anyhow::Result<FederatedActor> {
    let mut conn = db::connection()
        .await
        .map_err(|_| anyhow!(super::inbox::Retryable))?;
    let expected = expected.clone();
    (*conn)
        .transaction::<FederatedActor, anyhow::Error, _>(async move |conn| {
            store_person_in(conn, raw, &expected).await
        })
        .await
}

pub(super) struct LocalSigningKey {
    pub id: String,
    pub private_pem: String,
}

pub(super) async fn local_signing_key(account_id: &str) -> anyhow::Result<LocalSigningKey> {
    #[derive(QueryableByName)]
    struct LocalRow {
        #[diesel(sql_type=Text)]
        private_key: String,
    }
    public_key(account_id)
        .await
        .map_err(|e| anyhow!("actor key unavailable: {e}"))?;
    let mut conn = db::connection().await.map_err(|e| anyhow!(e.to_string()))?;
    let row = diesel::sql_query("SELECT k.private_key FROM accounts a JOIN federation_local_keys k ON k.account_id=a.id WHERE a.id=$1 AND a.host IS NULL")
        .bind::<Text,_>(account_id).get_result::<LocalRow>(&mut conn).await?;
    let address = identity::actor(&mut conn, account_id).await?;
    Ok(LocalSigningKey {
        id: address.key,
        private_pem: row.private_key,
    })
}

/// Resolve a canonical actor URL for a signed-in local account.
pub async fn resolve_remote_actor(
    url: String,
) -> Result<crate::models::Account, dioxus::prelude::ServerFnError> {
    let user = super::super::auth::mutation_user().await?;
    resolve_remote_actor_as(url, user).await
}
pub async fn resolve_remote_actor_as(
    url: String,
    user: db::UserRow,
) -> Result<crate::models::Account, dioxus::prelude::ServerFnError> {
    use super::super::{
        auth,
        schema::{accounts, follows},
    };
    auth::ensure_local_actor(&user)?;
    if !super::super::config().federation_enabled {
        return Err(auth::error(503, "연합이 비활성화되어 있습니다."));
    }
    if url.len() > 2048 {
        return Err(auth::error(400, "원격 계정 주소가 너무 깁니다."));
    }

    static RESOLVE_LIMIT: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    let _permit = RESOLVE_LIMIT
        .get_or_init(|| tokio::sync::Semaphore::new(8))
        .try_acquire()
        .map_err(|_| {
            auth::error(
                503,
                "원격 계정 조회가 많습니다. 잠시 후 다시 시도해 주세요.",
            )
         })?;

    let client = super::network::client(&super::super::config().federation_test_origins)
        .map_err(|_| auth::error(503, "연합 연결을 준비할 수 없습니다."))?;
    let (uri, expected_name) = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        super::discovery::actor_url(&url, &client),
    )
    .await
    .map_err(|_| auth::error(503, "원격 계정 조회 시간이 초과되었습니다."))?
    .map_err(|_| auth::error(400, "원격 계정 주소를 확인할 수 없습니다."))?;

    let local = Url::parse(&super::origin())
        .map_err(|_| auth::error(500, "서버 주소가 올바르지 않습니다."))?;
    if uri.origin() == local.origin() || uri.fragment().is_some() {
        return Err(auth::error(400, "원격 actor 주소가 필요합니다."));
    }

    let mut budget = super::fetch::FetchBudget::default();
    let signer = super::instance::InstanceActor::get()
        .await
        .map_err(|_| auth::error(503, "인스턴스 서명 키를 사용할 수 없습니다."))?;
    let raw = budget
        .canonical(&client, &uri, 0, signer)
        .await
        .map_err(|e| {
            if super::inbox::is_retryable(&e) {
                auth::error(503, "원격 계정 조회를 다시 시도해 주세요.")
            } else {
                auth::error(400, "원격 actor를 확인할 수 없습니다.")
            }
         })?;

    let person: Person = serde_json::from_value(raw.clone())
        .map_err(|_| auth::error(400, "원격 actor 형식이 올바르지 않습니다."))?;
    if expected_name.is_some_and(|name| !person.preferred_username.eq_ignore_ascii_case(&name)) {
        return Err(auth::error(
            400,
            "계정 주소와 원격 프로필 이름이 일치하지 않습니다.",
        ));
    }
    verify_person(&person, &uri)
        .map_err(|_| auth::error(400, "원격 actor를 확인할 수 없습니다."))?;
    let actor = store_person(raw, &uri)
        .await
        .map_err(|_| auth::error(503, "원격 계정을 저장할 수 없습니다."))?;
    let mut conn = db::connection().await?;
    let row = accounts::table
        .find(&actor.account_id)
        .select(db::UserRow::as_select())
        .first::<db::UserRow>(&mut conn)
        .await
        .map_err(db::internal)?;
    let following = diesel::select(diesel::dsl::exists(
        follows::table.find((&user.id, &actor.account_id)),
    ))
    .get_result::<bool>(&mut conn)
    .await
    .map_err(db::internal)?;
    Ok(row.account(following))
}
