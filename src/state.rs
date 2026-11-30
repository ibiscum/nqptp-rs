use crate::control::{ControlCommand, ControlMessage};
use crate::ptp::PtpAnnounceMessage;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

pub const MAX_CLOCKS: usize = 64;
pub const MAX_CLIENTS: usize = 16;
pub const MAX_CLIENT_INTERFACE_NAME_LEN: usize = 63;
pub const SILENT_CLOCK_ANNOUNCE_THRESHOLD: u32 = 3;
pub const MAX_WAKEUP_RETRIES: u8 = 3;
pub const WAKEUP_RETRY_INTERVAL_NS: u64 = 1_000_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateError {
    EmptyClientName,
    InvalidClientName(String),
    ClientNameTooLong { max_len: usize },
    ClientLimitReached { max_clients: usize },
}

impl core::fmt::Display for StateError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::EmptyClientName => write!(f, "client shared memory interface name is empty"),
            Self::InvalidClientName(name) => {
                write!(f, "invalid client shared memory interface name: {name}")
            }
            Self::ClientNameTooLong { max_len } => {
                write!(
                    f,
                    "client shared memory interface name exceeds {max_len} bytes"
                )
            }
            Self::ClientLimitReached { max_clients } => {
                write!(f, "maximum client limit reached: {max_clients}")
            }
        }
    }
}

impl std::error::Error for StateError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockSource {
    pub ip: IpAddr,
    pub follow_up_number: u32,
    pub announcements_without_followups: u32,
    pub clock_id: u64,
    pub grandmaster_identity: Option<u64>,
    pub grandmaster_priority_1: u8,
    pub grandmaster_priority_2: u8,
    pub wakeup_retry_count: u8,
    pub last_wakeup_attempt_time_ns: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientState {
    pub shm_interface_name: String,
    pub clock_is_active: bool,
    pub clock_validity_expiration_time: u64,
    pub reset_clock_smoothing: bool,
    pub clock_sources: Vec<ClockSource>,
}

#[derive(Debug, Default)]
pub struct DaemonState {
    clients: HashMap<String, ClientState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeUpSequenceRequest {
    pub shm_interface_name: String,
    pub peer_ip: IpAddr,
    pub attempt: u8,
    pub priority_1: u8,
    pub priority_2: u8,
}

impl DaemonState {
    fn canonical_client_name(shm_interface_name: &str) -> Result<String, StateError> {
        if shm_interface_name.is_empty() {
            return Err(StateError::EmptyClientName);
        }
        let leaf = shm_interface_name
            .strip_prefix('/')
            .unwrap_or(shm_interface_name);
        if leaf.is_empty() || leaf.contains('/') {
            return Err(StateError::InvalidClientName(
                shm_interface_name.to_string(),
            ));
        }
        if leaf.len() > MAX_CLIENT_INTERFACE_NAME_LEN {
            return Err(StateError::ClientNameTooLong {
                max_len: MAX_CLIENT_INTERFACE_NAME_LEN,
            });
        }
        Ok(format!("/{leaf}"))
    }

    pub fn upsert_client(
        &mut self,
        shm_interface_name: String,
    ) -> Result<&mut ClientState, StateError> {
        let canonical_name = Self::canonical_client_name(&shm_interface_name)?;

        if self.clients.contains_key(&canonical_name) {
            return Ok(self
                .clients
                .get_mut(&canonical_name)
                .expect("existing client should be present"));
        }

        if self.clients.len() >= MAX_CLIENTS {
            return Err(StateError::ClientLimitReached {
                max_clients: MAX_CLIENTS,
            });
        }

        self.clients.insert(
            canonical_name.clone(),
            ClientState {
                shm_interface_name: canonical_name.clone(),
                clock_is_active: false,
                clock_validity_expiration_time: 0,
                reset_clock_smoothing: false,
                clock_sources: Vec::new(),
            },
        );

        Ok(self
            .clients
            .get_mut(&canonical_name)
            .expect("newly inserted client should be present"))
    }

