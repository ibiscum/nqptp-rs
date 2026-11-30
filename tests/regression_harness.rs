use nqptp_rs::control::{ControlCommand, parse_control_message};
use nqptp_rs::daemon::{DaemonRuntime, process_periodic_maintenance, process_ptp_frame};
use nqptp_rs::ptp::PtpIngressRouter;
use nqptp_rs::shm::{NQPTP_SHM_STRUCTURES_VERSION, ShmStructureSet, ShmWriter};
use nqptp_rs::state::{
    DaemonState, MAX_WAKEUP_RETRIES, SILENT_CLOCK_ANNOUNCE_THRESHOLD, WAKEUP_RETRY_INTERVAL_NS,
};
use nqptp_rs::timing::{PublicationDecision, TimingSample, TimingSmoother};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

#[test]
fn control_parser_and_state_transitions_are_covered() {
    let mut state = DaemonState::default();

    let timing =
        parse_control_message("/kitchen T 192.168.1.10 192.168.1.11").expect("timing parse");
    assert_eq!(
        timing.command,
        ControlCommand::Timing {
            peers: vec!["192.168.1.10".to_string(), "192.168.1.11".to_string()]
        }
    );
    state
        .apply_control_message(&timing, 1_000_000_000)
        .expect("timing state update");
    let kitchen = state.client("/kitchen").expect("kitchen client");
    assert_eq!(kitchen.clock_sources.len(), 2);
    assert!(!kitchen.clock_is_active);

    let begin = parse_control_message("/kitchen B").expect("begin parse");
    state
        .apply_control_message(&begin, 1_500_000_000)
        .expect("begin state update");
    let kitchen = state.client("/kitchen").expect("kitchen client");
    assert!(kitchen.clock_is_active);

    let end = parse_control_message("/kitchen E").expect("end parse");
    state
        .apply_control_message(&end, 2_000_000_000)
        .expect("end state update");
    let kitchen = state.client("/kitchen").expect("kitchen client");
    assert!(!kitchen.clock_is_active);
    assert_eq!(kitchen.clock_validity_expiration_time, 4_250_000_000);

    assert!(parse_control_message("/kitchen B extra").is_err());
    assert!(parse_control_message("/kitchen X").is_err());
}

#[test]
fn multi_client_isolation_keeps_independent_shm_views() {
    let mut state = DaemonState::default();
    let mut shm_by_client = std::collections::HashMap::from([
        ("/kitchen".to_string(), ShmWriter::new()),
        ("/foyer".to_string(), ShmWriter::new()),
    ]);

    state
        .apply_control_message(
            &parse_control_message("/kitchen T 192.168.1.10").expect("kitchen timing"),
            1_000,
        )
        .expect("kitchen timing apply");
    state
        .apply_control_message(
            &parse_control_message("/foyer T 192.168.1.20").expect("foyer timing"),
            1_000,
        )
        .expect("foyer timing apply");
    state
        .apply_control_message(
            &parse_control_message("/kitchen B").expect("kitchen begin"),
            2_000,
        )
        .expect("kitchen begin apply");
    state
        .apply_control_message(
            &parse_control_message("/foyer B").expect("foyer begin"),
            2_000,
        )
        .expect("foyer begin apply");

    shm_by_client
        .get_mut("/kitchen")
        .expect("kitchen shm")
        .update_master_clock_info(Some(ShmStructureSet {
            master_clock_id: 0xAAAAAAAAAAAAAAAA,
            ..Default::default()
        }));
    shm_by_client
        .get_mut("/foyer")
        .expect("foyer shm")
        .update_master_clock_info(Some(ShmStructureSet {
            master_clock_id: 0xBBBBBBBBBBBBBBBB,
            ..Default::default()
        }));

    state
        .apply_control_message(
            &parse_control_message("/foyer T").expect("foyer stop"),
            3_000,
        )
        .expect("foyer stop apply");
    shm_by_client
        .get_mut("/foyer")
        .expect("foyer shm")
        .update_master_clock_info(None);

    assert_eq!(
        shm_by_client
            .get("/foyer")
            .expect("foyer shm")
            .data
            .main
            .master_clock_id,
        0
    );
    assert_eq!(
        shm_by_client
            .get("/kitchen")
            .expect("kitchen shm")
            .data
            .main
            .master_clock_id,
        0xAAAAAAAAAAAAAAAA
    );
    assert_eq!(
        shm_by_client
            .get("/kitchen")
            .expect("kitchen shm")
            .data
            .main,
        shm_by_client
            .get("/kitchen")
            .expect("kitchen shm")
            .data
            .secondary
    );
}

