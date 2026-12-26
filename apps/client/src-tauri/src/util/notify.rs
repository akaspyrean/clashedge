use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

const MAX_SENT_KEYS: usize = 512;

#[derive(Default)]
struct SentKeys {
    keys: HashMap<String, u64>,
    order: VecDeque<(String, u64)>,
    next_generation: u64,
}

impl SentKeys {
    fn reserve(&mut self, key: String) -> Option<u64> {
        if self.keys.contains_key(&key) {
            return None;
        }
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1);
        self.keys.insert(key.clone(), generation);
        self.order.push_back((key, generation));
        if self.order.len() > MAX_SENT_KEYS {
            if let Some((expired, expired_generation)) = self.order.pop_front() {
                if self.keys.get(&expired) == Some(&expired_generation) {
                    self.keys.remove(&expired);
                }
            }
        }
        Some(generation)
    }

    fn forget(&mut self, key: &str, generation: u64) {
        if self.keys.get(key) == Some(&generation) {
            self.keys.remove(key);
            self.order
                .retain(|(item, item_generation)| item != key || *item_generation != generation);
        }
    }
}

static SENT_KEYS: OnceLock<Mutex<SentKeys>> = OnceLock::new();

pub fn send(app: &AppHandle, title: &str, body: &str) -> std::result::Result<(), String> {
    app.notification()
        .builder()
        .title(title)
        .body(body)
        .show()
        .map_err(|error| error.to_string())
}

pub fn send_once(
    app: &AppHandle,
    key: String,
    title: &str,
    body: &str,
) -> std::result::Result<(), String> {
    let keys = SENT_KEYS.get_or_init(|| Mutex::new(SentKeys::default()));
    let generation = {
        let mut sent = keys
            .lock()
            .map_err(|_| "notification state lock poisoned".to_string())?;
        let Some(generation) = sent.reserve(key.clone()) else {
            return Ok(());
        };
        generation
    };
    if let Err(error) = send(app, title, body) {
        if let Ok(mut sent) = keys.lock() {
            sent.forget(&key, generation);
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{SentKeys, MAX_SENT_KEYS};

    #[test]
    fn duplicate_keys_are_suppressed() {
        let mut sent = SentKeys::default();
        assert!(sent.reserve("quota:sub-a".into()).is_some());
        assert!(sent.reserve("quota:sub-a".into()).is_none());
        assert_eq!(sent.keys.len(), 1);
    }

    #[test]
    fn oldest_key_is_evicted_at_capacity() {
        let mut sent = SentKeys::default();
        for index in 0..MAX_SENT_KEYS {
            assert!(sent.reserve(format!("notification-{index}")).is_some());
        }
        assert!(sent.reserve("newest".into()).is_some());
        assert_eq!(sent.keys.len(), MAX_SENT_KEYS);
        assert_eq!(sent.order.len(), MAX_SENT_KEYS);
        assert!(!sent.keys.contains_key("notification-0"));
        assert!(sent.keys.contains_key("notification-1"));
        assert!(sent.keys.contains_key("newest"));
    }

    #[test]
    fn forgotten_key_can_be_reserved_again_without_stale_queue_entry() {
        let mut sent = SentKeys::default();
        let generation = sent.reserve("quota:sub-a".into()).unwrap();
        sent.forget("quota:sub-a", generation);
        assert!(sent.reserve("quota:sub-a".into()).is_some());
        assert_eq!(sent.order.len(), 1);
        assert_eq!(sent.keys.len(), 1);
    }

    #[test]
    fn stale_failure_does_not_forget_a_newer_reservation() {
        let mut sent = SentKeys::default();
        let old = sent.reserve("quota:sub-a".into()).unwrap();
        for index in 0..MAX_SENT_KEYS {
            sent.reserve(format!("other-{index}"));
        }
        let current = sent.reserve("quota:sub-a".into()).unwrap();
        sent.forget("quota:sub-a", old);
        assert_eq!(sent.keys.get("quota:sub-a"), Some(&current));
    }
}