    pub fn client(&self, shm_interface_name: &str) -> Option<&ClientState> {
        let canonical_name = Self::canonical_client_name(shm_interface_name).ok()?;
        self.clients.get(&canonical_name)
    }

    pub fn client_count(&self) -> usize {
        self.clients.len()
    }

    pub fn client_interfaces_for_peer(&self, peer_ip: IpAddr) -> Vec<String> {
        self.clients
            .values()
            .filter(|client| client.clock_sources.iter().any(|clock| clock.ip == peer_ip))
            .map(|client| client.shm_interface_name.clone())
            .collect()
    }

    pub fn client_clock_is_active(&self, shm_interface_name: &str) -> Option<bool> {
        self.client(shm_interface_name)
            .map(|client| client.clock_is_active)
    }

    pub fn take_reset_clock_smoothing(
        &mut self,
        shm_interface_name: &str,
    ) -> Result<bool, StateError> {
        let canonical_name = Self::canonical_client_name(shm_interface_name)?;
        let Some(client) = self.clients.get_mut(&canonical_name) else {
            return Ok(false);
        };
        let should_reset = client.reset_clock_smoothing;
        client.reset_clock_smoothing = false;
        Ok(should_reset)
    }

    pub fn apply_control_message(
        &mut self,
        message: &ControlMessage,
        reception_time_ns: u64,
    ) -> Result<(), StateError> {
        let client = self.upsert_client(message.shm_interface_name.clone())?;
        match &message.command {
            ControlCommand::Begin => {
                if !client.clock_is_active {
                    let should_reset = client.clock_validity_expiration_time == 0
                        || client.clock_validity_expiration_time < reception_time_ns;
                    if should_reset {
                        client.reset_clock_smoothing = true;
                    }
                }
                client.clock_is_active = true;
                client.clock_validity_expiration_time = 0;
            }
            ControlCommand::End => {
                if client.clock_is_active {
                    client.clock_validity_expiration_time = reception_time_ns + 2_250_000_000;
                    client.clock_is_active = false;
                }
            }
            ControlCommand::Pause => {}
            ControlCommand::Timing { peers } => {
                client.clock_is_active = false;
                client.clock_sources.clear();
                let mut seen = HashSet::new();

                for peer in peers {
                    if client.clock_sources.len() >= MAX_CLOCKS {
                        break;
                    }
                    if let Ok(ip) = peer.parse::<IpAddr>() {
                        if !seen.insert(ip) {
                            continue;
                        }
                        client.clock_sources.push(ClockSource {
                            ip,
                            follow_up_number: 0,
                            announcements_without_followups: 0,
                            clock_id: 0,
                            grandmaster_identity: None,
                            grandmaster_priority_1: 0,
                            grandmaster_priority_2: 0,
                            wakeup_retry_count: 0,
                            last_wakeup_attempt_time_ns: 0,
                        });
                    }
                }

                if client.clock_sources.is_empty() {
                    client.clock_validity_expiration_time = 0;
                } else {
                    client.clock_validity_expiration_time = reception_time_ns + 5_000_000_000;
                }
            }
        }
        Ok(())
    }

    pub fn record_announce(
        &mut self,
        shm_interface_name: &str,
        peer_ip: IpAddr,
        clock_id: u64,
    ) -> Result<(), StateError> {
        let client = self.upsert_client(shm_interface_name.to_string())?;
        if let Some(clock) = client
            .clock_sources
            .iter_mut()
            .find(|clock| clock.ip == peer_ip)
        {
            clock.clock_id = clock_id;
            clock.announcements_without_followups =
                clock.announcements_without_followups.saturating_add(1);
            return Ok(());
        }

        if client.clock_sources.len() >= MAX_CLOCKS {
            return Ok(());
        }

        client.clock_sources.push(ClockSource {
            ip: peer_ip,
            follow_up_number: 0,
            announcements_without_followups: 1,
            clock_id,
            grandmaster_identity: None,
            grandmaster_priority_1: 0,
            grandmaster_priority_2: 0,
            wakeup_retry_count: 0,
            last_wakeup_attempt_time_ns: 0,
        });
        Ok(())
    }

