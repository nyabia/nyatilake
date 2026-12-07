use crate::server::{
    feeds::PAGE_SIZE,
    note_access::{can_view_note_with, guest_profile_visible, visible_notes},
};
use crate::{
    models::note::ReactionParticipantPage,
    server::{
        accounts::UserRow,
        auth, db, emojis, federation,
        schema::{accounts, follows, notes, reactions},
        sql::federation_has_rule,
    },
};
use diesel::{
    dsl::{exists, not},
    prelude::*,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub(crate) async fn list(
    note_id: String,
    emoji: String,
    before: Option<String>,
) -> Result<ReactionParticipantPage, ServerFnError> {
    let viewer = auth::current_user().await?;
    let mut conn = db::connection().await?;
    page(
        &mut conn,
        &note_id,
        &emoji,
        before.as_deref(),
        viewer.as_ref().map(|user| user.id.as_str()),
    )
    .await
}

async fn page(
    conn: &mut AsyncPgConnection,
    note_id: &str,
    emoji: &str,
    before: Option<&str>,
    viewer: Option<&str>,
) -> Result<ReactionParticipantPage, ServerFnError> {
    if !(1..=64).contains(&note_id.len()) || !(1..=1024).contains(&emoji.len()) {
        return Err(auth::error(
            400,
            "글 또는 리액션 식별자가 올바르지 않습니다.",
        ));
    }
    if before.is_some_and(|id| !(1..=64).contains(&id.len())) {
        return Err(auth::error(400, "페이지 위치가 올바르지 않습니다."));
    }

    // Gate the projection in the query itself, including on later pages. The
    // current-reaction table drops Undo rows, and a key includes its full host.
    let visible = visible_notes(viewer).filter(notes::id.eq(note_id.to_owned()));
    let following = exists(
        follows::table.filter(
            follows::follower_id
                .eq(viewer.unwrap_or_default())
                .and(follows::followee_id.eq(accounts::id)),
        ),
    );
    let mut query = reactions::table
        .inner_join(accounts::table)
        .filter(reactions::note_id.eq(note_id))
        .filter(reactions::note_id.eq_any(visible.select(notes::id)))
        .filter(reactions::emoji.eq(emoji))
        .filter(not(accounts::is_suspended))
        .filter(not(federation_has_rule(accounts::host, "blocked")))
        .into_boxed();
    if viewer.is_none() {
        query = query.filter(guest_profile_visible());
    }
    if let Some(before) = before {
        query = query.filter(reactions::account_id.lt(before));
    }
    let mut rows = query
        .order(reactions::account_id.desc())
        .limit(PAGE_SIZE + 1)
        .select((UserRow::as_select(), following))
        .load::<(UserRow, bool)>(conn)
        .await
        .map_err(db::internal)?;
    if rows.is_empty() {
        if !can_view_note_with(conn, viewer, note_id).await? {
            return Err(auth::error(404, "이 글을 찾을 수 없거나 볼 수 없습니다."));
        }
        return Ok(ReactionParticipantPage::default());
    }
    let more = rows.len() > PAGE_SIZE as usize;
    rows.truncate(PAGE_SIZE as usize);
    let mut items: Vec<_> = rows
        .into_iter()
        .map(|(user, following)| user.account(following))
        .collect();
    let next_cursor = items
        .last()
        .filter(|_| more)
        .map(|account| account.id.clone());
    emojis::name::apply(conn, &mut items)
        .await
        .map_err(db::internal)?;
    federation::actor::apply_remote_avatars(conn, viewer, &mut items).await;
    Ok(ReactionParticipantPage { items, next_cursor })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::schema::misskey_note_recipients as recipients;
    use diesel_async::AsyncConnection;

    #[tokio::test]
    #[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL"]
    async fn reaction_pages_respect_visibility_current_rows_and_exact_tokens() {
        let url = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
        db::migrate(url.clone(), None).await.unwrap();
        let mut conn = AsyncPgConnection::establish(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();

        let reactor_ids: Vec<_> = (0..=PAGE_SIZE)
            .map(|n| format!("rp_reactor_{n:02}"))
            .collect();
        let extra = [
            ("rp_author", None),
            ("rp_viewer", None),
            ("rp_outsider", None),
            ("rp_cancelled", None),
            ("rp_peer_one", Some("one.example")),
            ("rp_peer_two", Some("two.example")),
        ];
        let users: Vec<_> = reactor_ids
            .iter()
            .map(|id| (id.as_str(), None))
            .chain(extra)
            .map(|(id, host)| {
                (
                    accounts::id.eq(id),
                    accounts::username.eq(id),
                    accounts::display_name.eq(id),
                    accounts::password_hash.eq("!"),
                    accounts::host.eq(host),
                )
            })
            .collect();
        diesel::insert_into(accounts::table)
            .values(users)
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(notes::table)
            .values((
                notes::id.eq("rp_note"),
                notes::author_id.eq("rp_author"),
                notes::audience_id.eq("rp_author"),
                notes::text.eq("Participants"),
                notes::request_id.eq("rp_note"),
                notes::visibility.eq("followers"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::insert_into(recipients::table)
            .values((
                recipients::note_id.eq("rp_note"),
                recipients::account_id.eq("rp_viewer"),
            ))
            .execute(&mut conn)
            .await
            .unwrap();
        let reactions: Vec<_> = reactor_ids
            .iter()
            .map(|id| (id.as_str(), ":cat:"))
            .chain([
                ("rp_cancelled", ":cat:"),
                ("rp_peer_one", ":cat@one.example:"),
                ("rp_peer_two", ":cat@two.example:"),
            ])
            .map(|(id, emoji)| {
                (
                    reactions::note_id.eq("rp_note"),
                    reactions::account_id.eq(id),
                    reactions::emoji.eq(emoji),
                )
            })
            .collect();
        diesel::insert_into(reactions::table)
            .values(reactions)
            .execute(&mut conn)
            .await
            .unwrap();
        diesel::delete(reactions::table.find(("rp_note", "rp_cancelled")))
            .execute(&mut conn)
            .await
            .unwrap();

        let viewer = Some("rp_viewer");
        let first = page(&mut conn, "rp_note", ":cat:", None, viewer)
            .await
            .unwrap();
        let cursor = first.next_cursor.as_deref().unwrap();
        let last = page(&mut conn, "rp_note", ":cat:", Some(cursor), viewer)
            .await
            .unwrap();
        let ids: Vec<_> = first
            .items
            .iter()
            .chain(&last.items)
            .map(|account| account.id.as_str())
            .collect();
        assert_eq!(
            ids,
            reactor_ids
                .iter()
                .rev()
                .map(String::as_str)
                .collect::<Vec<_>>()
        );
        assert_eq!(first.items.len(), PAGE_SIZE as usize);
        assert!(last.next_cursor.is_none());
        for (token, handle) in [
            (":cat@one.example:", "rp_peer_one@one.example"),
            (":cat@two.example:", "rp_peer_two@two.example"),
        ] {
            let remote = page(&mut conn, "rp_note", token, None, viewer)
                .await
                .unwrap();
            assert_eq!(
                remote
                    .items
                    .iter()
                    .map(|account| account.handle())
                    .collect::<Vec<_>>(),
                [handle]
            );
        }
        for denied in [None, Some("rp_outsider")] {
            assert!(page(&mut conn, "rp_note", ":cat:", Some(cursor), denied)
                .await
                .is_err());
        }
    }
}
