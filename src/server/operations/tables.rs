diesel::table! {
    operations_nodes (node_id) {
        node_id -> Text, role -> Text, observed_at -> Timestamptz, scheduler_ms -> BigInt,
        pool_used -> Integer, pool_limit -> Integer, pool_waiting -> Integer, parallelism -> Integer, resident_kib -> Nullable<BigInt>,
        cpu_percent -> Nullable<Integer>,
    }
}

diesel::table! {
    operations_node_health (node_id) {
        node_id -> Text, role -> Text, observed_at -> Timestamptz, scheduler_ms -> BigInt,
        pool_used -> Integer, pool_limit -> Integer, pool_waiting -> Integer, parallelism -> Integer, resident_kib -> Nullable<BigInt>,
        cpu_percent -> Nullable<Integer>,
        fresh -> Bool, responsive -> Bool,
    }
}

diesel::table! {
    operations_node_streams (node_id) {
        node_id -> Text, connections -> BigInt, accounts -> Nullable<BigInt>, peak -> Nullable<BigInt>,
    }
}

diesel::table! {
    operations_sample (singleton) {
        singleton -> Bool, observed_at -> Timestamptz, active_users -> BigInt, queue_depth -> BigInt, queue_age -> BigInt,
    }
}

diesel::table! {
    operations_policy (package_id) {
        package_id -> Text, users_per_web -> Integer, jobs_per_worker -> Integer, max_age_seconds -> Integer,
        evaluated_generation -> Nullable<BigInt>, reason -> Text, valid_until -> Timestamptz,
    }
}