#[test]
fn shm_version_and_consistency_are_regression_guarded() {
    let mut writer = ShmWriter::new();
    assert_eq!(writer.data.version, NQPTP_SHM_STRUCTURES_VERSION);

    writer.update_master_clock_info(Some(ShmStructureSet {
        master_clock_id: 0x1234,
        local_time: 77,
        local_to_master_time_offset: 99,
        clock_change_offset: 1,
        master_clock_start_time: 2,
    }));
    assert_eq!(writer.data.main, writer.data.secondary);

    writer.update_master_clock_info(None);
    assert_eq!(writer.data.main, writer.data.secondary);
    assert_eq!(writer.data.main.master_clock_id, 0);
}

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
    source_clock_identity: u64,
    sequence_id: u16,
    correction_raw: i64,
    seconds: u64,
    nanos: u32,
) -> Vec<u8> {
    let message_len: u16 = 44;
    let mut packet = vec![0u8; message_len as usize];
    packet[0] = kind_nibble;
    packet[1] = 0x02;
    packet[2..4].copy_from_slice(&message_len.to_be_bytes());
    packet[8..16].copy_from_slice(&correction_raw.to_be_bytes());
    packet[20..28].copy_from_slice(&source_clock_identity.to_be_bytes());
    packet[28..30].copy_from_slice(&1u16.to_be_bytes());
    packet[30..32].copy_from_slice(&sequence_id.to_be_bytes());
    packet[34..44].copy_from_slice(&encode_timestamp(seconds, nanos));
    packet
}

#[test]
fn ptp_ingress_routes_by_sender_and_message_type() {
    let mut router = PtpIngressRouter::default();
    let sender = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)), 319);
    let source_clock = 0x0102_0304_0506_0708_u64;
    let sync = make_ptp_packet(0x10, source_clock, 123, 65_536, 150, 0);
    let follow_up = make_ptp_packet(0x18, source_clock, 123, 2 * 65_536, 151, 9);

    assert!(process_ptp_frame(&mut router, sender, &sync, 5_000_000).is_none());
    let sample = process_ptp_frame(&mut router, sender, &follow_up, 5_000_100)
        .expect("follow_up should derive an offset sample");
    assert_eq!(sample.sender_ip, sender.ip());
    assert_eq!(sample.source_clock_identity, source_clock);
    assert_eq!(sample.sequence_id, 123);
    assert_eq!(sample.sync_reception_time_ns, 5_000_000);
    assert_eq!(
        sample.corrected_precise_origin_timestamp_ns,
        151_000_000_012
    );
}

#[test]
fn malformed_ptp_packets_are_regression_guarded() {
    let mut router = PtpIngressRouter::default();
    let sender = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 25)), 320);
    assert!(process_ptp_frame(&mut router, sender, &[0; 8], 77).is_none());
}

#[test]
fn timing_core_tracks_grandmaster_change_and_activity_gating() {
    let mut smoother = TimingSmoother::new();

    let first = smoother
        .apply(
            TimingSample {
                reception_time_ns: 1_000_000_000,
                corrected_precise_origin_time_ns: 1_000_000_080,
            },
            0xAAAA_BBBB_CCCC_DDDD,
            true,
        )
        .expect("first timing sample should apply");
    let PublicationDecision::Publish(first_shm) = first.publication else {
        panic!("active clock should publish shm payload");
    };
    assert_eq!(first_shm.master_clock_id, 0xAAAA_BBBB_CCCC_DDDD);

    let second = smoother
        .apply(
            TimingSample {
                reception_time_ns: 1_500_000_000,
                corrected_precise_origin_time_ns: 1_499_999_900,
            },
            0xEEEE_FFFF_1111_2222,
            false,
        )
        .expect("second timing sample should apply");
    assert_eq!(second.grandmaster_change_offset_ns, 180);
    assert!(matches!(second.publication, PublicationDecision::Clear));
}

