use memmap2::{MmapMut, MmapOptions};
use std::collections::HashMap;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::{Ordering, fence};

pub const NQPTP_INTERFACE_NAME: &str = "/nqptp";
pub const NQPTP_SHM_STRUCTURES_VERSION: u16 = 11;
pub const NQPTP_CONTROL_PORT: u16 = 9000;
#[cfg(target_os = "linux")]
const SHM_DIRECTORY: &str = "/dev/shm";

#[derive(Debug)]
pub enum ShmError {
    InvalidInterfaceName(String),
    Io(std::io::Error),
}

impl core::fmt::Display for ShmError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidInterfaceName(name) => {
                write!(f, "invalid shared memory interface name: {name}")
            }
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ShmError {}

impl From<std::io::Error> for ShmError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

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

impl ShmStructure {
    pub fn new() -> Self {
        Self {
            version: NQPTP_SHM_STRUCTURES_VERSION,
            ..Default::default()
        }
    }
}

fn apply_ordered_update(target: &mut ShmStructure, next: Option<ShmStructureSet>) {
    target.main = next.unwrap_or_default();
    fence(Ordering::SeqCst);
    target.secondary = target.main;
    fence(Ordering::SeqCst);
}

fn shm_leaf_name(interface_name: &str) -> Result<&str, ShmError> {
    let leaf = interface_name.strip_prefix('/').unwrap_or(interface_name);
    if leaf.is_empty() || leaf.contains('/') {
        return Err(ShmError::InvalidInterfaceName(interface_name.to_string()));
    }
    Ok(leaf)
}

fn canonical_interface_name(interface_name: &str) -> Result<String, ShmError> {
    Ok(format!("/{}", shm_leaf_name(interface_name)?))
}

pub fn shm_backing_path(interface_name: &str) -> Result<PathBuf, ShmError> {
    Ok(shm_base_directory().join(shm_leaf_name(interface_name)?))
}

fn shm_backing_path_in_directory(
    interface_name: &str,
    base_directory: &Path,
) -> Result<PathBuf, ShmError> {
    Ok(base_directory.join(shm_leaf_name(interface_name)?))
}

fn shm_base_directory() -> PathBuf {
    if let Some(directory) = env::var_os("NQPTP_SHM_DIRECTORY") {
        return PathBuf::from(directory);
    }
    #[cfg(target_os = "linux")]
    {
        PathBuf::from(SHM_DIRECTORY)
    }
    #[cfg(not(target_os = "linux"))]
    {
        env::temp_dir().join("nqptp-rs-shm")
    }
}

#[derive(Debug, Default)]
pub struct ShmWriter {
    pub data: ShmStructure,
}

impl ShmWriter {
    pub fn new() -> Self {
        Self {
            data: ShmStructure::new(),
        }
    }

    pub fn update_master_clock_info(&mut self, next: Option<ShmStructureSet>) {
        apply_ordered_update(&mut self.data, next);
    }
}

#[derive(Debug)]
pub struct ShmMappedSegment {
    interface_name: String,
    path: PathBuf,
    map: MmapMut,
    _file: File,
}

impl ShmMappedSegment {
    pub fn create_or_open(interface_name: &str) -> Result<Self, ShmError> {
        let base_directory = shm_base_directory();
        Self::create_or_open_in_directory(interface_name, &base_directory)
    }

    pub fn create_or_open_in_directory(
        interface_name: &str,
        base_directory: &Path,
    ) -> Result<Self, ShmError> {
        let canonical_name = canonical_interface_name(interface_name)?;
        let path = shm_backing_path_in_directory(&canonical_name, base_directory)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)?;
        let required_len = size_of::<ShmStructure>() as u64;
        if file.metadata()?.len() < required_len {
            file.set_len(required_len)?;
        }

        let map = {
            // SAFETY: file is opened read/write and explicitly extended to
            // `size_of::<ShmStructure>()` before mapping.
            unsafe {
                MmapOptions::new()
                    .len(size_of::<ShmStructure>())
                    .map_mut(&file)?
            }
        };

