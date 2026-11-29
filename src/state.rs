use std::collections::HashMap;
use std::net::IpAddr;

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
    pub fn upsert_client(&mut self, shm_interface_name: String) -> &mut ClientState {
        self.clients
            .entry(shm_interface_name.clone())
            .or_insert_with(|| ClientState {
                shm_interface_name,
                clock_is_active: false,
                clock_validity_expiration_time: 0,
                reset_clock_smoothing: false,
                clock_sources: Vec::new(),
            })
    }
}
