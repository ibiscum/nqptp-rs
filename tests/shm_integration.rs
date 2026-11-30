use nqptp_rs::shm::{
    ClientShmManager, NQPTP_SHM_STRUCTURES_VERSION, ShmMappedSegment, ShmStructureSet,
    shm_backing_path,
};

fn unique_interface(prefix: &str) -> String {
    format!(
        "/nqptp-rs-it-{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time before epoch")
            .as_nanos()
    )
}

#[test]
fn shm_version_and_double_write_consistency_are_preserved() {
    let interface = unique_interface("consistency");
    let mut segment = ShmMappedSegment::create_or_open(&interface).expect("segment should open");
    assert_eq!(segment.snapshot().version, NQPTP_SHM_STRUCTURES_VERSION);

    segment
        .update_master_clock_info(Some(ShmStructureSet {
            master_clock_id: 0x1234,
            local_time: 55,
            local_to_master_time_offset: 66,
            clock_change_offset: 77,
            master_clock_start_time: 88,
        }))
        .expect("write should succeed");
    let snapshot = segment.snapshot();
    assert_eq!(snapshot.main, snapshot.secondary);
    assert_eq!(snapshot.main.master_clock_id, 0x1234);

    segment
        .update_master_clock_info(None)
        .expect("clear should succeed");
    let cleared = segment.snapshot();
    assert_eq!(cleared.main, cleared.secondary);
    assert_eq!(cleared.main.master_clock_id, 0);

    segment.unlink().expect("cleanup should succeed");
}

#[test]
fn shm_manager_keeps_client_segments_isolated() {
    let kitchen = unique_interface("kitchen");
    let foyer = unique_interface("foyer");
    let kitchen_path = shm_backing_path(&kitchen).expect("kitchen path should resolve");
    let foyer_path = shm_backing_path(&foyer).expect("foyer path should resolve");

    let mut manager = ClientShmManager::default();
    manager
        .create_or_open_client(&kitchen)
        .expect("kitchen create should succeed")
        .update_master_clock_info(Some(ShmStructureSet {
            master_clock_id: 0xAAAAAAAAAAAAAAAA,
            ..Default::default()
        }))
        .expect("kitchen write should succeed");
    manager
        .create_or_open_client(&foyer)
        .expect("foyer create should succeed")
        .update_master_clock_info(Some(ShmStructureSet {
            master_clock_id: 0xBBBBBBBBBBBBBBBB,
            ..Default::default()
        }))
        .expect("foyer write should succeed");

    let kitchen_snapshot = manager
        .create_or_open_client(&kitchen)
        .expect("kitchen reopen should succeed")
        .snapshot();
    let foyer_snapshot = manager
        .create_or_open_client(&foyer)
        .expect("foyer reopen should succeed")
        .snapshot();

    assert_eq!(kitchen_snapshot.main.master_clock_id, 0xAAAAAAAAAAAAAAAA);
    assert_eq!(foyer_snapshot.main.master_clock_id, 0xBBBBBBBBBBBBBBBB);

    manager
        .remove_client(&foyer)
        .expect("foyer remove should succeed");
    assert!(!foyer_path.exists());
    assert!(kitchen_path.exists());

    manager
        .remove_all_clients()
        .expect("remove all should succeed");
}
