use crate::cli::{CliArgs, Verbosity};
use crate::control::{ControlCommand, ControlParseError, parse_control_message};
use crate::net::{
    BoundSocket, NetError, PtpPort, bind_nonblocking_udp_sockets, default_socket_plan,
    drain_ready_datagrams,
};
use crate::ptp::{OffsetDerivationSample, PtpIngressEvent, PtpIngressRouter};
use crate::shm::{ClientShmManager, ShmError, ShmStructure};
use crate::state::{DaemonState, StateError, WakeUpSequenceRequest};
use crate::systemd_notify::SystemdNotifier;
use crate::timing::{PublicationDecision, TimingError, TimingSample, TimingSmoother};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};

struct PendingWakeup {
    destination: SocketAddr,
    packet: [u8; 64],
    send_at_ns: u64,
}

#[derive(Debug)]
pub enum DaemonError {
    UnknownOption(String),
    ControlParse(ControlParseError),
    State(StateError),
    Net(NetError),
    Shm(ShmError),
    Timing(TimingError),
    Io(std::io::Error),
}

impl core::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnknownOption(option) => write!(f, "unknown option: {option}"),
            Self::ControlParse(err) => write!(f, "{err}"),
            Self::State(err) => write!(f, "{err}"),
            Self::Net(err) => write!(f, "{err}"),
            Self::Shm(err) => write!(f, "{err}"),
            Self::Timing(err) => write!(f, "{err}"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for DaemonError {}

impl From<ControlParseError> for DaemonError {
    fn from(value: ControlParseError) -> Self {
        Self::ControlParse(value)
    }
}

impl From<StateError> for DaemonError {
    fn from(value: StateError) -> Self {
        Self::State(value)
    }
}

impl From<NetError> for DaemonError {
    fn from(value: NetError) -> Self {
        Self::Net(value)
    }
}

impl From<ShmError> for DaemonError {
    fn from(value: ShmError) -> Self {
        Self::Shm(value)
    }
}

impl From<TimingError> for DaemonError {
    fn from(value: TimingError) -> Self {
        Self::Timing(value)
    }
}

impl From<std::io::Error> for DaemonError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    HelpShown,
    VersionShown,
    Started,
    ShutdownRequested,
}

#[derive(Debug, Default)]
pub struct DaemonRuntime {
    pub state: DaemonState,
    ptp_router: PtpIngressRouter,
    shm_manager: ClientShmManager,
    smoothers: HashMap<(String, IpAddr), TimingSmoother>,
    verbosity: Verbosity,
}

