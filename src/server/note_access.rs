use super::{
    auth, db,
    note_row::NoteRow,
    schema::{accounts, blocks, follows, misskey_note_recipients, notes, site_settings},
    sql::federation_has_rule,
};
use crate::models::note::Visibility;
use diesel::{
    dsl::{exists, not},
    pg::Pg,
    prelude::*,
    sql_types::Bool,
};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use dioxus::prelude::ServerFnError;

pub(super) fn visibility_name(value: Visibility) -> &'static str {
    match value {
        Visibility::Public => "public",
        Visibility::Home => "home",
        Visibility::Followers => "followers",
        Visibility::Specified => "specified",
    }
}
pub(super) fn parse_visibility(value: &str) -> Visibility {
    match value {
        "home" => Visibility::Home,
        "followers" => Visibility::Followers,
        "specified" => Visibility::Specified,
        _ => Visibility::Public,
    }
}

#[diesel::dsl::auto_type]
pub(super) fn guest_profile_visible() -> _ {
    not(exists(
        site_settings::table.filter(site_settings::guest_content.eq("none")),
    ))
    .and(accounts::host.is_null().or(not(exists(
        site_settings::table.filter(site_settings::guest_content.eq("local")),
    ))))
}

#[diesel::dsl::auto_type]
pub(super) fn profile_media_visible<'a>(viewer: Option<&'a str>) -> _ {
    let signed_in: diesel::dsl::AsExprOf<bool, Bool> = viewer.is_some().into_sql::<Bool>();
    let blocked = blocks::table.filter(
        blocks::blocker_id
            .nullable()
            .eq(viewer)
            .and(blocks::blocked_id.eq(accounts::id))
            .or(blocks::blocker_id
                .eq(accounts::id)
                .and(blocks::blocked_id.nullable().eq(viewer))),
    );
    not(accounts::is_suspended)
        .and(not(federation_has_rule(accounts::host, "blocked")))
        .and(guest_profile_visible().or(signed_in))
        .and(not(exists(blocked)))
}

pub(super) fn visible_to(
    viewer_id: Option<&str>,
) -> Box<dyn BoxableExpression<notes::table, Pg, SqlType = diesel::sql_types::Bool>> {
    let mut authors = accounts::table
        .filter(diesel::dsl::not(federation_has_rule(
            accounts::host,
            "blocked",
        )))
        .filter(accounts::is_suspended.eq(false))
        .into_boxed();
    if viewer_id.is_none() {
        authors = authors.filter(guest_profile_visible());
    }

    let viewer = viewer_id.unwrap_or_default().to_owned();
    let blocked = blocks::table
        .filter(blocks::blocker_id.eq(viewer.clone()))
        .select(blocks::blocked_id);
    let blocked_by = blocks::table
        .filter(blocks::blocked_id.eq(viewer.clone()))
        .select(blocks::blocker_id);

    Box::new(
        notes::deleted_at
            .is_null()
            .and(notes::author_id.eq_any(authors.select(accounts::id)))
            .and(notes::author_id.ne_all(blocked))
            .and(notes::author_id.ne_all(blocked_by))
            .and(
                notes::visibility
                    .eq_any(["public", "home"])
                    .or(notes::author_id.eq(viewer.clone()))
                    .or(notes::visibility
                        .eq_any(["followers", "specified"])
                        .and(exists(
                            misskey_note_recipients::table.filter(
                                misskey_note_recipients::note_id
                                    .eq(notes::id)
                                    .and(misskey_note_recipients::account_id.eq(viewer.clone())),
                            ),
                        )))
                    .or(notes::visibility.eq("followers").and(
                        notes::audience_id
                            .eq(viewer.clone())
                            .or(notes::audience_id.eq_any(
                                follows::table
                                    .filter(follows::follower_id.eq(viewer))
                                    .select(follows::followee_id),
                            )),
                    )),
            ),
    )
}

pub(super) fn visible_notes(viewer_id: Option<&str>) -> notes::BoxedQuery<'static, Pg> {
    notes::table.filter(visible_to(viewer_id)).into_boxed()
}

pub async fn can_view_note(viewer_id: Option<&str>, id: &str) -> Result<bool, ServerFnError> {
    let mut conn = db::connection().await?;
    can_view_note_with(&mut conn, viewer_id, id).await
}

pub(super) async fn can_view_note_with(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    id: &str,
) -> Result<bool, ServerFnError> {
    diesel::select(exists(
        visible_notes(viewer).filter(notes::id.eq(id.to_owned())),
    ))
    .get_result(conn)
    .await
    .map_err(db::internal)
}

pub(super) async fn visible_row(
    conn: &mut AsyncPgConnection,
    viewer: Option<&str>,
    id: &str,
) -> Result<NoteRow, ServerFnError> {
    visible_notes(viewer)
        .filter(notes::id.eq(id.to_owned()))
        .select(NoteRow::as_select())
        .first(conn)
        .await
        .optional()
        .map_err(db::internal)?
        .ok_or_else(|| auth::error(404, "이 글을 찾을 수 없거나 볼 수 없습니다."))
}