    pub fn record_ptp_announce(
        &mut self,
        shm_interface_name: &str,
        peer_ip: IpAddr,
        announce: &PtpAnnounceMessage,
    ) -> Result<(), StateError> {
        let canonical_name = Self::canonical_client_name(shm_interface_name)?;
        self.record_announce(
            &canonical_name,
            peer_ip,
            announce.header.source_clock_identity,
        )?;
        if let Some(clock) = self.clients.get_mut(&canonical_name).and_then(|client| {
            client
                .clock_sources
                .iter_mut()
                .find(|clock| clock.ip == peer_ip)
        }) {
            clock.grandmaster_identity = Some(announce.grandmaster_identity);
            clock.grandmaster_priority_1 = announce.grandmaster_priority_1;
            clock.grandmaster_priority_2 = announce.grandmaster_priority_2;
        }
        Ok(())
    }

    pub fn record_follow_up(
        &mut self,
        shm_interface_name: &str,
        peer_ip: IpAddr,
    ) -> Result<(), StateError> {
        let client = self.upsert_client(shm_interface_name.to_string())?;
        let Some(clock) = client
            .clock_sources
            .iter_mut()
            .find(|clock| clock.ip == peer_ip)
        else {
            return Ok(());
        };
        clock.follow_up_number = clock.follow_up_number.saturating_add(1);
        clock.announcements_without_followups = 0;
        clock.wakeup_retry_count = 0;
        clock.last_wakeup_attempt_time_ns = 0;
        Ok(())
    }

    pub fn scan_silent_clocks_and_schedule_wakeups(
        &mut self,
        scan_time_ns: u64,
    ) -> Vec<WakeUpSequenceRequest> {
        let mut requests = Vec::new();
        for client in self.clients.values_mut() {
            for clock in &mut client.clock_sources {
                if clock.announcements_without_followups < SILENT_CLOCK_ANNOUNCE_THRESHOLD {
                    continue;
                }
                if clock.wakeup_retry_count >= MAX_WAKEUP_RETRIES {
                    continue;
                }
                let retry_due = clock.last_wakeup_attempt_time_ns == 0
                    || scan_time_ns.saturating_sub(clock.last_wakeup_attempt_time_ns)
                        >= WAKEUP_RETRY_INTERVAL_NS;
                if !retry_due {
                    continue;
                }

                clock.wakeup_retry_count = clock.wakeup_retry_count.saturating_add(1);
                clock.last_wakeup_attempt_time_ns = scan_time_ns;
                requests.push(WakeUpSequenceRequest {
                    shm_interface_name: client.shm_interface_name.clone(),
                    peer_ip: clock.ip,
                    attempt: clock.wakeup_retry_count,
                    priority_1: clock.grandmaster_priority_1,
                    priority_2: clock.grandmaster_priority_2,
                });
            }
        }
        requests
    }
}

#[cfg(test)]
mod tests {
    use crate::control::{ControlCommand, ControlMessage};

    use super::{
        DaemonState, MAX_CLIENTS, MAX_CLOCKS, MAX_WAKEUP_RETRIES, SILENT_CLOCK_ANNOUNCE_THRESHOLD,
        StateError, WAKEUP_RETRY_INTERVAL_NS,
    };
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn begin_sets_active_and_requests_smoothing_reset_when_clock_unknown() {
        let mut state = DaemonState::default();
        let message = ControlMessage {
            shm_interface_name: "/kitchen".to_string(),
            command: ControlCommand::Begin,
        };
        state
            .apply_control_message(&message, 100)
            .expect("begin should succeed");
        let client = state.client("/kitchen").expect("client should exist");
        assert!(client.clock_is_active);
        assert!(client.reset_clock_smoothing);
        assert_eq!(client.clock_validity_expiration_time, 0);
    }

