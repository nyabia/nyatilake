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
        is_cat -> Bool,
        extension_properties -> Jsonb,
        extension_revision -> BigInt,
        profile_fields -> Jsonb,
        profile_fields_revision -> BigInt,
        last_allow_quotes -> Bool,
        quote_notice_dismissed -> Bool,
        withdrawn_at -> Nullable<Timestamptz>,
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
    api_tokens (id) {
        id -> Text,
        token_hash -> Text,
        account_id -> Text,
        scopes -> Text,
        created_at -> Timestamptz,
        revoked_at -> Nullable<Timestamptz>,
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
        reply_recipient_ids -> Nullable<Array<Text>>,
        last_interacted_at -> Nullable<Timestamptz>,
    }
}
diesel::table! {
    note_redrafts (source_id) {
        source_id -> Text,
        request_id -> Text,
        replacement_id -> Nullable<Text>,
        keep_media_until -> Nullable<Timestamptz>,
    }
}
diesel::allow_tables_to_appear_in_same_query!(note_redrafts, notes);
diesel::allow_tables_to_appear_in_same_query!(note_redrafts, media);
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
        note_position -> Nullable<Int4>,
        preview_storage_key -> Nullable<Text>,
        preview_size_bytes -> Nullable<BigInt>,
        preview_width -> Nullable<Int4>,
        preview_height -> Nullable<Int4>,
        blurhash -> Nullable<Text>,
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
diesel::joinable!(federation_follows -> accounts (follower_id));
diesel::joinable!(follows -> accounts (follower_id));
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
        rule_entries -> Jsonb,
        registration_open -> Bool,
        initial_setup -> Bool,
        terms -> Text,
        privacy -> Text,
        default_media_quota_bytes -> Nullable<BigInt>,
        guest_content -> Text,
        federation_mode -> Text,
        display_timezone -> Text,
        short_name -> Text,
        icon_version -> Nullable<Text>,
    }
}
diesel::table! {
    site_icon_objects (version) {
        version -> Text,
        remove_after -> Nullable<Timestamptz>,
    }
}
diesel::table! {
    federation_domain_rules (rule, host) {
        rule -> Text,
        host -> Text,
    }
}
diesel::table! {
    federation_suspensions (host) {
        host -> Text,
        reason -> Text,
    }
}
diesel::table! {
    account_appearance (account_id) {
        account_id -> Text,
        theme -> Text,
        accent_color -> Nullable<Text>,
        font_size -> Text,
        default_visibility -> Nullable<Text>,
        mobile_primary_feed -> Text,
        dismissed_notices -> SmallInt,
    }
}
diesel::joinable!(account_appearance -> accounts (account_id));
diesel::allow_tables_to_appear_in_same_query!(misskey_note_recipients, notes);
diesel::allow_tables_to_appear_in_same_query!(misskey_note_recipients, accounts);
diesel::table! {
    bookmarks (account_id, note_id) {
        account_id -> Text,
        note_id -> Text,
        saved_id -> Text,
    }
}
diesel::table! {
    bookmark_folders (account_id, id) {
        account_id -> Text,
        id -> Text,
        name -> Text,
    }
}
diesel::table! {
    bookmark_memberships (account_id, folder_id, note_id) {
        account_id -> Text,
        folder_id -> Text,
        note_id -> Text,
    }
}
diesel::table! {
    bookmark_undo (account_id) {
        account_id -> Text,
        token -> Text,
        note_id -> Text,
        saved_id -> Text,
        folder_ids -> Array<Text>,
        expires_at -> Timestamptz,
    }
}
diesel::allow_tables_to_appear_in_same_query!(bookmark_memberships, bookmark_folders);
diesel::allow_tables_to_appear_in_same_query!(bookmark_memberships, bookmarks);
diesel::allow_tables_to_appear_in_same_query!(bookmark_memberships, notes);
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
    account_appearance,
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
    renote_mutes,
    account_authenticators,
    emoji_object_cleanup,
    federation_actors,
    federation_local_keys,
    federation_objects,
    federation_pending_replies,
    federation_instance_key,
    federation_site_profiles,
    remote_attachments,
    federation_deliveries,
    federation_local_reactions,
    federation_receipts,
    federation_object_recipients,
    note_polls,
    note_poll_votes,
    poll_deadlines,
    remote_cache,
    federation_domain_rules,
    federation_suspensions
);

