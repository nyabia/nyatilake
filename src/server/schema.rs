diesel::table! {
    accounts (id) {
        id -> Text,
        username -> Text,
        display_name -> Text,
        bio -> Text,
        password_hash -> Text,
        is_admin -> Bool,
        display_mode -> Text,
        media_quota_bytes -> Nullable<BigInt>,
        created_at -> Timestamptz,
        host -> Nullable<Text>,
        is_suspended -> Bool,
        is_bot -> Bool,
        media_quota_unlimited -> Bool,
        avatar_media_id -> Nullable<Text>,
        banner_media_id -> Nullable<Text>,
    }
}
diesel::table! {
    sessions (token_hash) {
        token_hash -> Text,
        account_id -> Text,
        expires_at -> Timestamptz,
        created_at -> Timestamptz,
    }
}
diesel::table! {
    federation_follows (follower_id, followee_id) {
        follower_id -> Text,
        followee_id -> Text,
        follow_uri -> Nullable<Text>,
        state -> Text,
        with_replies -> Bool,
        request_id -> Text,
    }
}
diesel::table! {
    follows (follower_id, followee_id) {
        follower_id -> Text,
        followee_id -> Text,
        created_at -> Timestamptz,
        with_replies -> Bool,
    }
}
diesel::table! {
    notes (id) {
        id -> Text,
        author_id -> Text,
        audience_id -> Text,
        text -> Text,
        cw -> Nullable<Text>,
        visibility -> Text,
        reply_to -> Nullable<Text>,
        request_id -> Text,
        is_mfm -> Bool,
        misskey_id -> Nullable<Text>,
        renote_of -> Nullable<Text>,
        pure_renote -> Bool,
        allow_quotes -> Bool,
        created_at -> Timestamptz,
        deleted_at -> Nullable<Timestamptz>,
        version -> BigInt,
        local_author -> Bool,
        reference_only -> Bool,
    }
}
diesel::table! {
    media (id) {
        id -> Text,
        owner_id -> Text,
        storage_key -> Text,
        mime_type -> Text,
        size_bytes -> BigInt,
        width -> Nullable<Int4>,
        height -> Nullable<Int4>,
        sensitive -> Bool,
        alt -> Text,
        created_at -> Timestamptz,
        note_id -> Nullable<Text>,
    }
}
diesel::table! {
    reactions (note_id, account_id) {
        note_id -> Text,
        account_id -> Text,
        emoji -> Text,
        created_at -> Timestamptz,
    }
}
diesel::table! {
    notifications (id) {
        id -> Text,
        account_id -> Text,
        actor_id -> Text,
        kind -> Text,
        note_id -> Nullable<Text>,
        detail -> Text,
        created_at -> Timestamptz,
        read_at -> Nullable<Timestamptz>,
    }
}
diesel::table! {
    outbox (id) {
        id -> Text,
        event_type -> Text,
        object_id -> Text,
        object_version -> BigInt,
        payload -> Jsonb,
        created_at -> Timestamptz,
        delivered_at -> Nullable<Timestamptz>,
    }
}
diesel::joinable!(sessions -> accounts (account_id));
diesel::table! {
    note_mentions (note_id, account_id) {
        note_id -> Text,
        account_id -> Text,
    }
}
diesel::table! {
    blocks (blocker_id, blocked_id) {
        blocker_id -> Text,
        blocked_id -> Text,
        created_at -> Timestamptz,
    }
}
diesel::table! {
    renote_mutes (muter_id, muted_id) {
        muter_id -> Text,
        muted_id -> Text,
        created_at -> Timestamptz,
    }
}
diesel::table! {
    mutes (muter_id, muted_id) {
        muter_id -> Text,
        muted_id -> Text,
        created_at -> Timestamptz,
    }
}
diesel::table! {
    misskey_note_recipients (note_id, account_id) {
        note_id -> Text,
        account_id -> Text,
    }
}
diesel::table! {
    account_follow_policies (account_id) {
        account_id -> Text,
        approval_required -> Bool,
        public_followers -> Bool,
    }
}
diesel::table! {
    site_settings (id) {
        id -> Bool,
        name -> Text,
        description -> Text,
        software_url -> Nullable<Text>,
        rules -> Text,
        registration_open -> Bool,
        initial_setup -> Bool,
        terms -> Text,
        privacy -> Text,
        default_media_quota_bytes -> Nullable<BigInt>,
    }
}
diesel::allow_tables_to_appear_in_same_query!(misskey_note_recipients, notes);
diesel::allow_tables_to_appear_in_same_query!(misskey_note_recipients, accounts);
diesel::table! {
    bookmarks (account_id, note_id) {
        account_id -> Text,
        note_id -> Text,
        saved_id -> Text,
    }
}
diesel::joinable!(bookmarks -> notes (note_id));
diesel::allow_tables_to_appear_in_same_query!(bookmarks, misskey_note_recipients);
diesel::joinable!(notes -> accounts (author_id));
diesel::joinable!(media -> accounts (owner_id));
diesel::joinable!(media -> notes (note_id));
diesel::joinable!(reactions -> accounts (account_id));
diesel::joinable!(reactions -> notes (note_id));
diesel::joinable!(notifications -> notes (note_id));
diesel::allow_tables_to_appear_in_same_query!(
    accounts,
    bookmarks,
    sessions,
    follows,
    federation_follows,
    notes,
    media,
    reactions,
    notifications,
    outbox,
    site_settings,
    note_mentions,
    blocks,
    mutes,
    renote_mutes
);

diesel::table! {
    custom_emojis (name) {
        name -> Text,
        mime_type -> Text,
        storage_key -> Nullable<Text>,
        category -> Nullable<Text>,
    }
}

diesel::table! {
    remote_reaction_emojis (reaction_key) {
        reaction_key -> Text,
        icon_id -> Text,
        icon_url -> Text,
    }
}

diesel::table! {
    signup_invitations (id) {
        id -> Text,
        token_hash -> Text,
        max_uses -> Int4,
        used_count -> Int4,
        revoked -> Bool,
        created_at -> Timestamptz,
    }
}