#[test]
fn silent_clock_maintenance_retries_are_bounded_and_isolated() {
    let mut state = DaemonState::default();
    let kitchen_peer = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 80));
    let foyer_peer = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 81));

    for _ in 0..SILENT_CLOCK_ANNOUNCE_THRESHOLD {
        state
            .record_announce("/kitchen", kitchen_peer, 0x1111)
            .expect("kitchen announce");
    }
    state
        .record_announce("/foyer", foyer_peer, 0x2222)
        .expect("foyer announce");

    let mut now = 5_000_000_000;
    for expected_attempt in 1..=MAX_WAKEUP_RETRIES {
        let requests = process_periodic_maintenance(&mut state, now);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].shm_interface_name, "/kitchen");
        assert_eq!(requests[0].attempt, expected_attempt);
        now += WAKEUP_RETRY_INTERVAL_NS;
    }

    assert!(process_periodic_maintenance(&mut state, now).is_empty());
}

#[test]
fn timing_fixture_replay_is_deterministic() {
    let mut smoother = TimingSmoother::new();
    let grandmaster = 0xABCD_EF01_2345_6789_u64;
    let fixture = [
        TimingSample {
            reception_time_ns: 1_000_000_000,
            corrected_precise_origin_time_ns: 1_000_000_100,
        },
        TimingSample {
            reception_time_ns: 1_100_000_000,
            corrected_precise_origin_time_ns: 1_100_000_130,
        },
        TimingSample {
            reception_time_ns: 1_200_000_000,
            corrected_precise_origin_time_ns: 1_200_000_070,
        },
        TimingSample {
            reception_time_ns: 3_000_000_000,
            corrected_precise_origin_time_ns: 3_000_000_226,
        },
    ];
    let expected_smoothed = [100_i64, 130, 130, 136];

    for (sample, expected) in fixture.into_iter().zip(expected_smoothed) {
        let update = smoother
            .apply(sample, grandmaster, true)
            .expect("fixture sample should apply");
        assert_eq!(update.smoothed_offset_ns, expected);
    }
}

#[test]
fn live_packet_fixture_playback_updates_client_shm() {
    let mut runtime = DaemonRuntime::new();
    let client = format!("/fixture-playback-{}", std::process::id());
    runtime
        .process_control_frame(&format!("{client} T 192.168.42.10"), 1_000)
        .expect("timing control should apply");
    runtime
        .process_control_frame(&format!("{client} B"), 2_000)
        .expect("begin control should apply");

    let source_clock = 0x8899_AABB_CCDD_EEFF_u64;
    let sender = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 42, 10)), 319);
    let mut announce = [0u8; 64];
    announce[0] = 0x1b;
    announce[2..4].copy_from_slice(&64u16.to_be_bytes());
    announce[20..28].copy_from_slice(&source_clock.to_be_bytes());
    announce[53..61].copy_from_slice(&source_clock.to_be_bytes());
    runtime
        .process_live_ptp_frame(sender, &announce, 7_999_999_999)
        .expect("announce should apply");
    let sync = make_ptp_packet(0x10, source_clock, 7, 65_536, 200, 0);
    let follow_up = make_ptp_packet(0x18, source_clock, 7, 2 * 65_536, 200, 20);
    runtime
        .process_live_ptp_frame(sender, &sync, 8_000_000_000)
        .expect("sync should apply");
    runtime
        .process_live_ptp_frame(sender, &follow_up, 8_000_000_100)
        .expect("follow_up should apply");

    let snapshot = runtime
        .shm_snapshot(&client)
        .expect("fixture playback snapshot should be present");
    assert_eq!(snapshot.main.master_clock_id, source_clock);
    assert_eq!(snapshot.main, snapshot.secondary);
    runtime.shutdown().expect("fixture cleanup");
}
