use clap::Args;
use tokio::sync::Semaphore;

#[derive(Args)]
pub(in crate::server) struct Limits {
    /// Per-process slots for uploads and, independently, remote media fills.
    #[arg(long, env = "MEDIA_CONCURRENCY", default_value_t = 2)]
    pub media_concurrency: usize,
    #[arg(
        long = "federation-inbox-concurrency",
        env = "FEDERATION_INBOX_CONCURRENCY",
        default_value_t = 16
    )]
    pub inbox_concurrency: usize,
    #[arg(
        long = "federation-delivery-concurrency",
        env = "FEDERATION_DELIVERY_CONCURRENCY",
        default_value_t = 4
    )]
    pub delivery_concurrency: usize,
    #[arg(long, env = "REMOTE_CACHE_MAX_BYTES", default_value_t = 512 * 1024 * 1024)]
    pub remote_cache_max_bytes: i64,
    /// Includes distinct preview objects. Site icons have a separate budget.
    #[arg(long, env = "REMOTE_CACHE_MAX_OBJECTS", default_value_t = 16_384)]
    pub remote_cache_max_objects: i64,
    #[arg(long, env = "REMOTE_SITE_ICON_LIMIT", default_value_t = 64)]
    pub remote_site_icon_limit: u32,
    #[arg(long, env = "REMOTE_CACHE_DAYS", default_value_t = 7)]
    pub remote_cache_days: u16,
    /// Zero stops collecting new link cards.
    #[arg(long, env = "LINK_CARD_CACHE_ENTRIES", default_value_t = 1024)]
    pub link_card_cache_entries: i64,
}

impl Limits {
    pub fn media_waiters(&self) -> usize {
        self.media_concurrency
            .saturating_mul(16)
            .min(Semaphore::MAX_PERMITS)
    }

    pub(super) fn validate(&self) -> anyhow::Result<()> {
        for (key, slots) in [
            ("MEDIA_CONCURRENCY", self.media_concurrency),
            ("FEDERATION_INBOX_CONCURRENCY", self.inbox_concurrency),
            ("FEDERATION_DELIVERY_CONCURRENCY", self.delivery_concurrency),
        ] {
            anyhow::ensure!(
                (1..=Semaphore::MAX_PERMITS).contains(&slots),
                "{key} must be a positive semaphore capacity"
            );
        }
        anyhow::ensure!(
            self.remote_cache_max_bytes > 0,
            "REMOTE_CACHE_MAX_BYTES must be positive"
        );
        anyhow::ensure!(
            self.remote_cache_max_objects >= 2,
            "REMOTE_CACHE_MAX_OBJECTS must fit a viewer and preview (at least 2)"
        );
        anyhow::ensure!(
            self.remote_site_icon_limit > 0,
            "REMOTE_SITE_ICON_LIMIT must be positive"
        );
        anyhow::ensure!(
            self.remote_cache_days > 0,
            "REMOTE_CACHE_DAYS must be positive"
        );
        anyhow::ensure!(
            self.link_card_cache_entries >= 0,
            "LINK_CARD_CACHE_ENTRIES cannot be negative"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Config;
    use clap::Parser;

    #[test]
    fn resource_budgets_scale_independently_without_preallocating() {
        let config = Config::parse_from(["test"]);
        let l = &config.limits;
        assert_eq!(
            (
                l.media_concurrency,
                l.media_waiters(),
                l.inbox_concurrency,
                l.delivery_concurrency
            ),
            (2, 32, 16, 4)
        );
        assert_eq!(
            (
                l.remote_cache_max_bytes,
                l.remote_cache_max_objects,
                l.remote_site_icon_limit,
                l.remote_cache_days,
                l.link_card_cache_entries
            ),
            (512 << 20, 16_384, 64, 7, 1024)
        );
        for (slots, bytes, objects, days, icons, cards) in [
            ("1", "67108864", "2", "1", "1", "0"),
            ("128", "1099511627776", "1000000", "90", "4096", "50000"),
        ] {
            let config = Config::parse_from([
                "test",
                "--media-concurrency",
                slots,
                "--federation-inbox-concurrency",
                slots,
                "--federation-delivery-concurrency",
                slots,
                "--remote-cache-max-bytes",
                bytes,
                "--remote-cache-max-objects",
                objects,
                "--remote-cache-days",
                days,
                "--remote-site-icon-limit",
                icons,
                "--link-card-cache-entries",
                cards,
            ]);
            config.validate().unwrap();
            assert_eq!(
                config.limits.media_waiters(),
                16 * slots.parse::<usize>().unwrap()
            );
        }
    }

    #[test]
    fn invalid_budgets_fail_before_startup() {
        for (key, value) in [
            ("media-concurrency", "0"),
            ("federation-inbox-concurrency", "0"),
            ("federation-delivery-concurrency", "0"),
            ("media-concurrency", "18446744073709551615"),
            ("remote-cache-max-bytes", "0"),
            ("remote-cache-max-bytes", "9223372036854775808"),
            ("remote-cache-max-objects", "1"),
            ("remote-cache-days", "0"),
            ("remote-cache-days", "65536"),
            ("remote-site-icon-limit", "0"),
            ("link-card-cache-entries", "-1"),
        ] {
            if let Ok(config) = Config::try_parse_from(["test", &format!("--{key}={value}")]) {
                assert!(config.validate().is_err(), "accepted {key}={value}");
            }
        }
    }
}
