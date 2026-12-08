use crate::models::mentions::{MentionAccount, MentionMedia, MentionTargets};
use crate::server::federation::{actor, site_profile};
use crate::server::{
    note_access::profile_media_visible,
    schema::{accounts, blocks, site_settings},
    sql::lower,
};
use diesel::dsl::{case_when, exists, not};
use diesel::pg::Pg;
use diesel::prelude::*;
use diesel::query_builder::{AstPass, Query, QueryFragment, QueryId};
use diesel::sql_types::{Array, Text};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use std::collections::{BTreeSet, HashMap, HashSet};

pub(in crate::server) struct MentionBatch {
    accounts: HashMap<String, MentionAccount>,
    sites: HashSet<String>,
}

impl MentionBatch {
    pub async fn load<'a>(
        conn: &mut AsyncPgConnection,
        viewer: Option<&str>,
        targets: impl IntoIterator<Item = &'a MentionTargets>,
    ) -> QueryResult<Self> {
        let mut handles = BTreeSet::new();
        let mut hosts = BTreeSet::new();
        for target in targets {
            handles.extend(target.accounts.values().map(String::as_str));
            hosts.extend(target.hosts.iter().map(String::as_str));
        }

        let rows = mention_accounts(conn, viewer, handles).await?;
        let remote_ids: Vec<_> = rows
            .iter()
            .filter(|row| row.host.is_some())
            .map(|row| row.id.as_str())
            .collect();
        let remote_avatars = actor::cached_avatar_urls(conn, viewer, &remote_ids).await?;
        let accounts = rows
            .into_iter()
            .map(|row| {
                let (handle, avatar_url) = match row.host {
                    Some(host) => (
                        format!("{}@{host}", row.username),
                        remote_avatars.get(&row.id).cloned(),
                    ),
                    None => (
                        row.username,
                        row.avatar_media_id
                            .as_deref()
                            .map(super::super::accounts::media_url),
                    ),
                };
                (row.requested, MentionAccount { handle, avatar_url })
            })
            .collect();
        let sites =
            site_profile::cached_icon_hosts(conn, &hosts.into_iter().collect::<Vec<_>>()).await?;
        Ok(Self { accounts, sites })
    }

    pub fn for_targets(&self, targets: MentionTargets) -> MentionMedia {
        MentionMedia {
            accounts: targets
                .accounts
                .into_iter()
                .filter_map(|(key, handle)| Some((key, self.accounts.get(&handle)?.clone())))
                .collect(),
            site_icons: targets
                .hosts
                .into_iter()
                .filter(|host| self.sites.contains(host))
                .collect(),
        }
    }
}

#[derive(Queryable)]
struct MentionRow {
    requested: String,
    id: String,
    username: String,
    host: Option<String>,
    avatar_media_id: Option<String>,
}

diesel::table! {
    mention_handles (requested) {
        requested -> Text,
        username -> Text,
        host -> Nullable<Text>,
    }
}
diesel::allow_tables_to_appear_in_same_query!(mention_handles, accounts);
diesel::allow_tables_to_appear_in_same_query!(mention_handles, blocks);
diesel::allow_tables_to_appear_in_same_query!(mention_handles, site_settings);

#[derive(QueryId)]
struct WithMentionHandles<H, Q> {
    handles: H,
    query: Q,
}

impl<H, Q: Query> Query for WithMentionHandles<H, Q> {
    type SqlType = Q::SqlType;
}

impl<H: QueryFragment<Pg>, Q: QueryFragment<Pg>> QueryFragment<Pg> for WithMentionHandles<H, Q> {
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, Pg>) -> QueryResult<()> {
        // Diesel has no FROM unnest(array) source. Only the input relation is handwritten.
        out.push_sql(concat!(
            "WITH mention_handles(requested, username, host) AS (",
            "SELECT h, split_part(h,'@',1), nullif(split_part(h,'@',2),'') FROM unnest("
        ));
        self.handles.walk_ast(out.reborrow())?;
        out.push_sql("::text[]) AS input(h)) ");
        self.query.walk_ast(out)
    }
}

