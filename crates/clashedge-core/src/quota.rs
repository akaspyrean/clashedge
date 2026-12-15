//! Subscription traffic accounting and allocation weights.
//!
//! Mihomo's `Subscription-Userinfo` response header describes each
//! subscription's upload/download/total/expire. When several subscriptions are
//! enabled at once, the unified node pool should prefer the ones that still
//! have traffic: an exhausted or expired subscription must not keep owning
//! display names or lead the pool.
//!
//! This module is the single pure implementation of that policy. It does not
//! talk to mihomo: true per-connection rebalancing would need live traffic
//! counters from the controller, so the shell only uses the weight to order
//! sources deterministically.

/// One subscription's traffic figures (bytes, `expire` in Unix seconds).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrafficQuota {
    pub upload: u64,
    pub download: u64,
    /// 0 when the provider does not report a cap.
    pub total: u64,
    pub expire: Option<u64>,
}

impl TrafficQuota {
    pub fn used(&self) -> u64 {
        self.upload.saturating_add(self.download)
    }

    pub fn remaining(&self) -> u64 {
        self.total.saturating_sub(self.used())
    }

    /// An expiry in the past (or exactly now) makes the subscription unusable.
    pub fn is_expired(&self, now_secs: u64) -> bool {
        self.expire.is_some_and(|expire| expire <= now_secs)
    }

    /// Fraction of the cap still available; 1.0 when no cap is reported.
    pub fn remaining_fraction(&self) -> f64 {
        if self.total == 0 {
            return 1.0;
        }
        (self.remaining() as f64 / self.total as f64).clamp(0.0, 1.0)
    }
}

/// Parse a `Subscription-Userinfo` header value.
///
/// Unknown keys are ignored, malformed numbers are skipped and a header with
/// no usable field returns `None` (never a fake zeroed quota).
pub fn parse_userinfo(value: &str) -> Option<TrafficQuota> {
    let mut quota = TrafficQuota::default();
    let mut seen = false;
    for item in value.split(';') {
        let Some((key, raw)) = item.trim().split_once('=') else {
            continue;
        };
        let Ok(number) = raw.trim().parse::<u64>() else {
            continue;
        };
        match key.trim() {
            "upload" => {
                quota.upload = number;
                seen = true;
            }
            "download" => {
                quota.download = number;
                seen = true;
            }
            "total" => {
                quota.total = number;
                seen = true;
            }
            "expire" => {
                quota.expire = Some(number);
                seen = true;
            }
            _ => {}
        }
    }
    seen.then_some(quota)
}

/// Allocation score in `[0, 1]` for one subscription.
///
/// * no quota / no cap -> 1.0 (neutral: never punished for missing data);
/// * expired or exhausted -> 0.0;
/// * otherwise remaining bytes relative to the healthiest known subscription.
///
/// The relative scale keeps subscriptions with different caps comparable: a
/// 10 GB plan that is 90% free outranks a 100 GB plan that is 5% free.
pub fn allocation_weight(quota: Option<&TrafficQuota>, now_secs: u64, best_remaining: u64) -> f64 {
    let Some(quota) = quota else { return 1.0 };
    if quota.total == 0 {
        return 1.0;
    }
    if quota.is_expired(now_secs) || quota.remaining() == 0 {
        return 0.0;
    }
    if best_remaining == 0 {
        return 1.0;
    }
    (quota.remaining() as f64 / best_remaining as f64).clamp(0.0, 1.0)
}

/// Weights for a whole set, normalized against the largest remaining quota.
///
/// Returned in input order. Entries without a quota stay neutral (1.0), and if
/// no subscription reports one the result is all ones.
pub fn allocation_weights(quotas: &[Option<TrafficQuota>], now_secs: u64) -> Vec<f64> {
    let best_remaining = quotas
        .iter()
        .flatten()
        .filter(|quota| quota.total > 0 && !quota.is_expired(now_secs))
        .map(TrafficQuota::remaining)
        .max()
        .unwrap_or(0);
    quotas
        .iter()
        .map(|quota| allocation_weight(quota.as_ref(), now_secs, best_remaining))
        .collect()
}

