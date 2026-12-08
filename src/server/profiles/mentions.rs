use crate::models::mentions::{MentionAccount, MentionMedia, MentionTargets};
use crate::server::federation::{actor, site_profile};
use diesel::prelude::*;
use diesel::sql_types::{Array, Nullable, Text};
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
        let mut remote_avatars = actor::cached_avatar_urls(conn, viewer, &remote_ids).await?;
        let accounts = rows
            .into_iter()
            .map(|row| {
                let (handle, avatar_url) = match row.host {
                    Some(host) => (
                        format!("{}@{host}", row.username),
                        remote_avatars.remove(&row.id),
                    ),
                    None => (
                        row.username,
                        row.avatar_media_id
                            .map(|id| format!("/media/{id}?local=true")),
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

#[derive(QueryableByName)]
struct MentionRow {
    #[diesel(sql_type = Text)]
    requested: String,
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    username: String,
    #[diesel(sql_type = Nullable<Text>)]
    host: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    avatar_media_id: Option<String>,
}

async fn mention_accounts(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    handles: BTreeSet<&str>,
) -> QueryResult<Vec<MentionRow>> {
    if handles.is_empty() {
        return Ok(Vec::new());
    }

    // Match the profile lookup's exact-then-unambiguous-folded identity rule
    // before visibility, so a hidden exact account cannot be impersonated.
    #[expect(
        clippy::disallowed_methods,
        reason = "the bound handle relation needs a lateral exact-then-folded lookup before applying visibility"
    )]
    let rows = diesel::sql_query(
        "SELECT wanted.handle AS requested, a.id, a.username, a.host, a.avatar_media_id
         FROM (
             SELECT handle, split_part(handle, '@', 1) AS username,
                    nullif(split_part(handle, '@', 2), '') AS host
             FROM unnest($1::text[]) AS handles(handle)
         ) wanted

         CROSS JOIN LATERAL (
             SELECT candidates.*, count(*) OVER () AS matches FROM (
                 SELECT id, username, host, avatar_media_id, is_suspended FROM accounts
                 WHERE wanted.host IS NULL AND host IS NULL AND username = lower(wanted.username)
                 UNION ALL
                 (SELECT id, username, host, avatar_media_id, is_suspended FROM accounts
                  WHERE wanted.host IS NOT NULL AND host = wanted.host
                    AND lower(username) = lower(wanted.username)
                  ORDER BY (username = wanted.username) DESC LIMIT 2)
             ) candidates
             ORDER BY (candidates.username = wanted.username) DESC LIMIT 1
         ) a

         WHERE (a.matches = 1 OR a.username = wanted.username)
           AND NOT a.is_suspended AND NOT federation_has_rule(a.host, 'blocked')
           AND ($2::text IS NOT NULL OR NOT EXISTS (
               SELECT 1 FROM site_settings WHERE guest_content = 'none'
                   OR (guest_content = 'local' AND a.host IS NOT NULL)))
           AND NOT EXISTS (SELECT 1 FROM blocks WHERE (blocker_id = a.id AND blocked_id = $2)
                   OR (blocked_id = a.id AND blocker_id = $2))",
    )
    .bind::<Array<Text>, _>(handles.into_iter().collect::<Vec<_>>())
    .bind::<Nullable<Text>, _>(viewer)
    .load(conn)
    .await?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{
        db,
        schema::{accounts, blocks, site_settings},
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

        let handles = BTreeSet::from([
            "mention_local",
            "missing",
            "Case@mention.example",
            "case@mention.example",
            "CASE@mention.example",
            "blocked@mention.example",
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
    }
}
