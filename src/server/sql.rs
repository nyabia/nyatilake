//! Typed bindings for the PostgreSQL helper functions the schema relies on.
//!
//! These are declared once here so queries can stay in Diesel's DSL instead of
//! raw `diesel::dsl::sql` fragments. Policy functions take `Nullable<Text>` so
//! a remote account's nullable `host` column can be passed directly.

use diesel::sql_types::{Bool, Int4, Nullable, Text};

diesel::define_sql_function! {
    /// `federation_has_rule(candidate, policy)` from migration 000072.
    fn federation_has_rule(candidate: Nullable<Text>, policy: Text) -> Bool;
}

diesel::define_sql_function! {
    /// `federation_contact_allowed(candidate, delivery)` from migration 000072.
    fn federation_contact_allowed(candidate: Nullable<Text>, delivery: Bool) -> Bool;
}

diesel::define_sql_function! {
    fn lower(value: Text) -> Text;
}

diesel::define_sql_function! {
    fn rtrim(value: Text, characters: Text) -> Text;
}

diesel::define_sql_function! {
    fn strpos(haystack: Text, needle: Text) -> Int4;
}

diesel::define_sql_function! {
    #[sql_name = "coalesce"]
    fn coalesce_text(value: Nullable<Text>, fallback: Text) -> Text;
}