impl DaemonRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn process_control_frame(
        &mut self,
        frame: &str,
        reception_time_ns: u64,
    ) -> Result<(), DaemonError> {
        let message = parse_control_message(frame)?;
        self.state
            .apply_control_message(&message, reception_time_ns)?;
        let segment = self
            .shm_manager
            .create_or_open_client(&message.shm_interface_name)?;
        if matches!(message.command, ControlCommand::Timing { .. }) {
            segment.update_master_clock_info(None)?;
            self.smoothers
                .retain(|(client, _), _| client != &message.shm_interface_name);
        }
        Ok(())
    }

    pub fn process_live_ptp_frame(
        &mut self,
        sender: SocketAddr,
        frame: &[u8],
        reception_time_ns: u64,
    ) -> Result<(), DaemonError> {
        match self
            .ptp_router
            .ingest_packet(sender.ip(), frame, reception_time_ns)
        {
            Ok(PtpIngressEvent::Announce(announce)) => {
                for shm_interface_name in self.state.client_interfaces_for_peer(sender.ip()) {
                    self.state
                        .record_ptp_announce(&shm_interface_name, sender.ip(), &announce)?;
                }
                Ok(())
            }
            Ok(PtpIngressEvent::SyncSeen(_)) => Ok(()),
            Ok(PtpIngressEvent::OffsetDerivable(sample)) => {
                for shm_interface_name in self.state.client_interfaces_for_peer(sample.sender_ip) {
                    let Some(grandmaster_identity) = self
                        .state
                        .client(&shm_interface_name)
                        .and_then(|client| {
                            client
                                .clock_sources
                                .iter()
                                .find(|clock| clock.ip == sample.sender_ip)
                        })
                        .and_then(|clock| clock.grandmaster_identity)
                    else {
                        eprintln!(
                            "nqptp-rs: dropping timing sample from {} before Announce",
                            sample.sender_ip
                        );
                        continue;
                    };
                    self.state
                        .record_follow_up(&shm_interface_name, sample.sender_ip)?;
                    let clock_is_active = self
                        .state
                        .client_clock_is_active(&shm_interface_name)
                        .unwrap_or(false);
                    let should_reset =
                        self.state.take_reset_clock_smoothing(&shm_interface_name)?;
                    let smoother = self
                        .smoothers
                        .entry((shm_interface_name.clone(), sample.sender_ip))
                        .or_default();
                    if should_reset {
                        smoother.reset();
                    }
                    let update = smoother.apply(
                        TimingSample {
                            reception_time_ns: sample.sync_reception_time_ns,
                            corrected_precise_origin_time_ns: sample
                                .corrected_precise_origin_timestamp_ns,
                        },
                        grandmaster_identity,
                        clock_is_active,
                    )?;
                    let segment = self
                        .shm_manager
                        .create_or_open_client(&shm_interface_name)?;
                    match update.publication {
                        PublicationDecision::Publish(payload) => {
                            segment.update_master_clock_info(Some(payload))?
                        }
                        PublicationDecision::Clear => segment.update_master_clock_info(None)?,
                    }
                }
                Ok(())
            }
            Err(err) => {
                eprintln!(
                    "nqptp-rs: dropping malformed or out-of-order PTP packet from {sender}: {err}"
                );
                Ok(())
            }
        }
    }

    pub fn run_live_cycle(
        &mut self,
        sockets: &[BoundSocket],
        buffer: &mut [u8],
        now_ns: u64,
    ) -> Result<Vec<WakeUpSequenceRequest>, DaemonError> {
        self.run_live_cycle_with_clock(sockets, buffer, || Ok(now_ns))
    }

    fn run_live_cycle_with_clock(
        &mut self,
        sockets: &[BoundSocket],
        buffer: &mut [u8],
        mut clock: impl FnMut() -> Result<u64, DaemonError>,
    ) -> Result<Vec<WakeUpSequenceRequest>, DaemonError> {
        let mut first_error: Option<DaemonError> = None;
        drain_ready_datagrams(sockets, buffer, |socket, sender, payload| {
            if first_error.is_some() {
                return;
            }
            let now_ns = match clock() {
                Ok(now_ns) => now_ns,
                Err(err) => {
                    first_error = Some(err);
                    return;
                }
            };
            if self.verbosity >= Verbosity::Vv {
                eprintln!("nqptp-rs: {:?} datagram from {sender}", socket.port);
            }
            if self.verbosity >= Verbosity::Vvv {
                eprintln!("nqptp-rs: received {} bytes at {now_ns} ns", payload.len());
            }
            if socket.port == PtpPort::Control {
                match std::str::from_utf8(payload).map(|s| s.trim_end_matches('\0')) {
                    Ok(frame) => {
                        if let Err(err) = self.process_control_frame(frame, now_ns) {
                            eprintln!("nqptp-rs: invalid control message from {sender}: {err}");
                        }
                    }
                    Err(err) => {
                        eprintln!("nqptp-rs: invalid UTF-8 control message from {sender}: {err}")
                    }
                }
            } else if let Err(err) = self.process_live_ptp_frame(sender, payload, now_ns) {
                first_error = Some(err);
            }
        })?;
        if let Some(err) = first_error {
            return Err(err);
        }
        Ok(process_periodic_maintenance(&mut self.state, clock()?))
    }

    pub fn shm_snapshot(&mut self, shm_interface_name: &str) -> Result<ShmStructure, DaemonError> {
        let segment = self.shm_manager.create_or_open_client(shm_interface_name)?;
        Ok(segment.snapshot())
    }

    pub fn shutdown(&mut self) -> Result<(), DaemonError> {
        self.shm_manager.remove_all_clients()?;
        Ok(())
    }
}

pub fn process_control_frame(
    state: &mut DaemonState,
    frame: &str,
    reception_time_ns: u64,
) -> Result<(), DaemonError> {
    let message = parse_control_message(frame)?;
    state.apply_control_message(&message, reception_time_ns)?;
    Ok(())
}

