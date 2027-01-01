use std::sync::Arc;

use chrono::{DateTime, Utc};
use dashmap::DashMap;
use dashmap::mapref::entry::Entry;

use rim_core::server::model::ServerId;
use rim_core::user::model::UserId;
use rim_services::events::{EventObserver, Observers, WorkspaceEvent};
use rim_services::presence::{PresenceService, PresenceStatus, UserPresence};

struct PresenceEntry {
    status: PresenceStatus,
    last_heartbeat_at: DateTime<Utc>,
    workspace_ids: Vec<ServerId>,
    /// Reported by the member's relay rather than kept alive by heartbeats, so it never times
    /// out.
    remote: bool,
}

pub struct PresenceManager {
    states: DashMap<UserId, PresenceEntry>,
    /// How many event streams each connected user has open.
    streams: DashMap<UserId, usize>,
    observers: Arc<Observers>,
}

/// Minimum interval between accepted heartbeats per user (10 seconds).
const HEARTBEAT_RATE_LIMIT_SECS: i64 = 10;

/// Seconds without heartbeat before marking Online -> Away.
const AWAY_TIMEOUT_SECS: i64 = 90;

/// Seconds without heartbeat before marking -> Offline.
const OFFLINE_TIMEOUT_SECS: i64 = 180;

impl PresenceManager {
    pub fn new(observers: Arc<Observers>) -> Self {
        Self {
            states: DashMap::new(),
            streams: DashMap::new(),
            observers,
        }
    }

    /// Process a heartbeat from a client.
    /// Rate-limited: ignores heartbeats arriving < 10s from the previous one.
    /// Only accepts Online/Away — never Offline from clients.
    /// A changed status is told to every workspace the user was named in, an unchanged one only to
    /// a workspace they are named in for the first time.
    pub fn heartbeat(&self, user_id: UserId, workspace_id: ServerId, status: PresenceStatus) {
        // CSO: Only accept Online/Away from clients, never Offline.
        if status == PresenceStatus::Offline {
            return;
        }

        let now = Utc::now();

        let told: Vec<ServerId> = if let Some(mut entry) = self.states.get_mut(&user_id) {
            // Rate limit: ignore heartbeat if < 10s since last.
            let elapsed = now
                .signed_duration_since(entry.last_heartbeat_at)
                .num_seconds();
            if elapsed < HEARTBEAT_RATE_LIMIT_SECS {
                return;
            }

            let old_status = entry.status;
            entry.last_heartbeat_at = now;
            entry.status = status;
            entry.remote = false;

            // Add workspace if not already tracked.
            let first_named = !entry.workspace_ids.contains(&workspace_id);
            if first_named {
                entry.workspace_ids.push(workspace_id);
            }

            if old_status != status {
                entry.workspace_ids.clone()
            } else if first_named {
                vec![workspace_id]
            } else {
                Vec::new()
            }
        } else {
            // New entry — always counts as a change (from implicit Offline).
            self.states.insert(
                user_id,
                PresenceEntry {
                    status,
                    last_heartbeat_at: now,
                    workspace_ids: vec![workspace_id],
                    remote: false,
                },
            );
            vec![workspace_id]
        };

        for ws_id in told {
            self.emit_presence_changed(user_id, status, ws_id);
        }
    }

    /// Return presence for all users that are part of a given workspace.
    pub fn get_workspace_presence(&self, workspace_id: ServerId) -> Vec<UserPresence> {
        self.states
            .iter()
            .filter(|entry| entry.value().workspace_ids.contains(&workspace_id))
            .map(|entry| UserPresence {
                user_id: *entry.key(),
                status: entry.value().status,
                last_seen_at: entry.value().last_heartbeat_at,
            })
            .collect()
    }

    /// Counts a stream of the user's events that opened.
    pub fn stream_opened(&self, user_id: UserId) {
        *self.streams.entry(user_id).or_insert(0) += 1;
    }

    /// Counts a stream of the user's events that closed, and marks them offline when it was their
    /// last one. A close without an open changes nothing.
    pub fn stream_closed(&self, user_id: UserId) {
        // The entry stays locked while the user is marked offline, so a stream that opens
        // meanwhile comes after it.
        let Entry::Occupied(mut open) = self.streams.entry(user_id) else {
            return;
        };
        if *open.get() > 1 {
            *open.get_mut() -= 1;
            return;
        }
        self.mark_offline(user_id);
        open.remove();
    }