    #[test]
    fn timing_resets_only_target_client() {
        let mut state = DaemonState::default();
        let kitchen = ControlMessage {
            shm_interface_name: "/kitchen".to_string(),
            command: ControlCommand::Timing {
                peers: vec!["192.168.1.10".to_string()],
            },
        };
        let foyer = ControlMessage {
            shm_interface_name: "/foyer".to_string(),
            command: ControlCommand::Timing {
                peers: vec!["192.168.1.20".to_string()],
            },
        };
        state
            .apply_control_message(&kitchen, 1_000)
            .expect("kitchen timing should succeed");
        state
            .apply_control_message(&foyer, 1_000)
            .expect("foyer timing should succeed");

        let stop_foyer = ControlMessage {
            shm_interface_name: "/foyer".to_string(),
            command: ControlCommand::Timing { peers: vec![] },
        };
        state
            .apply_control_message(&stop_foyer, 2_000)
            .expect("stop should succeed");

        assert_eq!(
            state
                .client("/kitchen")
                .expect("kitchen")
                .clock_sources
                .len(),
            1
        );
        assert_eq!(
            state.client("/foyer").expect("foyer").clock_sources.len(),
            0
        );
    }

    #[test]
    fn enforces_client_limit() {
        let mut state = DaemonState::default();
        for i in 0..MAX_CLIENTS {
            let message = ControlMessage {
                shm_interface_name: format!("/client-{i}"),
                command: ControlCommand::Begin,
            };
            state
                .apply_control_message(&message, 0)
                .expect("client should be added");
        }
        let overflow = ControlMessage {
            shm_interface_name: "/overflow".to_string(),
            command: ControlCommand::Begin,
        };
        let err = state
            .apply_control_message(&overflow, 0)
            .expect_err("should fail at max clients");
        assert_eq!(
            err,
            StateError::ClientLimitReached {
                max_clients: MAX_CLIENTS
            }
        );
    }

    #[test]
    fn bounds_clock_sources_per_client() {
        let mut state = DaemonState::default();
        let peers = (0..(MAX_CLOCKS + 8))
            .map(|i| format!("192.168.1.{}", (i % 200) + 1))
            .collect::<Vec<_>>();
        let message = ControlMessage {
            shm_interface_name: "/kitchen".to_string(),
            command: ControlCommand::Timing { peers },
        };
        state
            .apply_control_message(&message, 0)
            .expect("timing update should succeed");
        assert_eq!(
            state
                .client("/kitchen")
                .expect("kitchen should exist")
                .clock_sources
                .len(),
            MAX_CLOCKS
        );
    }

    #[test]
    fn schedules_wakeup_sequence_for_silent_clocks_with_bounded_retries() {
        let mut state = DaemonState::default();
        let client = "/kitchen";
        let peer = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 55));
        for _ in 0..SILENT_CLOCK_ANNOUNCE_THRESHOLD {
            state
                .record_announce(client, peer, 0x1122)
                .expect("announce should apply");
        }