pub fn process_ptp_frame(
    router: &mut PtpIngressRouter,
    sender: SocketAddr,
    frame: &[u8],
    reception_time_ns: u64,
) -> Option<OffsetDerivationSample> {
    match router.ingest_packet(sender.ip(), frame, reception_time_ns) {
        Ok(PtpIngressEvent::OffsetDerivable(sample)) => Some(sample),
        Ok(PtpIngressEvent::Announce(_)) | Ok(PtpIngressEvent::SyncSeen(_)) => None,
        Err(err) => {
            eprintln!(
                "nqptp-rs: dropping malformed or out-of-order PTP packet from {sender}: {err}"
            );
            None
        }
    }
}

pub fn process_periodic_maintenance(
    state: &mut DaemonState,
    scan_time_ns: u64,
) -> Vec<WakeUpSequenceRequest> {
    let requests = state.scan_silent_clocks_and_schedule_wakeups(scan_time_ns);
    for request in &requests {
        eprintln!(
            "nqptp-rs: scheduling wake-up announce sequence for {} peer {} (attempt {}/{})",
            request.shm_interface_name,
            request.peer_ip,
            request.attempt,
            crate::state::MAX_WAKEUP_RETRIES
        );
    }
    requests
}

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn request_shutdown() {
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
}

pub fn clear_shutdown_request() {
    SHUTDOWN_REQUESTED.store(false, Ordering::SeqCst);
}

pub fn shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::SeqCst)
}

