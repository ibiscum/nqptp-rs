pub const NQPTP_SHM_STRUCTURES_VERSION: u16 = 11;
pub const NQPTP_CONTROL_PORT: u16 = 9000;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShmStructureSet {
    pub master_clock_id: u64,
    pub local_time: u64,
    pub local_to_master_time_offset: u64,
    pub clock_change_offset: u64,
    pub master_clock_start_time: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShmStructure {
    pub version: u16,
    pub main: ShmStructureSet,
    pub secondary: ShmStructureSet,
}