    /// Mark a user as Offline in every workspace they were named in.
    fn mark_offline(&self, user_id: UserId) {
        if let Some(mut entry) = self.states.get_mut(&user_id) {
            if entry.status == PresenceStatus::Offline {
                return;
            }
            entry.status = PresenceStatus::Offline;
            entry.last_heartbeat_at = Utc::now();

            let workspace_ids: Vec<ServerId> = entry.workspace_ids.clone();
            drop(entry);

            for ws_id in workspace_ids {
                self.emit_presence_changed(user_id, PresenceStatus::Offline, ws_id);
            }
        }
    }

    /// Background task: check timeouts and transition states.
    /// 90s without heartbeat: Online -> Away
    /// 180s without heartbeat: -> Offline
    pub fn check_timeouts(&self) {
        let now = Utc::now();

        // Collect users that need state changes to avoid holding DashMap refs while emitting.
        let mut transitions: Vec<(UserId, PresenceStatus, Vec<ServerId>)> = Vec::new();

        for mut entry in self.states.iter_mut() {
            if entry.value().remote {
                continue;
            }
            let elapsed = now
                .signed_duration_since(entry.value().last_heartbeat_at)
                .num_seconds();

            let current = entry.value().status;

            if elapsed >= OFFLINE_TIMEOUT_SECS && current != PresenceStatus::Offline {
                entry.status = PresenceStatus::Offline;
                transitions.push((
                    *entry.key(),
                    PresenceStatus::Offline,
                    entry.value().workspace_ids.clone(),
                ));
            } else if elapsed >= AWAY_TIMEOUT_SECS && current == PresenceStatus::Online {
                entry.status = PresenceStatus::Away;
                transitions.push((
                    *entry.key(),
                    PresenceStatus::Away,
                    entry.value().workspace_ids.clone(),
                ));
            }
        }

        for (user_id, new_status, workspace_ids) in transitions {
            for ws_id in workspace_ids {
                self.emit_presence_changed(user_id, new_status, ws_id);
            }
        }

        // Then remove entries that have been Offline for > 10 minutes.
        let stale_threshold = now - chrono::Duration::minutes(10);
        let stale_keys: Vec<UserId> = self
            .states
            .iter()
            .filter(|entry| {
                entry.value().status == PresenceStatus::Offline
                    && entry.value().last_heartbeat_at < stale_threshold
            })
            .map(|entry| *entry.key())
            .collect();

        for key in stale_keys {
            self.states.remove(&key);
        }
    }

    /// Set a remote member's presence in `workspace_ids` as their relay reports it. Emits
    /// `PresenceChanged` in each workspace whose status changes.
    pub fn set_remote(&self, user_id: UserId, workspace_ids: Vec<ServerId>, online: bool) {
        let status = if online {
            PresenceStatus::Online
        } else {
            PresenceStatus::Offline
        };
        let now = Utc::now();
        let changed: Vec<ServerId> = match self.states.get_mut(&user_id) {
            Some(mut entry) => {
                let was = entry.status;
                entry.status = status;
                entry.last_heartbeat_at = now;
                entry.remote = true;
                let mut changed = Vec::new();
                for ws in &workspace_ids {
                    if !entry.workspace_ids.contains(ws) {
                        entry.workspace_ids.push(*ws);
                        changed.push(*ws);
                    } else if was != status {
                        changed.push(*ws);
                    }
                }
                changed
            }
            None => {
                if !online {
                    return;
                }
                self.states.insert(
                    user_id,
                    PresenceEntry {
                        status,
                        last_heartbeat_at: now,
                        workspace_ids: workspace_ids.clone(),
                        remote: true,
                    },
                );
                workspace_ids
            }
        };
        for ws in changed {
            self.emit_presence_changed(user_id, status, ws);
        }
    }

    fn emit_presence_changed(
        &self,
        user_id: UserId,
        status: PresenceStatus,
        workspace_id: ServerId,
    ) {
        self.observers.emit(WorkspaceEvent::PresenceChanged {
            workspace_id,
            user_id,
            status: status.as_str().to_string(),
        });
    }
}

impl PresenceService for PresenceManager {
    fn heartbeat(&self, user_id: UserId, workspace_id: ServerId, status: PresenceStatus) {
        self.heartbeat(user_id, workspace_id, status);
    }