#[cfg(unix)]
extern "C" fn handle_shutdown_signal(_: core::ffi::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
pub fn install_shutdown_signal_handlers() -> std::io::Result<()> {
    use core::ffi::c_int;

    unsafe extern "C" {
        fn signal(sig: c_int, handler: usize) -> usize;
    }

    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;
    const SIG_ERR: usize = usize::MAX;
    let handler = handle_shutdown_signal as *const () as usize;

    // SAFETY: installs a simple signal handler that only sets an atomic flag.
    unsafe {
        let previous_int = signal(SIGINT, handler);
        if previous_int == SIG_ERR {
            return Err(std::io::Error::last_os_error());
        }
        let previous_term = signal(SIGTERM, handler);
        if previous_term == SIG_ERR {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn install_shutdown_signal_handlers() -> std::io::Result<()> {
    Ok(())
}

pub fn run_with_args<I>(args: I, shutdown_requested: bool) -> Result<RunOutcome, DaemonError>
where
    I: IntoIterator<Item = String>,
{
    let args = CliArgs::parse(args)?;
    if args.show_help {
        println!(
            "    -V     print version,\n    -v     verbose log,\n    -vv    more verbose log,\n    -vvv   very verbose log,\n    -h     this help text."
        );
        return Ok(RunOutcome::HelpShown);
    }

    if args.show_version {
        println!("Version: {VERSION}. Shared Memory Interface Version: smi11.");
        return Ok(RunOutcome::VersionShown);
    }

    if shutdown_requested {
        eprintln!("nqptp-rs: shutdown requested before runtime loop start.");
        return Ok(RunOutcome::ShutdownRequested);
    }

    Ok(RunOutcome::Started)
}

pub fn run() -> Result<(), DaemonError> {
    install_shutdown_signal_handlers()?;
    let args: Vec<String> = std::env::args().collect();
    let parsed = CliArgs::parse(args.clone())?;
    let notifier = SystemdNotifier::from_env();
    if run_with_args(args, shutdown_requested())? != RunOutcome::Started {
        return Ok(());
    }
    let sockets = bind_nonblocking_udp_sockets(&default_socket_plan())?;
    let mut runtime = DaemonRuntime::new();
    runtime.verbosity = parsed.verbosity;
    let mut buffer = [0u8; 65536];
    let mut pending_wakeups = Vec::new();
    let mut local_clock_id = None;
    notifier.notify_ready()?;
    notifier.notify_status("nqptp-rs running")?;
    if parsed.verbosity != Verbosity::Quiet {
        eprintln!("nqptp-rs: listening on {} UDP sockets", sockets.len());
    }
    let result = (|| -> Result<(), DaemonError> {
        while !shutdown_requested() {
            let now_ns = monotonic_time_ns()?;
            let requests = runtime.run_live_cycle_with_clock(&sockets, &mut buffer, || {
                monotonic_time_ns().map_err(DaemonError::from)
            })?;
            for request in requests {
                let clock_id = match local_clock_id {
                    Some(id) => id,
                    None => {
                        let id = local_clock_identity()?;
                        local_clock_id = Some(id);
                        id
                    }
                };
                let destination = SocketAddr::new(request.peer_ip, 320);
                let first_priority = if request.priority_1 > 2 {
                    request.priority_1 - 1
                } else {
                    248
                };
                let second_priority = if request.priority_1 < 254 {
                    request.priority_1 + 1
                } else {
                    250
                };
                let first = wakeup_announce(clock_id, first_priority, request.priority_2);
                send_wakeup(&sockets, destination, &first)?;
                let second = wakeup_announce(clock_id, second_priority, request.priority_2);
                pending_wakeups.push(PendingWakeup {
                    destination,
                    packet: second,
                    send_at_ns: monotonic_time_ns()?.saturating_add(150_000_000),
                });
            }
            let mut i = 0;
            while i < pending_wakeups.len() {
                if pending_wakeups[i].send_at_ns <= now_ns {
                    let pending = pending_wakeups.swap_remove(i);
                    send_wakeup(&sockets, pending.destination, &pending.packet)?;
                } else {
                    i += 1;
                }
            }
            notifier.notify_watchdog()?;
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Ok(())
    })();
    let _ = notifier.notify_stopping();
    let cleanup = runtime.shutdown();
    if let Err(err) = result {
        if let Err(cleanup_err) = cleanup {
            eprintln!("nqptp-rs: failed to clean up shared memory: {cleanup_err}");
        }
        return Err(err);
    }
    cleanup?;
    if parsed.verbosity != Verbosity::Quiet {
        eprintln!("nqptp-rs: stopped");
    }
    Ok(())
}

fn local_clock_identity() -> std::io::Result<u64> {
    let mut interfaces = std::fs::read_dir("/sys/class/net")?.collect::<Result<Vec<_>, _>>()?;
    interfaces.sort_by_key(|entry| entry.file_name());
    for interface in interfaces {
        if interface.file_name() == "lo" {
            continue;
        }
        let address = std::fs::read_to_string(interface.path().join("address"))?;
        let bytes = address
            .trim()
            .split(':')
            .map(|part| u8::from_str_radix(part, 16))
            .collect::<Result<Vec<_>, _>>();
        if let Ok(bytes) = bytes
            && bytes.len() == 6
            && bytes.iter().any(|byte| *byte != 0)
        {
            return Ok(u64::from_be_bytes([
                bytes[0], bytes[1], bytes[2], 0xff, 0xfe, bytes[3], bytes[4], bytes[5],
            ]));
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "no non-loopback MAC address available for wake-up announce",
    ))
}

fn wakeup_announce(clock_id: u64, priority_1: u8, priority_2: u8) -> [u8; 64] {
    let mut packet = [0u8; 64];
    packet[0] = 0x1b;
    packet[1] = 2;
    packet[2..4].copy_from_slice(&64u16.to_be_bytes());
    packet[6..8].copy_from_slice(&0x0408u16.to_be_bytes());
    packet[20..28].copy_from_slice(&clock_id.to_be_bytes());
    packet[28..30].copy_from_slice(&32776u16.to_be_bytes());
    packet[32] = 5;
    packet[33] = 0xfe;
    packet[44..46].copy_from_slice(&37u16.to_be_bytes());
    packet[47] = priority_1;
    packet[48..52].copy_from_slice(&0xf8fe436au32.to_be_bytes());
    packet[52] = priority_2;
    packet[53..61].copy_from_slice(&clock_id.to_be_bytes());
    packet[63] = 160;
    packet
}

fn send_wakeup(
    sockets: &[BoundSocket],
    destination: SocketAddr,
    packet: &[u8],
) -> std::io::Result<()> {
    let socket = sockets
        .iter()
        .find(|socket| {
            socket.port == PtpPort::General
                && matches!(
                    (socket.family, destination),
                    (crate::net::IpFamily::V4, SocketAddr::V4(_))
                        | (crate::net::IpFamily::V6, SocketAddr::V6(_))
                )
        })
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "PTP general socket unavailable for wake-up",
            )
        })?;
    socket.socket.send_to(packet, destination)?;
    Ok(())
}

fn monotonic_time_ns() -> std::io::Result<u64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: time points to a valid timespec writable by clock_gettime.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &mut time) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64)
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    use crate::ptp::PtpIngressRouter;
    use crate::state::{DaemonState, MAX_CLIENTS, SILENT_CLOCK_ANNOUNCE_THRESHOLD};

    use super::{
        DaemonRuntime, RunOutcome, clear_shutdown_request, process_control_frame,
        process_periodic_maintenance, process_ptp_frame, request_shutdown, run_with_args,
        shutdown_requested,
    };

    fn encode_timestamp(seconds: u64, nanos: u32) -> [u8; 10] {
        [
            ((seconds >> 40) & 0xff) as u8,
            ((seconds >> 32) & 0xff) as u8,
            ((seconds >> 24) & 0xff) as u8,
            ((seconds >> 16) & 0xff) as u8,
            ((seconds >> 8) & 0xff) as u8,
            (seconds & 0xff) as u8,
            ((nanos >> 24) & 0xff) as u8,
            ((nanos >> 16) & 0xff) as u8,
            ((nanos >> 8) & 0xff) as u8,
            (nanos & 0xff) as u8,
        ]
    }

    fn make_ptp_packet(
        kind_nibble: u8,
        sequence_id: u16,
        correction_raw: i64,
        timestamp_seconds: u64,
        timestamp_nanos: u32,
    ) -> Vec<u8> {
        let message_len: u16 = 44;
        let mut packet = vec![0u8; 44];
        packet[0] = kind_nibble;
        packet[1] = 0x02;
        packet[2..4].copy_from_slice(&message_len.to_be_bytes());
        packet[8..16].copy_from_slice(&correction_raw.to_be_bytes());
        packet[20..28].copy_from_slice(&0x0102_0304_0506_0708_u64.to_be_bytes());
        packet[28..30].copy_from_slice(&1u16.to_be_bytes());
        packet[30..32].copy_from_slice(&sequence_id.to_be_bytes());
        packet[34..44].copy_from_slice(&encode_timestamp(timestamp_seconds, timestamp_nanos));
        packet
    }

    #[test]
    fn control_frames_update_state() {
        let mut state = DaemonState::default();
        process_control_frame(&mut state, "/kitchen T 192.168.1.10", 1_000)
            .expect("timing frame should succeed");
        process_control_frame(&mut state, "/kitchen B", 2_000).expect("begin should succeed");
        assert!(
            state
                .client("/kitchen")
                .expect("kitchen exists")
                .clock_is_active
        );
    }

    #[test]
    fn returns_error_if_client_limit_is_exceeded() {
        let mut state = DaemonState::default();
        for i in 0..MAX_CLIENTS {
            process_control_frame(&mut state, &format!("/room-{i} B"), 0)
                .expect("expected client within limit");
        }
        let err = process_control_frame(&mut state, "/room-overflow B", 0)
            .expect_err("overflow client should fail");
        assert_eq!(err.to_string(), "maximum client limit reached: 16");
    }

    #[test]
    fn ptp_sync_and_follow_up_frames_produce_offset_sample() {
        let mut router = PtpIngressRouter::default();
        let sender = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 319);

        let sync = make_ptp_packet(0x10, 7, 65_536, 100, 0);
        let follow_up = make_ptp_packet(0x18, 7, 2 * 65_536, 101, 100);

        assert!(process_ptp_frame(&mut router, sender, &sync, 50_000).is_none());
        let sample =
            process_ptp_frame(&mut router, sender, &follow_up, 50_300).expect("sample expected");
        assert_eq!(sample.sequence_id, 7);
        assert_eq!(sample.sync_reception_time_ns, 50_000);
        assert_eq!(
            sample.corrected_precise_origin_timestamp_ns,
            101_000_000_103
        );
    }

    #[test]
    fn malformed_ptp_frames_are_dropped() {
        let mut router = PtpIngressRouter::default();
        let sender = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 319);
        assert!(process_ptp_frame(&mut router, sender, &[0u8; 12], 1_000).is_none());
    }

    #[test]
    fn periodic_maintenance_schedules_wakeup_retries() {
        let mut state = DaemonState::default();
        let peer = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 200));
        for _ in 0..SILENT_CLOCK_ANNOUNCE_THRESHOLD {
            state
                .record_announce("/kitchen", peer, 0x1122)
                .expect("announce should apply");
        }

        let requests = process_periodic_maintenance(&mut state, 10_000_000_000);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].shm_interface_name, "/kitchen");
        assert_eq!(requests[0].attempt, 1);
    }

    #[test]
    fn run_with_args_supports_startup_and_shutdown_paths() {
        let started = run_with_args(vec!["nqptp-rs".to_string()], false)
            .expect("startup without shutdown should succeed");
        assert_eq!(started, RunOutcome::Started);

        let shutdown = run_with_args(vec!["nqptp-rs".to_string()], true)
            .expect("shutdown request should be handled");
        assert_eq!(shutdown, RunOutcome::ShutdownRequested);
    }

    #[test]
    fn shutdown_flag_can_be_toggled() {
        clear_shutdown_request();
        assert!(!shutdown_requested());
        request_shutdown();
        assert!(shutdown_requested());
        clear_shutdown_request();
    }

    #[test]
    fn runtime_processes_live_ptp_and_updates_shm() {
        let mut runtime = DaemonRuntime::new();
        let client = format!("/fixture-room-{}", std::process::id());
        runtime
            .process_control_frame(&format!("{client} T 192.168.10.20"), 1_000)
            .expect("timing control should apply");
        runtime
            .process_control_frame(&format!("{client} B"), 2_000)
            .expect("begin control should apply");

        let sender = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 10, 20)), 320);

        let mut announce = [0u8; 64];
        announce[0] = 0x1b;
        announce[2..4].copy_from_slice(&64u16.to_be_bytes());
        announce[20..28].copy_from_slice(&0x0102_0304_0506_0708u64.to_be_bytes());
        announce[53..61].copy_from_slice(&0x1122_3344_5566_7788u64.to_be_bytes());
        runtime
            .process_live_ptp_frame(sender, &announce, 4_999_999_999)
            .expect("announce should apply");
        let mut sync = make_ptp_packet(0x10, 11, 65_536, 100, 0);
        sync[20..28].copy_from_slice(&0x0102_0304_0506_0708_u64.to_be_bytes());
        runtime
            .process_live_ptp_frame(sender, &sync, 5_000_000_000)
            .expect("sync should apply");

        let mut follow_up = make_ptp_packet(0x18, 11, 2 * 65_536, 101, 9);
        follow_up[20..28].copy_from_slice(&0x0102_0304_0506_0708_u64.to_be_bytes());
        runtime
            .process_live_ptp_frame(sender, &follow_up, 5_000_000_100)
            .expect("follow_up should apply");

        let snapshot = runtime
            .shm_snapshot(&client)
            .expect("snapshot should be available");
        assert_eq!(snapshot.main.master_clock_id, 0x1122_3344_5566_7788);
        assert_eq!(snapshot.main, snapshot.secondary);
        runtime
            .process_control_frame(&format!("{client} T"), 6_000_000_000)
            .expect("clear should succeed");
        assert_eq!(
            runtime
                .shm_snapshot(&client)
                .expect("snapshot")
                .main
                .master_clock_id,
            0
        );
        runtime.shutdown().expect("cleanup");
    }

    #[test]
    fn control_and_ptp_datagrams_are_dispatched_and_cleared() {
        use crate::net::{BoundSocket, IpFamily, PtpPort};
        use std::net::UdpSocket;

        let control = UdpSocket::bind("127.0.0.1:0").expect("control bind");
        let ptp = UdpSocket::bind("127.0.0.1:0").expect("PTP bind");
        control.set_nonblocking(true).expect("control nonblocking");
        ptp.set_nonblocking(true).expect("PTP nonblocking");
        let control_addr = control.local_addr().expect("control address");
        let ptp_addr = ptp.local_addr().expect("PTP address");
        let sockets = [
            BoundSocket {
                family: IpFamily::V4,
                port: PtpPort::Control,
                bind_addr: control_addr,
                socket: control,
            },
            BoundSocket {
                family: IpFamily::V4,
                port: PtpPort::General,
                bind_addr: ptp_addr,
                socket: ptp,
            },
        ];
        let sender = UdpSocket::bind("127.0.0.1:0").expect("sender bind");
        let client = format!("/udp-fixture-{}", std::process::id());
        let other_client = format!("/udp-fixture-other-{}", std::process::id());
        sender
            .send_to(format!("{client} T 127.0.0.1\0").as_bytes(), control_addr)
            .expect("timing");
        sender
            .send_to(format!("{client} B").as_bytes(), control_addr)
            .expect("begin");
        sender
            .send_to(
                format!("{other_client} T 127.0.0.1").as_bytes(),
                control_addr,
            )
            .expect("other timing");
        sender
            .send_to(format!("{other_client} B").as_bytes(), control_addr)
            .expect("other begin");
        let mut announce = [0u8; 64];
        announce[0] = 0x1b;
        announce[2..4].copy_from_slice(&64u16.to_be_bytes());
        announce[20..28].copy_from_slice(&0x0102_0304_0506_0708u64.to_be_bytes());
        announce[53..61].copy_from_slice(&0x8877_6655_4433_2211u64.to_be_bytes());
        sender.send_to(&announce, ptp_addr).expect("announce");
        sender
            .send_to(&make_ptp_packet(0x10, 11, 0, 100, 0), ptp_addr)
            .expect("sync");
        sender
            .send_to(&make_ptp_packet(0x18, 11, 0, 100, 0), ptp_addr)
            .expect("follow-up");
        let mut runtime = DaemonRuntime::new();
        let mut buffer = [0u8; 4096];
        runtime
            .run_live_cycle(&sockets, &mut buffer, 1_000)
            .expect("cycle");
        assert_eq!(
            runtime
                .shm_snapshot(&client)
                .expect("snapshot")
                .main
                .master_clock_id,
            0x8877_6655_4433_2211
        );
        sender
            .send_to(format!("{client} T").as_bytes(), control_addr)
            .expect("clear");
        runtime
            .run_live_cycle(&sockets, &mut buffer, 2_000)
            .expect("clear cycle");
        assert_eq!(
            runtime
                .shm_snapshot(&client)
                .expect("snapshot")
                .main
                .master_clock_id,
            0
        );
        assert_eq!(
            runtime
                .shm_snapshot(&other_client)
                .expect("other snapshot")
                .main
                .master_clock_id,
            0x8877_6655_4433_2211
        );
        runtime.shutdown().expect("cleanup");
    }

    #[test]
    fn wakeup_announce_is_sent_from_general_socket() {
        use crate::net::{BoundSocket, IpFamily, PtpPort};
        use std::net::UdpSocket;
        let receiver = UdpSocket::bind("127.0.0.1:0").expect("receiver");
        receiver
            .set_read_timeout(Some(std::time::Duration::from_secs(1)))
            .expect("timeout");
        let sender = UdpSocket::bind("127.0.0.1:0").expect("sender");
        let sender_addr = sender.local_addr().expect("sender address");
        let sockets = [BoundSocket {
            family: IpFamily::V4,
            port: PtpPort::General,
            bind_addr: sender_addr,
            socket: sender,
        }];
        let packet = super::wakeup_announce(0x1234, 17, 18);
        super::send_wakeup(&sockets, receiver.local_addr().expect("address"), &packet)
            .expect("send");
        let mut received = [0u8; 64];
        let (size, _) = receiver.recv_from(&mut received).expect("receive");
        assert_eq!(size, 64);
        let crate::ptp::PtpMessage::Announce(announce) =
            crate::ptp::parse_ptp_message(&received).expect("parse")
        else {
            panic!("expected announce")
        };
        assert_eq!(announce.grandmaster_identity, 0x1234);
        assert_eq!(
            (
                announce.grandmaster_priority_1,
                announce.grandmaster_priority_2
            ),
            (17, 18)
        );
    }
}