        let mut segment = Self {
            interface_name: canonical_name,
            path,
            map,
            _file: file,
        };
        segment.initialize_version_if_needed();
        Ok(segment)
    }

    pub fn interface_name(&self) -> &str {
        &self.interface_name
    }

    pub fn backing_path(&self) -> &Path {
        &self.path
    }

    pub fn snapshot(&self) -> ShmStructure {
        *self.structure()
    }

    pub fn update_master_clock_info(
        &mut self,
        next: Option<ShmStructureSet>,
    ) -> Result<(), ShmError> {
        apply_ordered_update(self.structure_mut(), next);
        self.map.flush()?;
        Ok(())
    }

    pub fn unlink(&self) -> Result<(), ShmError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.into()),
        }
    }

    fn initialize_version_if_needed(&mut self) {
        let current = self.structure();
        if current.version != NQPTP_SHM_STRUCTURES_VERSION {
            *self.structure_mut() = ShmStructure::new();
        }
    }

    fn structure(&self) -> &ShmStructure {
        // SAFETY: map was created with at least `size_of::<ShmStructure>()`
        // bytes, and page-aligned mmap addresses satisfy ShmStructure alignment.
        unsafe { &*(self.map.as_ptr().cast::<ShmStructure>()) }
    }

    fn structure_mut(&mut self) -> &mut ShmStructure {
        // SAFETY: same reasoning as `structure`, plus unique mutable borrow of self.
        unsafe { &mut *(self.map.as_mut_ptr().cast::<ShmStructure>()) }
    }
}

#[derive(Debug, Default)]
pub struct ClientShmManager {
    segments: HashMap<String, ShmMappedSegment>,
}

impl ClientShmManager {
    pub fn create_or_open_client(
        &mut self,
        interface_name: &str,
    ) -> Result<&mut ShmMappedSegment, ShmError> {
        let canonical_name = canonical_interface_name(interface_name)?;
        if !self.segments.contains_key(&canonical_name) {
            let segment = ShmMappedSegment::create_or_open(&canonical_name)?;
            self.segments.insert(canonical_name.clone(), segment);
        }
        Ok(self
            .segments
            .get_mut(&canonical_name)
            .expect("segment must exist after insertion"))
    }