    fn get_workspace_presence(&self, workspace_id: ServerId) -> Vec<UserPresence> {
        self.get_workspace_presence(workspace_id)
    }

    fn stream_opened(&self, user_id: UserId) {
        self.stream_opened(user_id);
    }

    fn stream_closed(&self, user_id: UserId) {
        self.stream_closed(user_id);
    }

    fn set_remote(&self, user_id: UserId, workspace_ids: Vec<ServerId>, online: bool) {
        self.set_remote(user_id, workspace_ids, online);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use rim_services::events::{Broadcaster, NoopBroadcaster, Observers};

    /// Keeps the workspace and the status of each presence event, in order.
    #[derive(Default)]
    struct Told(Mutex<Vec<(ServerId, String)>>);

    impl Broadcaster for Told {
        fn broadcast(&self, event: WorkspaceEvent) {
            if let WorkspaceEvent::PresenceChanged {
                workspace_id,
                status,
                ..
            } = event
            {
                self.0.lock().unwrap().push((workspace_id, status));
            }
        }
    }

    impl Told {
        fn take(&self) -> Vec<(ServerId, String)> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    /// Makes the last heartbeat of `user_id` old enough for the next one to be taken.
    fn pass_rate_limit(mgr: &PresenceManager, user_id: UserId) {
        mgr.states.get_mut(&user_id).unwrap().last_heartbeat_at =
            Utc::now() - chrono::Duration::seconds(HEARTBEAT_RATE_LIMIT_SECS);
    }

    fn make_manager() -> PresenceManager {
        let broadcaster: Arc<dyn rim_services::events::Broadcaster> = Arc::new(NoopBroadcaster);
        let observers = Arc::new(Observers::new(broadcaster));
        PresenceManager::new(observers)
    }

    #[test]
    fn heartbeat_registers_user_online() {
        let mgr = make_manager();
        let uid = UserId::new();
        let ws = ServerId::new();

        mgr.heartbeat(uid, ws, PresenceStatus::Online);

        let presence = mgr.get_workspace_presence(ws);
        assert_eq!(presence.len(), 1);
        assert_eq!(presence[0].user_id, uid);
        assert_eq!(presence[0].status, PresenceStatus::Online);
    }

    #[test]
    fn remote_presence_holds_without_heartbeats_until_the_relay_reports_offline() {
        let mgr = make_manager();
        let uid = UserId::new();
        let (ws1, ws2) = (ServerId::new(), ServerId::new());

        mgr.set_remote(uid, vec![ws1], false);
        assert!(
            mgr.get_workspace_presence(ws1).is_empty(),
            "offline first is a no-op"
        );

        mgr.set_remote(uid, vec![ws1, ws2], true);
        if let Some(mut entry) = mgr.states.get_mut(&uid) {
            entry.last_heartbeat_at =
                Utc::now() - chrono::Duration::seconds(OFFLINE_TIMEOUT_SECS + 1);
        }
        mgr.check_timeouts();
        assert_eq!(
            mgr.get_workspace_presence(ws2)[0].status,
            PresenceStatus::Online
        );

        mgr.set_remote(uid, vec![ws1, ws2], false);
        assert_eq!(
            mgr.get_workspace_presence(ws1)[0].status,
            PresenceStatus::Offline
        );
    }

    #[test]
    fn heartbeat_rejects_offline_from_client() {
        let mgr = make_manager();
        let uid = UserId::new();
        let ws = ServerId::new();

        mgr.heartbeat(uid, ws, PresenceStatus::Offline);

        let presence = mgr.get_workspace_presence(ws);
        assert!(presence.is_empty());
    }

    #[test]
    fn mark_offline_sets_user_offline() {
        let mgr = make_manager();
        let uid = UserId::new();
        let ws = ServerId::new();

        mgr.heartbeat(uid, ws, PresenceStatus::Online);
        mgr.mark_offline(uid);

        let presence = mgr.get_workspace_presence(ws);
        assert_eq!(presence.len(), 1);
        assert_eq!(presence[0].status, PresenceStatus::Offline);
    }

    #[test]
    fn get_workspace_presence_filters_by_workspace() {
        let mgr = make_manager();
        let uid1 = UserId::new();
        let uid2 = UserId::new();
        let ws1 = ServerId::new();
        let ws2 = ServerId::new();

        mgr.heartbeat(uid1, ws1, PresenceStatus::Online);
        mgr.heartbeat(uid2, ws2, PresenceStatus::Online);

        let p1 = mgr.get_workspace_presence(ws1);
        assert_eq!(p1.len(), 1);
        assert_eq!(p1[0].user_id, uid1);

        let p2 = mgr.get_workspace_presence(ws2);
        assert_eq!(p2.len(), 1);
        assert_eq!(p2[0].user_id, uid2);
    }

    #[test]
    fn check_timeouts_transitions_to_away_and_offline() {
        let mgr = make_manager();
        let uid = UserId::new();
        let ws = ServerId::new();

        // Insert with a stale timestamp
        mgr.states.insert(
            uid,
            PresenceEntry {
                status: PresenceStatus::Online,
                last_heartbeat_at: Utc::now() - chrono::Duration::seconds(100),
                workspace_ids: vec![ws],
                remote: false,
            },
        );

        mgr.check_timeouts();
        let p = mgr.get_workspace_presence(ws);
        assert_eq!(p[0].status, PresenceStatus::Away);

        // Make it even older for offline
        mgr.states.get_mut(&uid).unwrap().last_heartbeat_at =
            Utc::now() - chrono::Duration::seconds(200);
        mgr.states.get_mut(&uid).unwrap().status = PresenceStatus::Away;

        mgr.check_timeouts();
        let p = mgr.get_workspace_presence(ws);
        assert_eq!(p[0].status, PresenceStatus::Offline);
    }

    #[test]
    fn mark_offline_is_idempotent() {
        let mgr = make_manager();
        let uid = UserId::new();
        let ws = ServerId::new();

        mgr.heartbeat(uid, ws, PresenceStatus::Online);
        mgr.mark_offline(uid);
        mgr.mark_offline(uid); // should not panic or double-emit

        let presence = mgr.get_workspace_presence(ws);
        assert_eq!(presence[0].status, PresenceStatus::Offline);
    }

    #[test]
    fn mark_offline_for_unknown_user_is_noop() {
        let mgr = make_manager();
        mgr.mark_offline(UserId::new()); // should not panic
    }

    #[test]
    fn only_the_last_stream_to_close_marks_the_user_offline() {
        let mgr = make_manager();
        let uid = UserId::new();
        let ws = ServerId::new();
        let status = |mgr: &PresenceManager| mgr.get_workspace_presence(ws)[0].status;
        mgr.heartbeat(uid, ws, PresenceStatus::Online);

        mgr.stream_opened(uid);
        mgr.stream_opened(uid);
        mgr.stream_closed(uid);
        assert_eq!(status(&mgr), PresenceStatus::Online);
        mgr.stream_closed(uid);
        assert_eq!(status(&mgr), PresenceStatus::Offline);
        assert!(mgr.streams.is_empty(), "nothing is kept for them");

        pass_rate_limit(&mgr, uid);
        mgr.heartbeat(uid, ws, PresenceStatus::Online);
        mgr.stream_closed(uid);
        assert_eq!(
            status(&mgr),
            PresenceStatus::Online,
            "a close without an open changes nothing"
        );
    }

    #[test]
    fn a_changed_status_is_told_to_every_workspace_and_an_unchanged_one_to_a_new_one() {
        let told = Arc::new(Told::default());
        let mgr = PresenceManager::new(Arc::new(Observers::new(
            Arc::clone(&told) as Arc<dyn Broadcaster>
        )));
        let uid = UserId::new();
        let (ws1, ws2) = (ServerId::new(), ServerId::new());
        let online = || PresenceStatus::Online.as_str().to_string();
        let away = || PresenceStatus::Away.as_str().to_string();

        mgr.heartbeat(uid, ws1, PresenceStatus::Online);
        assert_eq!(told.take(), [(ws1, online())]);
        pass_rate_limit(&mgr, uid);
        mgr.heartbeat(uid, ws2, PresenceStatus::Online);
        assert_eq!(told.take(), [(ws2, online())]);
        pass_rate_limit(&mgr, uid);
        mgr.heartbeat(uid, ws1, PresenceStatus::Online);
        assert_eq!(told.take(), []);
        pass_rate_limit(&mgr, uid);
        mgr.heartbeat(uid, ws2, PresenceStatus::Away);
        assert_eq!(told.take(), [(ws1, away()), (ws2, away())]);
    }
}
