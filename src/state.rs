use crate::control::{ControlCommand, ControlMessage};
use std::collections::HashMap;
use std::net::IpAddr;

pub const MAX_CLOCKS: usize = 64;
pub const MAX_CLIENTS: usize = 16;
pub const MAX_CLIENT_INTERFACE_NAME_LEN: usize = 63;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateError {
    EmptyClientName,
    ClientNameTooLong { max_len: usize },
    ClientLimitReached { max_clients: usize },
}

impl core::fmt::Display for StateError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::EmptyClientName => write!(f, "client shared memory interface name is empty"),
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

impl DaemonState {
    pub fn upsert_client(
        &mut self,
        shm_interface_name: String,
    ) -> Result<&mut ClientState, StateError> {
        if shm_interface_name.is_empty() {
            return Err(StateError::EmptyClientName);
        }
        if shm_interface_name.len() > MAX_CLIENT_INTERFACE_NAME_LEN {
            return Err(StateError::ClientNameTooLong {
                max_len: MAX_CLIENT_INTERFACE_NAME_LEN,
            });
        }

        if self.clients.contains_key(&shm_interface_name) {
            return Ok(self
                .clients
                .get_mut(&shm_interface_name)
                .expect("existing client should be present"));
        }

        if self.clients.len() >= MAX_CLIENTS {
            return Err(StateError::ClientLimitReached {
                max_clients: MAX_CLIENTS,
            });
        }

        self.clients.insert(
            shm_interface_name.clone(),
            ClientState {
                shm_interface_name: shm_interface_name.clone(),
                clock_is_active: false,
                clock_validity_expiration_time: 0,
                reset_clock_smoothing: false,
                clock_sources: Vec::new(),
            },
        );

        Ok(self
            .clients
            .get_mut(&shm_interface_name)
            .expect("newly inserted client should be present"))
    }

    pub fn client(&self, shm_interface_name: &str) -> Option<&ClientState> {
        self.clients.get(shm_interface_name)
    }

    pub fn client_count(&self) -> usize {
        self.clients.len()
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

                for peer in peers {
                    if client.clock_sources.len() >= MAX_CLOCKS {
                        break;
                    }
                    if let Ok(ip) = peer.parse::<IpAddr>() {
                        client.clock_sources.push(ClockSource {
                            ip,
                            follow_up_number: 0,
                            announcements_without_followups: 0,
                            clock_id: 0,
                        });
                    }
                }

                if peers.is_empty() {
                    client.clock_validity_expiration_time = 0;
                } else {
                    client.clock_validity_expiration_time = reception_time_ns + 5_000_000_000;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::control::{ControlCommand, ControlMessage};

    use super::{DaemonState, MAX_CLIENTS, MAX_CLOCKS, StateError};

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
}