diesel::table! {
    custom_emojis (name) {
        name -> Text,
        mime_type -> Text,
        archive_override -> Bool,
        storage_key -> Nullable<Text>,
        category -> Nullable<Text>,
        license -> Nullable<Text>,
        aliases -> Array<Text>,
        sensitive -> Bool,
        local_only -> Bool,
        allowed_roles -> Array<Text>,
        updated_at -> Timestamptz,
        category_explicit -> Bool,
    }
}

diesel::table! {
    local_emoji_admin (name) {
        name -> Text,
        category -> Nullable<Text>,
        aliases -> Array<Text>,
        license -> Nullable<Text>,
        sensitive -> Bool,
        local_only -> Bool,
        allowed_roles -> Array<Text>,
        updated_at -> Nullable<Timestamptz>,
        legacy_aliases -> Array<Text>,
        has_preview -> Bool,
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
    known_remote_emojis (page_key) {
        page_key -> Text,
        host -> Text,
        name -> Text,
        icon_url -> Text,
        category -> Nullable<Text>,
        alias_text -> Text,
        aliases -> Array<Text>,
        license -> Nullable<Text>,
        sensitive -> Bool,
        local_only -> Bool,
        allowed_roles -> Array<Text>,
        source_rank -> Int2,
        source_id -> Text,
    }
}

diesel::table! {
    known_remote_emoji_sources (host, name, source_rank, source_id) {
        host -> Text,
        name -> Text,
        source_rank -> Int2,
        source_id -> Text,
        icon_url -> Text,
        account_id -> Nullable<Text>,
        category -> Nullable<Text>,
        aliases -> Array<Text>,
        license -> Nullable<Text>,
        sensitive -> Bool,
        local_only -> Bool,
        allowed_roles -> Array<Text>,
    }
}

diesel::allow_tables_to_appear_in_same_query!(known_remote_emoji_sources, federation_objects);
diesel::allow_tables_to_appear_in_same_query!(known_remote_emoji_sources, federation_actors);

diesel::table! {
    known_remote_emoji_licenses (page_key, icon_url) {
        page_key -> Text,
        icon_url -> Text,
        license -> Text,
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

diesel::table! {
    account_authenticators (account_id) {
        account_id -> Text,
        secret -> Text,
        last_step -> Nullable<BigInt>,
    }
}

diesel::table! {
    account_authenticator_setups (account_id) {
        account_id -> Text,
        session_hash -> Text,
        secret -> Text,
        expires_at -> Timestamptz,
    }
}

diesel::table! {
    account_authenticator_attempts (account_id) {
        account_id -> Text,
        attempt_count -> Int4,
        resets_at -> Timestamptz,
    }
}

diesel::table! {
    emoji_object_cleanup (storage_key) {
        storage_key -> Text,
        remove_after -> Timestamptz,
    }
}

diesel::table! {
    misskey_media_files (old_id) {
        old_id -> Text,
        old_owner -> Nullable<Text>,
        owner_id -> Nullable<Text>,
        original_url -> Nullable<Text>,
        source_uri -> Nullable<Text>,
        source_url -> Nullable<Text>,
        object_key -> Nullable<Text>,
        thumbnail_url -> Nullable<Text>,
        thumbnail_key -> Nullable<Text>,
        webpublic_url -> Nullable<Text>,
        webpublic_key -> Nullable<Text>,
        media_type -> Nullable<Text>,
        size_bytes -> Nullable<BigInt>,
        md5 -> Nullable<Text>,
        alt -> Nullable<Text>,
        sensitive -> Nullable<Bool>,
        linked -> Nullable<Bool>,
        stored_internal -> Nullable<Bool>,
    }
}

// Read-only restoration candidates exposed by the legacy UNION view.
diesel::table! {
    misskey_media_restore_targets (kind, target_id) {
        kind -> Text,
        target_id -> Text,
        old_id -> Text,
        object_key -> Text,
        media_type -> Text,
        size_bytes -> BigInt,
        md5 -> Text,
        note_id -> Nullable<Text>,
        owner_id -> Nullable<Text>,
        alt -> Text,
        shortcode -> Nullable<Text>,
    }
}

diesel::joinable!(misskey_media_restore_targets -> misskey_media_files (old_id));
diesel::allow_tables_to_appear_in_same_query!(misskey_media_restore_targets, misskey_media_files);

diesel::table! {
    misskey_note_attachments (note_id, position) {
        note_id -> Text,
        position -> Int4,
        file_id -> Text,
        media_id -> Text,
        restore_started -> Nullable<Timestamptz>,
    }
}

diesel::table! {
    misskey_emoji_assets (old_id) {
        old_id -> Text,
        name -> Text,
        host -> Nullable<Text>,
        original_url -> Text,
        public_url -> Nullable<Text>,
        source_uri -> Nullable<Text>,
        file_id -> Nullable<Text>,
        media_type -> Nullable<Text>,
        width -> Nullable<Int4>,
        height -> Nullable<Int4>,
        category -> Nullable<Text>,
        aliases -> Array<Text>,
        license -> Nullable<Text>,
        local_only -> Bool,
        sensitive -> Bool,
        allowed_roles -> Array<Text>,
        restore_started -> Nullable<Timestamptz>,
        updated_at -> Nullable<Timestamptz>,
    }
}

diesel::table! {
    misskey_public_emojis (name) {
        name -> Text,
        icon_url -> Text,
        mime -> Text,
        license -> Nullable<Text>,
        updated_at -> Nullable<Timestamptz>,
    }
}

diesel::table! {
    misskey_profile_assets (account_id, kind) {
        account_id -> Text,
        kind -> Text,
        file_id -> Text,
        media_id -> Text,
        source_url -> Nullable<Text>,
        replaced -> Bool,
        restore_started -> Nullable<Timestamptz>,
    }
}

diesel::table! {
    federation_actors (account_id) {
        account_id -> Text,
        actor_uri -> Text,
        inbox_uri -> Text,
        shared_inbox_uri -> Nullable<Text>,
        public_key_id -> Nullable<Text>,
        public_key -> Nullable<Text>,
        fetched_at -> Timestamptz,
        raw_json -> Jsonb,
        followers_uri -> Nullable<Text>,
    }
}

diesel::table! {
    federation_local_keys (account_id) {
        account_id -> Text,
        public_key -> Text,
        private_key -> Text,
        created_at -> Timestamptz,
        misskey_id -> Nullable<Text>,
        misskey_key_suffix -> Nullable<Text>,
    }
}

diesel::table! {
    federation_objects (object_uri) {
        object_uri -> Text,
        note_id -> Text,
        actor_id -> Text,
        raw_json -> Jsonb,
    }
}

diesel::table! {
    federation_instance_key (singleton) {
        singleton -> Bool,
        private_key -> Text,
        public_key -> Text,
    }
}

diesel::table! {
    federation_site_profiles (host) {
        host -> Text,
        name -> Nullable<Text>,
        icon -> Nullable<Bytea>,
        pending -> Bool,
        next_attempt -> Timestamptz,
        icon_source -> Nullable<Text>,
    }
}

diesel::table! {
    remote_attachments (id) {
        id -> Text,
        note_id -> Text,
        position -> Int2,
        source_url -> Nullable<Text>,
        alt -> Text,
        cache_reserved_at -> Nullable<Timestamptz>,
        declared_mime -> Text,
        cached_mime -> Nullable<Text>,
        cache_bytes -> BigInt,
        imported_sensitive -> Nullable<Bool>,
    }
}

diesel::table! {
    federation_deliveries (id) {
        id -> Text,
        sequence -> BigInt,
        activity_uri -> Text,
        actor_id -> Text,
        inbox_uri -> Text,
        activity -> Jsonb,
        attempt_count -> Int4,
        next_attempt_at -> Timestamptz,
        leased_until -> Nullable<Timestamptz>,
        delivered_at -> Nullable<Timestamptz>,
        failed_at -> Nullable<Timestamptz>,
        last_error -> Nullable<Text>,
        dispatch_generation -> BigInt,
        dispatch_until -> Nullable<Timestamptz>,
        public_shared -> Bool,
    }
}

diesel::table! {
    federation_receipts (activity_uri) {
        activity_uri -> Text,
        actor_id -> Text,
        digest -> Text,
        received_at -> Timestamptz,
        featured_removed_object -> Nullable<Text>,
    }
}
diesel::table! {
    federation_reactions (note_id, actor_id) {
        note_id -> Text,
        actor_id -> Text,
        activity_uri -> Nullable<Text>,
    }
}
diesel::table! {
    federation_pending_replies (note_id) {
        note_id -> Text,
        parent_uri -> Text,
    }
}
diesel::table! {
    federation_parent_lookups (parent_uri) {
        parent_uri -> Text,
        child_id -> Text,
        attempt_count -> Int4,
        next_attempt_at -> Nullable<Timestamptz>,
        lease_until -> Nullable<Timestamptz>,
        expires_at -> Timestamptz,
    }
}
diesel::table! {
    federation_parent_lookup_pace (singleton) {
        singleton -> Bool,
        next_claim_at -> Timestamptz,
    }
}
diesel::table! {
    federation_local_reactions (note_id, account_id) {
        note_id -> Text,
        account_id -> Text,
        activity_uri -> Text,
        emoji -> Text,
        inboxes -> Nullable<Array<Text>>,
    }
}

diesel::table! {
    federation_object_recipients (note_id, account_id) {
        note_id -> Text,
        account_id -> Text,
        inbox_uri -> Text,
    }
}

diesel::table! {
    note_revisions (note_id, revision) {
        note_id -> Text,
        revision -> Int4,
        revised_at -> Timestamptz,
        body -> Text,
        cw -> Nullable<Text>,
    }
}

diesel::table! {
    note_polls (note_id) {
        note_id -> Text,
        choices -> Array<Text>,
        votes -> Array<Int4>,
        multiple -> Bool,
        expires_at -> Nullable<Timestamptz>,
        remote_updated_at -> Nullable<Timestamptz>,
        totals_hidden -> Bool,
    }
}

diesel::table! {
    note_poll_votes (source_id) {
        source_id -> Text,
        note_id -> Text,
        account_id -> Text,
        choice -> Int4,
    }
}

diesel::table! {
    poll_deadlines (note_id) {
        note_id -> Text,
        expires_at -> Timestamptz,
    }
}

diesel::table! {
    remote_cache (id) {
        id -> Text,
        storage_key -> Text,
        mime -> Text,
        size_bytes -> BigInt,
        stored_at -> Timestamptz,
        refresh_after -> Timestamptz,
        preview_storage_key -> Nullable<Text>,
        preview_size_bytes -> Nullable<BigInt>,
    }
}

diesel::table! {
    account_decks (account_id) {
        account_id -> Text,
        revision -> BigInt,
        layout -> Jsonb,
    }
}

diesel::table! {
    profile_pins (owner_id, position) {
        owner_id -> Text,
        position -> Int2,
        note_id -> Text,
    }
}

diesel::table! {
    federation_featured (account_id) {
        account_id -> Text,
        collection_uri -> Text,
        revision -> Text,
        initialized -> Bool,
        next_attempt_at -> Timestamptz,
    }
}

diesel::joinable!(profile_pins -> notes (note_id));
diesel::allow_tables_to_appear_in_same_query!(profile_pins, notes);
diesel::allow_tables_to_appear_in_same_query!(profile_pins, accounts);
diesel::allow_tables_to_appear_in_same_query!(federation_featured, accounts);

diesel::joinable!(account_authenticators -> accounts (account_id));
diesel::joinable!(federation_actors -> accounts (account_id));
diesel::joinable!(federation_local_keys -> accounts (account_id));
diesel::joinable!(federation_objects -> accounts (actor_id));
diesel::joinable!(federation_objects -> notes (note_id));
diesel::joinable!(federation_receipts -> accounts (actor_id));
diesel::joinable!(federation_deliveries -> accounts (actor_id));
diesel::joinable!(federation_object_recipients -> accounts (account_id));
diesel::joinable!(federation_object_recipients -> notes (note_id));
diesel::joinable!(remote_attachments -> notes (note_id));
diesel::joinable!(note_polls -> notes (note_id));
diesel::joinable!(note_poll_votes -> accounts (account_id));
diesel::joinable!(note_poll_votes -> note_polls (note_id));
diesel::joinable!(poll_deadlines -> note_polls (note_id));
diesel::joinable!(federation_objects -> federation_actors (actor_id));
diesel::joinable!(federation_receipts -> federation_actors (actor_id));
diesel::joinable!(federation_deliveries -> federation_actors (actor_id));
diesel::joinable!(federation_object_recipients -> federation_actors (account_id));
diesel::joinable!(note_poll_votes -> federation_actors (account_id));

diesel::allow_tables_to_appear_in_same_query!(misskey_note_recipients, federation_actors);
diesel::allow_tables_to_appear_in_same_query!(misskey_note_recipients, federation_objects);
diesel::allow_tables_to_appear_in_same_query!(
    misskey_note_recipients,
    federation_object_recipients
);
diesel::allow_tables_to_appear_in_same_query!(misskey_note_recipients, note_polls);
diesel::allow_tables_to_appear_in_same_query!(misskey_note_recipients, note_poll_votes);
diesel::allow_tables_to_appear_in_same_query!(custom_emojis, emoji_object_cleanup);
diesel::allow_tables_to_appear_in_same_query!(custom_emojis, remote_cache);
diesel::allow_tables_to_appear_in_same_query!(account_follow_policies, federation_actors);
diesel::allow_tables_to_appear_in_same_query!(remote_reaction_emojis, custom_emojis);
diesel::allow_tables_to_appear_in_same_query!(custom_emojis, misskey_emoji_assets);
diesel::allow_tables_to_appear_in_same_query!(custom_emojis, misskey_public_emojis);
diesel::allow_tables_to_appear_in_same_query!(custom_emojis, misskey_profile_assets);
diesel::allow_tables_to_appear_in_same_query!(misskey_public_emojis, misskey_emoji_assets);
diesel::allow_tables_to_appear_in_same_query!(misskey_media_files, misskey_note_attachments);
diesel::allow_tables_to_appear_in_same_query!(misskey_media_files, misskey_emoji_assets);
diesel::allow_tables_to_appear_in_same_query!(misskey_media_files, misskey_profile_assets);
diesel::allow_tables_to_appear_in_same_query!(media, misskey_note_attachments);
diesel::allow_tables_to_appear_in_same_query!(media, misskey_profile_assets);

diesel::table! {
    federation_quote_grants (quote_id) {
        quote_id -> Text,
        target_id -> Text,
    }
}
diesel::allow_tables_to_appear_in_same_query!(federation_quote_grants, notes);
diesel::allow_tables_to_appear_in_same_query!(federation_quote_grants, accounts);

diesel::table! {
    federation_quote_requests (quote_id) {
        quote_id -> Text,
        target_id -> Text,
        issuer_id -> Text,
        state -> Text,
        approval_uri -> Nullable<Text>,
    }
}