        let first = state.scan_silent_clocks_and_schedule_wakeups(1_000_000_000);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].attempt, 1);

        let immediate = state.scan_silent_clocks_and_schedule_wakeups(1_000_000_100);
        assert!(immediate.is_empty());

        let mut now = 1_000_000_000;
        for expected_attempt in 2..=MAX_WAKEUP_RETRIES {
            now += WAKEUP_RETRY_INTERVAL_NS;
            let scheduled = state.scan_silent_clocks_and_schedule_wakeups(now);
            assert_eq!(scheduled.len(), 1);
            assert_eq!(scheduled[0].attempt, expected_attempt);
        }

        let exhausted =
            state.scan_silent_clocks_and_schedule_wakeups(now + WAKEUP_RETRY_INTERVAL_NS);
        assert!(exhausted.is_empty());
    }

    #[test]
    fn follow_up_resets_silence_and_retry_state() {
        let mut state = DaemonState::default();
        let client = "/kitchen";
        let peer = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 60));
        for _ in 0..SILENT_CLOCK_ANNOUNCE_THRESHOLD {
            state
                .record_announce(client, peer, 0x2233)
                .expect("announce should apply");
        }
        assert_eq!(
            state.scan_silent_clocks_and_schedule_wakeups(2_000).len(),
            1
        );

        state
            .record_follow_up(client, peer)
            .expect("follow_up should apply");
        assert!(
            state
                .scan_silent_clocks_and_schedule_wakeups(2_000 + WAKEUP_RETRY_INTERVAL_NS)
                .is_empty()
        );
        let clock = &state.client(client).expect("client exists").clock_sources[0];
        assert_eq!(clock.announcements_without_followups, 0);
        assert_eq!(clock.wakeup_retry_count, 0);
    }

    #[test]
    fn peer_lookup_and_smoothing_reset_helpers_work() {
        let mut state = DaemonState::default();
        state
            .apply_control_message(
                &ControlMessage {
                    shm_interface_name: "/kitchen".to_string(),
                    command: ControlCommand::Timing {
                        peers: vec!["192.168.1.10".to_string()],
                    },
                },
                100,
            )
            .expect("kitchen timing should apply");
        state
            .apply_control_message(
                &ControlMessage {
                    shm_interface_name: "/kitchen".to_string(),
                    command: ControlCommand::Begin,
                },
                10_000_000_000,
            )
            .expect("kitchen begin should apply");

        let matches = state.client_interfaces_for_peer(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)));
        assert_eq!(matches, vec!["/kitchen".to_string()]);
        assert_eq!(state.client_clock_is_active("/kitchen"), Some(true));

        assert!(
            state
                .take_reset_clock_smoothing("/kitchen")
                .expect("smoothing reset should be readable")
        );
        assert!(
            !state
                .take_reset_clock_smoothing("/kitchen")
                .expect("smoothing reset should clear after read")
        );
    }

    #[test]
    fn canonicalizes_client_names_for_upsert_and_lookup() {
        let mut state = DaemonState::default();
        state
            .upsert_client("kitchen".to_string())
            .expect("upsert without slash should work");
        state
            .upsert_client("/kitchen".to_string())
            .expect("upsert with slash should reuse client");
        assert_eq!(state.client_count(), 1);
        assert!(state.client("kitchen").is_some());
        assert!(state.client("/kitchen").is_some());
    }

    #[test]
    fn timing_deduplicates_peers_and_ignores_invalid_peers_for_validity() {
        let mut state = DaemonState::default();
        state
            .apply_control_message(
                &ControlMessage {
                    shm_interface_name: "/kitchen".to_string(),
                    command: ControlCommand::Timing {
                        peers: vec![
                            "192.168.1.10".to_string(),
                            "192.168.1.10".to_string(),
                            "not-an-ip".to_string(),
                        ],
                    },
                },
                100,
            )
            .expect("timing should apply");
        let client = state.client("/kitchen").expect("client exists");
        assert_eq!(client.clock_sources.len(), 1);
        assert_eq!(client.clock_validity_expiration_time, 5_000_000_100);

        state
            .apply_control_message(
                &ControlMessage {
                    shm_interface_name: "/kitchen".to_string(),
                    command: ControlCommand::Timing {
                        peers: vec!["not-an-ip".to_string()],
                    },
                },
                200,
            )
            .expect("timing should apply");
        let client = state.client("/kitchen").expect("client exists");
        assert!(client.clock_sources.is_empty());
        assert_eq!(client.clock_validity_expiration_time, 0);
    }

    #[test]
    fn take_reset_clock_smoothing_does_not_create_unknown_client() {
        let mut state = DaemonState::default();
        let should_reset = state
            .take_reset_clock_smoothing("/unknown")
            .expect("unknown client should not error");
        assert!(!should_reset);
        assert_eq!(state.client_count(), 0);
    }
}