async fn mention_accounts(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    handles: BTreeSet<&str>,
) -> QueryResult<Vec<MentionRow>> {
    if handles.is_empty() {
        return Ok(Vec::new());
    }

    use mention_handles as wanted;
    let candidate = diesel::alias!(crate::server::schema::accounts as candidate);
    let host = candidate.field(accounts::host);
    let name = candidate.field(accounts::username);
    let id = candidate.field(accounts::id);
    let local = candidate
        .filter(host.is_null())
        .filter(name.eq(lower(wanted::username)));
    let remote = candidate.filter(host.eq(wanted::host));
    // Match both keys of accounts_reply_handle_lookup without relaxing host equality.
    let folded = remote
        .filter(lower(name).eq(lower(wanted::username)))
        .filter(lower(host.assume_not_null()).eq(lower(wanted::host.assume_not_null())));

    // Two folded hits are enough to require an exact spelling, even if one is hidden.
    let identity = case_when(wanted::host.is_null(), local.select(id).single_value())
        .when(
            not(exists(folded.offset(1))),
            folded.select(id).single_value(),
        )
        .otherwise(
            remote
                .filter(name.eq(wanted::username))
                .select(id)
                .single_value(),
        );
    let query = wanted::table
        .inner_join(accounts::table.on(accounts::id.nullable().eq(identity)))
        .filter(profile_media_visible(viewer))
        .select((
            wanted::requested,
            accounts::id,
            accounts::username,
            accounts::host,
            accounts::avatar_media_id,
        ));

    WithMentionHandles {
        handles: handles
            .into_iter()
            .collect::<Vec<_>>()
            .into_sql::<Array<Text>>(),
        query,
    }
    .load(conn)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{
        db,
        schema::{accounts, blocks, federation_domain_rules, site_settings},
    };
    use diesel_async::AsyncConnection;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn mention_lookup_prefers_exact_and_hides_unavailable_accounts() {
        let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(database.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&database).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        diesel::insert_into(accounts::table)
            .values(
                [
                    ("mention_reader", "mention_reader", None, false),
                    ("mention_local", "mention_local", None, false),
                    ("mention_exact", "Case", Some("mention.example"), false),
                    ("mention_hidden", "case", Some("mention.example"), true),
                    ("mention_blocked", "Blocked", Some("mention.example"), false),
                    ("mention_unique", "Unique", Some("mention.example"), false),
                    ("mention_blocker", "Blocker", Some("mention.example"), false),
                    ("mention_other", "Unique", Some("other.example"), false),
                ]
                .map(|(id, name, host, suspended)| {
                    (
                        accounts::id.eq(id),
                        accounts::username.eq(name),
                        accounts::display_name.eq(name),
                        accounts::host.eq(host),
                        accounts::is_suspended.eq(suspended),
                        accounts::password_hash.eq("!"),
                    )
                }),
            )
            .execute(&mut conn)
            .await
            .unwrap();

        diesel::insert_into(blocks::table)
            .values((
                blocks::blocker_id.eq("mention_blocked"),
                blocks::blocked_id.eq("mention_reader"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(blocks::table)
            .values((
                blocks::blocker_id.eq("mention_reader"),
                blocks::blocked_id.eq("mention_blocker"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(federation_domain_rules::table)
            .values((
                federation_domain_rules::rule.eq("blocked"),
                federation_domain_rules::host.eq("other.example"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();

        let handles = BTreeSet::from([
            "mention_local",
            "missing",
            "Case@mention.example",
            "case@mention.example",
            "CASE@mention.example",
            "blocked@mention.example",
            "blocker@mention.example",
            "unique@other.example",
            "Unique@mention.example",
            "unique@mention.example",
            "unique@another.example",
        ]);
        let found = mention_accounts(&mut conn, Some("mention_reader"), handles.clone())
            .await
            .unwrap()
            .into_iter()
            .map(|row| (row.requested, row.username))
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(
            found,
            std::collections::BTreeMap::from([
                ("mention_local".into(), "mention_local".into()),
                ("Case@mention.example".into(), "Case".into()),
                ("unique@mention.example".into(), "Unique".into()),
                ("Unique@mention.example".into(), "Unique".into()),
            ]),
        );

        diesel::update(site_settings::table.filter(site_settings::id))
            .set(site_settings::guest_content.eq("local"))
            .execute(&mut conn)
            .await
            .unwrap();
        let guest = mention_accounts(&mut conn, None, handles).await.unwrap();
        assert_eq!(
            guest
                .iter()
                .map(|row| row.requested.as_str())
                .collect::<Vec<_>>(),
            ["mention_local"],
        );
        diesel::update(site_settings::table.filter(site_settings::id))
            .set(site_settings::guest_content.eq("none"))
            .execute(&mut conn)
            .await
            .unwrap();
        let local = BTreeSet::from(["MENTION_LOCAL"]);
        assert!(mention_accounts(&mut conn, None, local.clone())
            .await
            .unwrap()
            .is_empty());
        let signed_in = mention_accounts(&mut conn, Some("mention_reader"), local)
            .await
            .unwrap();
        assert_eq!(signed_in[0].id, "mention_local");
    }
}