/// Indices of the subscriptions that may still carry traffic.
///
/// A source is dropped only when its quota proves it is exhausted or expired
/// *and* at least one other source still has traffic. When every source is
/// exhausted the full set is kept: an empty node pool would leave the user
/// with no proxy at all, while mihomo can still use the last nodes until the
/// provider refreshes the figures.
pub fn usable_sources(quotas: &[Option<TrafficQuota>], now_secs: u64) -> Vec<usize> {
    let usable: Vec<usize> = quotas
        .iter()
        .enumerate()
        .filter(|(_, quota)| match quota {
            Some(quota) => quota.total > 0 && !quota.is_expired(now_secs) && quota.remaining() > 0,
            // No quota information is never a reason to disable a subscription.
            None => true,
        })
        .map(|(index, _)| index)
        .collect();
    if usable.is_empty() {
        (0..quotas.len()).collect()
    } else {
        usable
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_standard_header() {
        let quota = parse_userinfo("upload=1; download=2; total=10; expire=99").unwrap();
        assert_eq!(
            quota,
            TrafficQuota {
                upload: 1,
                download: 2,
                total: 10,
                expire: Some(99)
            }
        );
        assert_eq!(quota.used(), 3);
        assert_eq!(quota.remaining(), 7);
    }

    #[test]
    fn ignores_garbage_and_reports_nothing_usable() {
        assert_eq!(parse_userinfo(""), None);
        assert_eq!(parse_userinfo("no equals sign"), None);
        assert_eq!(parse_userinfo("upload=abc; total=-1"), None);
        let partial = parse_userinfo("upload=5; unknown=1").unwrap();
        assert_eq!(partial.upload, 5);
        assert_eq!(partial.total, 0);
    }

    #[test]
    fn remaining_saturates_when_over_quota() {
        let quota = TrafficQuota {
            upload: 8,
            download: 8,
            total: 10,
            expire: None,
        };
        assert_eq!(quota.remaining(), 0);
        assert_eq!(quota.remaining_fraction(), 0.0);
    }

    #[test]
    fn expired_or_exhausted_subscriptions_weigh_nothing() {
        let expired = TrafficQuota {
            upload: 0,
            download: 0,
            total: 100,
            expire: Some(50),
        };
        let exhausted = TrafficQuota {
            upload: 60,
            download: 40,
            total: 100,
            expire: None,
        };
        let weights = allocation_weights(&[Some(expired), Some(exhausted), None], 100);
        assert_eq!(weights, vec![0.0, 0.0, 1.0]);
    }

    #[test]
    fn weights_are_relative_to_the_healthiest_subscription() {
        let big = TrafficQuota {
            upload: 0,
            download: 10,
            total: 100,
            expire: None,
        };
        let small = TrafficQuota {
            upload: 0,
            download: 90,
            total: 100,
            expire: None,
        };
        let weights = allocation_weights(&[Some(big), Some(small)], 0);
        assert_eq!(weights[0], 1.0);
        assert!((weights[1] - 10.0 / 90.0).abs() < 1e-9, "{}", weights[1]);
    }

    #[test]
    fn missing_quota_is_neutral_not_dominant() {
        let known = TrafficQuota {
            upload: 0,
            download: 50,
            total: 100,
            expire: None,
        };
        let weights = allocation_weights(&[None, Some(known)], 0);
        assert_eq!(weights, vec![1.0, 1.0]);
        let all_unknown = allocation_weights(&[None, None], 0);
        assert_eq!(all_unknown, vec![1.0, 1.0]);
    }

    #[test]
    fn exhausted_or_expired_sources_are_excluded_while_another_source_lives() {
        let healthy = Some(TrafficQuota {
            upload: 0,
            download: 10,
            total: 100,
            expire: Some(1000),
        });
        let exhausted = Some(TrafficQuota {
            upload: 60,
            download: 40,
            total: 100,
            expire: Some(1000),
        });
        let expired = Some(TrafficQuota {
            upload: 0,
            download: 1,
            total: 100,
            expire: Some(50),
        });
        assert_eq!(
            usable_sources(&[healthy, exhausted, expired, None], 100),
            vec![0, 3]
        );
        // Expiry alone is enough even with traffic left.
        assert_eq!(usable_sources(&[healthy, expired], 500), vec![0]);
    }

    #[test]
    fn every_source_exhausted_keeps_the_set_instead_of_bricking_the_proxy() {
        let exhausted = Some(TrafficQuota {
            upload: 100,
            download: 0,
            total: 100,
            expire: None,
        });
        assert_eq!(usable_sources(&[exhausted, exhausted], 0), vec![0, 1]);
        // Empty input stays empty.
        assert!(usable_sources(&[], 0).is_empty());
    }
}
