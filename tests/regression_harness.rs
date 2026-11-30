use nqptp_rs::control::{ControlCommand, parse_control_message};
use nqptp_rs::shm::{NQPTP_SHM_STRUCTURES_VERSION, ShmStructureSet, ShmWriter};
use nqptp_rs::state::DaemonState;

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