    pub fn remove_client(&mut self, interface_name: &str) -> Result<(), ShmError> {
        let canonical_name = canonical_interface_name(interface_name)?;
        if let Some(segment) = self.segments.remove(&canonical_name) {
            if let Err(err) = segment.unlink() {
                self.segments.insert(canonical_name, segment);
                return Err(err);
            }
            return Ok(());
        }
        let path = shm_backing_path(&canonical_name)?;
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        };
        Ok(())
    }

    pub fn remove_all_clients(&mut self) -> Result<(), ShmError> {
        let drained = std::mem::take(&mut self.segments);
        let mut failed = HashMap::new();
        let mut first_error: Option<ShmError> = None;
        for (name, segment) in drained {
            if let Err(err) = segment.unlink() {
                if first_error.is_none() {
                    first_error = Some(err);
                }
                failed.insert(name, segment);
            }
        }
        self.segments = failed;
        if let Some(err) = first_error {
            return Err(err);
        }
        Ok(())
    }

    pub fn client_count(&self) -> usize {
        self.segments.len()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ClientShmManager, NQPTP_SHM_STRUCTURES_VERSION, ShmMappedSegment, ShmStructure,
        ShmStructureSet, ShmWriter, shm_backing_path,
    };
    use std::mem::{align_of, offset_of, size_of};
    use std::path::PathBuf;

    fn unique_test_interface(prefix: &str) -> String {
        format!(
            "/nqptp-rs-{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before epoch")
                .as_nanos()
        )
    }

    #[test]
    fn shm_has_expected_version() {
        let shm = ShmStructure::new();
        assert_eq!(shm.version, NQPTP_SHM_STRUCTURES_VERSION);
    }

    #[test]
    fn writer_keeps_main_and_secondary_consistent() {
        let mut writer = ShmWriter::new();
        let set = ShmStructureSet {
            master_clock_id: 42,
            local_time: 100,
            local_to_master_time_offset: 200,
            clock_change_offset: 1,
            master_clock_start_time: 99,
        };
        writer.update_master_clock_info(Some(set));
        assert_eq!(writer.data.main, writer.data.secondary);
        assert_eq!(writer.data.main.master_clock_id, 42);
    }

    #[test]
    fn validates_shm_layout_size_alignment_and_offsets() {
        assert_eq!(size_of::<ShmStructureSet>(), 40);
        assert_eq!(align_of::<ShmStructureSet>(), 8);
        assert_eq!(size_of::<ShmStructure>(), 88);
        assert_eq!(align_of::<ShmStructure>(), 8);
        assert_eq!(offset_of!(ShmStructure, version), 0);
        assert_eq!(offset_of!(ShmStructure, main), 8);
        assert_eq!(offset_of!(ShmStructure, secondary), 48);
    }

    #[test]
    fn mapped_segment_lifecycle_create_write_reopen_unlink() {
        let interface = unique_test_interface("lifecycle");
        let mut segment =
            ShmMappedSegment::create_or_open(&interface).expect("segment create should succeed");
        assert_eq!(segment.interface_name(), interface);
        assert_eq!(segment.snapshot().version, NQPTP_SHM_STRUCTURES_VERSION);

        segment
            .update_master_clock_info(Some(ShmStructureSet {
                master_clock_id: 0xAABBCCDDEEFF0011,
                local_time: 111,
                local_to_master_time_offset: 222,
                clock_change_offset: 333,
                master_clock_start_time: 444,
            }))
            .expect("segment write should succeed");
        drop(segment);

        let reopened = ShmMappedSegment::create_or_open(&interface).expect("reopen should succeed");
        assert_eq!(reopened.snapshot().main.master_clock_id, 0xAABBCCDDEEFF0011);
        reopened.unlink().expect("unlink should succeed");

        let path = shm_backing_path(&interface).expect("path should resolve");
        assert!(!path.exists());
    }

    #[test]
    fn manager_removes_only_target_client_segment() {
        let mut manager = ClientShmManager::default();
        let kitchen = unique_test_interface("kitchen");
        let foyer = unique_test_interface("foyer");

        manager
            .create_or_open_client(&kitchen)
            .expect("kitchen segment should open");
        manager
            .create_or_open_client(&foyer)
            .expect("foyer segment should open");
        assert_eq!(manager.client_count(), 2);

        let foyer_path = shm_backing_path(&foyer).expect("foyer path should resolve");
        manager
            .remove_client(&foyer)
            .expect("foyer segment should remove");
        assert_eq!(manager.client_count(), 1);
        assert!(!foyer_path.exists());

        manager
            .remove_all_clients()
            .expect("remaining segments should remove");
    }

    #[test]
    fn can_create_segment_in_custom_directory() {
        let interface = unique_test_interface("custom-dir");
        let mut base = std::env::temp_dir();
        base.push(format!("nqptp-rs-shm-test-{}", std::process::id()));
        base.push(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before epoch")
                .as_nanos()
                .to_string(),
        );

        let mut segment = ShmMappedSegment::create_or_open_in_directory(&interface, &base)
            .expect("segment create in custom dir");
        assert!(segment.backing_path().starts_with(PathBuf::from(&base)));
        segment
            .update_master_clock_info(Some(ShmStructureSet {
                master_clock_id: 0xDEAD_BEEF,
                ..Default::default()
            }))
            .expect("custom dir write");
        assert_eq!(segment.snapshot().main.master_clock_id, 0xDEAD_BEEF);
        segment.unlink().expect("custom dir unlink");
    }

    #[test]
    fn normalizes_interface_name_and_deduplicates_manager_entries() {
        let mut manager = ClientShmManager::default();
        manager
            .create_or_open_client("kitchen")
            .expect("unprefixed interface name should normalize");
        manager
            .create_or_open_client("/kitchen")
            .expect("prefixed interface name should reuse same segment");
        assert_eq!(manager.client_count(), 1);
        assert_eq!(
            manager
                .create_or_open_client("/kitchen")
                .expect("segment should exist")
                .interface_name(),
            "/kitchen"
        );
        manager.remove_all_clients().expect("cleanup");
    }

    #[test]
    fn rejects_invalid_interface_names() {
        for invalid in ["", "/", "/kitchen/room", "kitchen/room"] {
            let err = ShmMappedSegment::create_or_open(invalid).expect_err("invalid name");
            assert!(matches!(err, super::ShmError::InvalidInterfaceName(_)));
        }
    }

    #[test]
    fn remove_client_unlinks_untracked_existing_segment() {
        let interface = unique_test_interface("untracked-remove");
        let segment = ShmMappedSegment::create_or_open(&interface).expect("segment create");
        let path = segment.backing_path().to_path_buf();
        drop(segment);
        assert!(path.exists());

        let mut manager = ClientShmManager::default();
        manager
            .remove_client(&interface)
            .expect("remove should unlink untracked file");
        assert!(!path.exists());
    }
}
