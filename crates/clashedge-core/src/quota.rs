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

/// One connection sample: stable id, leaf proxy name and cumulative counters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionSample {
    pub id: String,
    pub node: String,
    pub upload: u64,
    pub download: u64,
}

/// Attributes per-connection traffic to the proxy node that carried it.
///
/// mihomo reports cumulative counters for *open* connections only, so each
/// snapshot contributes just the delta since the previous one. A connection
/// that disappears is forgotten after its last observed counters were
/// counted; a counter that goes backwards (restarted core reusing an id) is
/// treated as a fresh connection.
#[derive(Debug, Default, Clone)]
pub struct TrafficLedger {
    seen: std::collections::HashMap<String, (u64, u64)>,
    totals: std::collections::HashMap<String, u64>,
}

impl TrafficLedger {
    /// Feed one snapshot; returns the `(node, bytes)` deltas aggregated per
    /// node, sorted for deterministic output.
    pub fn ingest(
        &mut self,
        samples: impl IntoIterator<Item = ConnectionSample>,
    ) -> Vec<(String, u64)> {
        use std::collections::{HashMap, HashSet};

        let mut deltas: HashMap<String, u64> = HashMap::new();
        let mut alive = HashSet::new();
        for sample in samples {
            alive.insert(sample.id.clone());
            let (upload, download) = match self.seen.get(&sample.id) {
                Some((last_up, last_down))
                    if sample.upload >= *last_up && sample.download >= *last_down =>
                {
                    (sample.upload - last_up, sample.download - last_down)
                }
                // New connection, or a reset counter: everything is new.
                _ => (sample.upload, sample.download),
            };
            let bytes = upload.saturating_add(download);
            if bytes > 0 {
                *deltas.entry(sample.node.clone()).or_default() += bytes;
            }
            self.seen
                .insert(sample.id, (sample.upload, sample.download));
        }
        self.seen.retain(|id, _| alive.contains(id));
        for (node, bytes) in &deltas {
            *self.totals.entry(node.clone()).or_default() += bytes;
        }
        let mut out: Vec<(String, u64)> = deltas.into_iter().collect();
        out.sort();
        out
    }

    /// Accumulated bytes per node since the ledger was created, sorted.
    /// Survives connections closing (their counted bytes stay attributed).
    pub fn totals(&self) -> Vec<(String, u64)> {
        let mut out: Vec<(String, u64)> =
            self.totals.iter().map(|(k, v)| (k.clone(), *v)).collect();
        out.sort();
        out
    }

    /// Number of connections currently tracked (open in the last snapshot).
    pub fn tracked(&self) -> usize {
        self.seen.len()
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

    fn sample(id: &str, node: &str, upload: u64, download: u64) -> ConnectionSample {
        ConnectionSample {
            id: id.to_string(),
            node: node.to_string(),
            upload,
            download,
        }
    }

    #[test]
    fn ledger_counts_a_connection_once_and_then_only_its_delta() {
        let mut ledger = TrafficLedger::default();
        assert_eq!(
            ledger.ingest([sample("c1", "Node A", 10, 20)]),
            vec![("Node A".to_string(), 30)]
        );
        // Same cumulative counters -> no double counting.
        assert!(ledger.ingest([sample("c1", "Node A", 10, 20)]).is_empty());
        // Growth is attributed as the delta.
        assert_eq!(
            ledger.ingest([sample("c1", "Node A", 15, 25)]),
            vec![("Node A".to_string(), 10)]
        );
        assert_eq!(ledger.tracked(), 1);
    }

    #[test]
    fn ledger_aggregates_nodes_and_forgets_closed_connections() {
        let mut ledger = TrafficLedger::default();
        let first = ledger.ingest([
            sample("c1", "Node A", 1, 1),
            sample("c2", "Node A", 2, 2),
            sample("c3", "Node B", 3, 3),
        ]);
        assert_eq!(
            first,
            vec![("Node A".to_string(), 6), ("Node B".to_string(), 6)]
        );

        // c3 closed: only the still-open connections are tracked afterwards.
        let second = ledger.ingest([sample("c1", "Node A", 2, 2), sample("c2", "Node A", 2, 2)]);
        assert_eq!(second, vec![("Node A".to_string(), 2)]);
        assert_eq!(ledger.tracked(), 2);
        // Totals keep the bytes of closed connections too.
        assert_eq!(
            ledger.totals(),
            vec![("Node A".to_string(), 8), ("Node B".to_string(), 6)]
        );
    }

    #[test]
    fn ledger_treats_a_rewound_counter_as_a_new_connection() {
        let mut ledger = TrafficLedger::default();
        ledger.ingest([sample("c1", "Node A", 100, 100)]);
        // Restarted core reused the id with smaller counters.
        assert_eq!(
            ledger.ingest([sample("c1", "Node A", 5, 5)]),
            vec![("Node A".to_string(), 10)]
        );
    }
}
