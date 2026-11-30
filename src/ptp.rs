use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;

use crate::timing::{apply_correction_ns, normalize_correction_field_raw};

pub const PTP_COMMON_HEADER_LEN: usize = 34;
const PTP_SYNC_PAYLOAD_LEN: usize = 10;
const PTP_FOLLOW_UP_PAYLOAD_LEN: usize = 10;
const PTP_ANNOUNCE_PAYLOAD_LEN: usize = 30;
pub const MAX_PENDING_SYNCS: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtpMessageKind {
    Sync,
    FollowUp,
    Announce,
    Other(u8),
}

impl PtpMessageKind {
    pub fn from_transport_specific_and_message_id(first_byte: u8) -> Self {
        match first_byte & 0x0f {
            0x0 => Self::Sync,
            0x8 => Self::FollowUp,
            0xb => Self::Announce,
            other => Self::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtpHeader {
    pub kind: PtpMessageKind,
    pub message_length: u16,
    pub correction_field_raw: i64,
    pub source_clock_identity: u64,
    pub source_port_id: u16,
    pub sequence_id: u16,
}

impl PtpHeader {
    pub fn correction_field_ns(self) -> i64 {
        normalize_correction_field_raw(self.correction_field_raw)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtpSyncMessage {
    pub header: PtpHeader,
    pub origin_timestamp_ns: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtpFollowUpMessage {
    pub header: PtpHeader,
    pub precise_origin_timestamp_ns: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtpAnnounceMessage {
    pub header: PtpHeader,
    pub grandmaster_priority_1: u8,
    pub grandmaster_clock_quality: u32,
    pub grandmaster_priority_2: u8,
    pub grandmaster_identity: u64,
    pub steps_removed: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtpMessage {
    Sync(PtpSyncMessage),
    FollowUp(PtpFollowUpMessage),
    Announce(PtpAnnounceMessage),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtpParseError {
    TruncatedPacket {
        kind: PtpMessageKind,
        expected_at_least: usize,
        actual: usize,
    },
    DeclaredLengthTooSmall {
        declared: u16,
    },
    DeclaredLengthExceedsPacket {
        declared: u16,
        actual: usize,
    },
    InvalidTimestampNanoseconds {
        nanos: u32,
    },
    TimestampSecondsOverflow {
        seconds: u64,
    },
    UnsupportedMessageType {
        kind: PtpMessageKind,
    },
}

impl core::fmt::Display for PtpParseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TruncatedPacket {
                kind,
                expected_at_least,
                actual,
            } => write!(
                f,
                "truncated {:?} packet: expected at least {expected_at_least} bytes, got {actual}",
                kind
            ),
            Self::DeclaredLengthTooSmall { declared } => {
                write!(f, "declared PTP message length {declared} is too small")
            }
            Self::DeclaredLengthExceedsPacket { declared, actual } => write!(
                f,
                "declared PTP message length {declared} exceeds packet size {actual}"
            ),
            Self::InvalidTimestampNanoseconds { nanos } => {
                write!(f, "invalid PTP timestamp nanoseconds field: {nanos}")
            }
            Self::TimestampSecondsOverflow { seconds } => {
                write!(
                    f,
                    "PTP timestamp seconds overflow after ns conversion: {seconds}"
                )
            }
            Self::UnsupportedMessageType { kind } => {
                write!(f, "unsupported PTP message type: {:?}", kind)
            }
        }
    }
}

impl std::error::Error for PtpParseError {}

pub fn parse_ptp_message(packet: &[u8]) -> Result<PtpMessage, PtpParseError> {
    let header = parse_header(packet)?;
    let declared_len = usize::from(header.message_length);
    if declared_len > packet.len() {
        return Err(PtpParseError::DeclaredLengthExceedsPacket {
            declared: header.message_length,
            actual: packet.len(),
        });
    }
    let frame = &packet[..declared_len];

    match header.kind {
        PtpMessageKind::Sync => {
            ensure_minimum_len(
                frame,
                header.kind,
                PTP_COMMON_HEADER_LEN + PTP_SYNC_PAYLOAD_LEN,
            )?;
            let origin_timestamp_ns = parse_ptp_timestamp_ns(
                &frame[PTP_COMMON_HEADER_LEN..PTP_COMMON_HEADER_LEN + PTP_SYNC_PAYLOAD_LEN],
            )?;
            Ok(PtpMessage::Sync(PtpSyncMessage {
                header,
                origin_timestamp_ns,
            }))
        }
        PtpMessageKind::FollowUp => {
            ensure_minimum_len(
                frame,
                header.kind,
                PTP_COMMON_HEADER_LEN + PTP_FOLLOW_UP_PAYLOAD_LEN,
            )?;
            let precise_origin_timestamp_ns = parse_ptp_timestamp_ns(
                &frame[PTP_COMMON_HEADER_LEN..PTP_COMMON_HEADER_LEN + PTP_FOLLOW_UP_PAYLOAD_LEN],
            )?;
            Ok(PtpMessage::FollowUp(PtpFollowUpMessage {
                header,
                precise_origin_timestamp_ns,
            }))
        }
        PtpMessageKind::Announce => {
            ensure_minimum_len(
                frame,
                header.kind,
                PTP_COMMON_HEADER_LEN + PTP_ANNOUNCE_PAYLOAD_LEN,
            )?;
            let offset = PTP_COMMON_HEADER_LEN;
            Ok(PtpMessage::Announce(PtpAnnounceMessage {
                header,
                grandmaster_priority_1: frame[offset + 13],
                grandmaster_clock_quality: u32::from_be_bytes([
                    frame[offset + 14],
                    frame[offset + 15],
                    frame[offset + 16],
                    frame[offset + 17],
                ]),
                grandmaster_priority_2: frame[offset + 18],
                grandmaster_identity: u64::from_be_bytes([
                    frame[offset + 19],
                    frame[offset + 20],
                    frame[offset + 21],
                    frame[offset + 22],
                    frame[offset + 23],
                    frame[offset + 24],
                    frame[offset + 25],
                    frame[offset + 26],
                ]),
                steps_removed: u16::from_be_bytes([frame[offset + 27], frame[offset + 28]]),
            }))
        }
        kind => Err(PtpParseError::UnsupportedMessageType { kind }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffsetDerivationSample {
    pub sender_ip: IpAddr,
    pub source_clock_identity: u64,
    pub sequence_id: u16,
    pub sync_reception_time_ns: u64,
    pub corrected_precise_origin_timestamp_ns: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtpIngressEvent {
    Announce(PtpAnnounceMessage),
    SyncSeen(PtpSyncMessage),
    OffsetDerivable(OffsetDerivationSample),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtpIngressError {
    Parse(PtpParseError),
    FollowUpWithoutMatchingSync {
        sender_ip: IpAddr,
        source_clock_identity: u64,
        sequence_id: u16,
    },
    CorrectedOriginOverflow {
        precise_origin_timestamp_ns: u64,
        correction_ns: i64,
    },
}

impl core::fmt::Display for PtpIngressError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Parse(err) => write!(f, "{err}"),
            Self::FollowUpWithoutMatchingSync {
                sender_ip,
                source_clock_identity,
                sequence_id,
            } => write!(
                f,
                "follow_up without matching sync from {sender_ip} for source clock {source_clock_identity:#018x} seq {sequence_id}"
            ),
            Self::CorrectedOriginOverflow {
                precise_origin_timestamp_ns,
                correction_ns,
            } => write!(
                f,
                "follow_up corrected origin timestamp overflow: precise_origin={precise_origin_timestamp_ns}, correction_ns={correction_ns}"
            ),
        }
    }
}

impl std::error::Error for PtpIngressError {}

impl From<PtpParseError> for PtpIngressError {
    fn from(value: PtpParseError) -> Self {
        Self::Parse(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PendingSyncKey {
    sender_ip: IpAddr,
    source_clock_identity: u64,
    source_port_id: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingSync {
    sequence_id: u16,
    reception_time_ns: u64,
    correction_ns: i64,
    insert_order: u64,
}

#[derive(Debug, Default)]
pub struct PtpIngressRouter {
    pending_syncs: HashMap<PendingSyncKey, PendingSync>,
    insertion_order: VecDeque<(u64, PendingSyncKey)>,
    next_insert_order: u64,
}

impl PtpIngressRouter {
    pub fn ingest_packet(
        &mut self,
        sender_ip: IpAddr,
        packet: &[u8],
        reception_time_ns: u64,
    ) -> Result<PtpIngressEvent, PtpIngressError> {
        match parse_ptp_message(packet)? {
            PtpMessage::Announce(announce) => Ok(PtpIngressEvent::Announce(announce)),
            PtpMessage::Sync(sync) => {
                let key = PendingSyncKey {
                    sender_ip,
                    source_clock_identity: sync.header.source_clock_identity,
                    source_port_id: sync.header.source_port_id,
                };
                let insert_order = self.next_insert_order;
                self.next_insert_order = self.next_insert_order.wrapping_add(1);
                self.pending_syncs.insert(
                    key,
                    PendingSync {
                        sequence_id: sync.header.sequence_id,
                        reception_time_ns,
                        correction_ns: sync.header.correction_field_ns(),
                        insert_order,
                    },
                );
                self.insertion_order.push_back((insert_order, key));
                self.prune_pending_syncs();
                Ok(PtpIngressEvent::SyncSeen(sync))
            }
            PtpMessage::FollowUp(follow_up) => {
                let key = PendingSyncKey {
                    sender_ip,
                    source_clock_identity: follow_up.header.source_clock_identity,
                    source_port_id: follow_up.header.source_port_id,
                };
                let Some(sync) = self.pending_syncs.remove(&key) else {
                    return Err(PtpIngressError::FollowUpWithoutMatchingSync {
                        sender_ip,
                        source_clock_identity: follow_up.header.source_clock_identity,
                        sequence_id: follow_up.header.sequence_id,
                    });
                };
                if sync.sequence_id != follow_up.header.sequence_id {
                    return Err(PtpIngressError::FollowUpWithoutMatchingSync {
                        sender_ip,
                        source_clock_identity: follow_up.header.source_clock_identity,
                        sequence_id: follow_up.header.sequence_id,
                    });
                }

                let correction_ns = sync.correction_ns + follow_up.header.correction_field_ns();
                let corrected_precise_origin_timestamp_ns =
                    apply_correction_ns(follow_up.precise_origin_timestamp_ns, correction_ns)
                        .map_err(|_| PtpIngressError::CorrectedOriginOverflow {
                            precise_origin_timestamp_ns: follow_up.precise_origin_timestamp_ns,
                            correction_ns,
                        })?;

                Ok(PtpIngressEvent::OffsetDerivable(OffsetDerivationSample {
                    sender_ip,
                    source_clock_identity: follow_up.header.source_clock_identity,
                    sequence_id: follow_up.header.sequence_id,
                    sync_reception_time_ns: sync.reception_time_ns,
                    corrected_precise_origin_timestamp_ns,
                }))
            }
        }
    }

    pub fn pending_sync_count(&self) -> usize {
        self.pending_syncs.len()
    }

    fn prune_pending_syncs(&mut self) {
        while self.insertion_order.len() > MAX_PENDING_SYNCS {
            let Some((insert_order, key)) = self.insertion_order.pop_front() else {
                break;
            };
            if self
                .pending_syncs
                .get(&key)
                .is_some_and(|entry| entry.insert_order == insert_order)
            {
                self.pending_syncs.remove(&key);
            }
        }
    }
}

fn parse_header(packet: &[u8]) -> Result<PtpHeader, PtpParseError> {
    if packet.len() < PTP_COMMON_HEADER_LEN {
        let kind = packet
            .first()
            .copied()
            .map(PtpMessageKind::from_transport_specific_and_message_id)
            .unwrap_or(PtpMessageKind::Other(0));
        return Err(PtpParseError::TruncatedPacket {
            kind,
            expected_at_least: PTP_COMMON_HEADER_LEN,
            actual: packet.len(),
        });
    }
    let kind = PtpMessageKind::from_transport_specific_and_message_id(packet[0]);
    let message_length = u16::from_be_bytes([packet[2], packet[3]]);
    if usize::from(message_length) < PTP_COMMON_HEADER_LEN {
        return Err(PtpParseError::DeclaredLengthTooSmall {
            declared: message_length,
        });
    }
    Ok(PtpHeader {
        kind,
        message_length,
        correction_field_raw: i64::from_be_bytes([
            packet[8], packet[9], packet[10], packet[11], packet[12], packet[13], packet[14],
            packet[15],
        ]),
        source_clock_identity: u64::from_be_bytes([
            packet[20], packet[21], packet[22], packet[23], packet[24], packet[25], packet[26],
            packet[27],
        ]),
        source_port_id: u16::from_be_bytes([packet[28], packet[29]]),
        sequence_id: u16::from_be_bytes([packet[30], packet[31]]),
    })
}

fn parse_ptp_timestamp_ns(bytes: &[u8]) -> Result<u64, PtpParseError> {
    let seconds = (u64::from(bytes[0]) << 40)
        | (u64::from(bytes[1]) << 32)
        | (u64::from(bytes[2]) << 24)
        | (u64::from(bytes[3]) << 16)
        | (u64::from(bytes[4]) << 8)
        | u64::from(bytes[5]);
    let nanos = u32::from_be_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]);
    if nanos >= 1_000_000_000 {
        return Err(PtpParseError::InvalidTimestampNanoseconds { nanos });
    }
    let seconds_ns = seconds
        .checked_mul(1_000_000_000)
        .ok_or(PtpParseError::TimestampSecondsOverflow { seconds })?;
    seconds_ns
        .checked_add(u64::from(nanos))
        .ok_or(PtpParseError::TimestampSecondsOverflow { seconds })
}

fn ensure_minimum_len(
    packet: &[u8],
    kind: PtpMessageKind,
    expected_at_least: usize,
) -> Result<(), PtpParseError> {
    if packet.len() < expected_at_least {
        return Err(PtpParseError::TruncatedPacket {
            kind,
            expected_at_least,
            actual: packet.len(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::{
        PTP_COMMON_HEADER_LEN, PtpIngressError, PtpIngressEvent, PtpIngressRouter, PtpMessageKind,
        parse_ptp_message,
    };

    fn encode_timestamp(seconds: u64, nanos: u32) -> [u8; 10] {
        let seconds = seconds & 0x0000_FFFF_FFFF_FFFF;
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

    fn make_header(
        kind_nibble: u8,
        message_len: u16,
        sequence_id: u16,
        correction_raw: i64,
        source_clock_identity: u64,
        source_port_id: u16,
    ) -> [u8; PTP_COMMON_HEADER_LEN] {
        let mut header = [0u8; PTP_COMMON_HEADER_LEN];
        header[0] = kind_nibble;
        header[1] = 0x02;
        header[2..4].copy_from_slice(&message_len.to_be_bytes());
        header[8..16].copy_from_slice(&correction_raw.to_be_bytes());
        header[20..28].copy_from_slice(&source_clock_identity.to_be_bytes());
        header[28..30].copy_from_slice(&source_port_id.to_be_bytes());
        header[30..32].copy_from_slice(&sequence_id.to_be_bytes());
        header
    }

    fn make_sync(sequence_id: u16, correction_raw: i64, seconds: u64, nanos: u32) -> Vec<u8> {
        make_sync_with_source(
            sequence_id,
            correction_raw,
            seconds,
            nanos,
            0x0102_0304_0506_0708_u64,
            1,
        )
    }

    fn make_sync_with_source(
        sequence_id: u16,
        correction_raw: i64,
        seconds: u64,
        nanos: u32,
        source_clock_identity: u64,
        source_port_id: u16,
    ) -> Vec<u8> {
        let message_len = (PTP_COMMON_HEADER_LEN + 10) as u16;
        let mut packet = Vec::with_capacity(message_len as usize);
        packet.extend_from_slice(&make_header(
            0x10,
            message_len,
            sequence_id,
            correction_raw,
            source_clock_identity,
            source_port_id,
        ));
        packet.extend_from_slice(&encode_timestamp(seconds, nanos));
        packet
    }

    fn make_follow_up(sequence_id: u16, correction_raw: i64, seconds: u64, nanos: u32) -> Vec<u8> {
        make_follow_up_with_source(
            sequence_id,
            correction_raw,
            seconds,
            nanos,
            0x0102_0304_0506_0708_u64,
            1,
        )
    }

    fn make_follow_up_with_source(
        sequence_id: u16,
        correction_raw: i64,
        seconds: u64,
        nanos: u32,
        source_clock_identity: u64,
        source_port_id: u16,
    ) -> Vec<u8> {
        let message_len = (PTP_COMMON_HEADER_LEN + 10) as u16;
        let mut packet = Vec::with_capacity(message_len as usize);
        packet.extend_from_slice(&make_header(
            0x18,
            message_len,
            sequence_id,
            correction_raw,
            source_clock_identity,
            source_port_id,
        ));
        packet.extend_from_slice(&encode_timestamp(seconds, nanos));
        packet
    }

    fn make_announce() -> Vec<u8> {
        let message_len = (PTP_COMMON_HEADER_LEN + 30) as u16;
        let mut packet = Vec::with_capacity(message_len as usize);
        packet.extend_from_slice(&make_header(
            0x1b,
            message_len,
            9,
            0,
            0x0102_0304_0506_0708_u64,
            1,
        ));
        packet.extend_from_slice(&[0; 13]);
        packet.push(248);
        packet.extend_from_slice(&0x1122_3344_u32.to_be_bytes());
        packet.push(248);
        packet.extend_from_slice(&0xAABB_CCDD_EEFF_0011_u64.to_be_bytes());
        packet.extend_from_slice(&7u16.to_be_bytes());
        packet.push(0x20);
        packet
    }

    #[test]
    fn parses_follow_up_and_extracts_timestamp() {
        let packet = make_follow_up(7, 65_536 * 3, 10, 250);
        let parsed = parse_ptp_message(&packet).expect("follow_up should parse");
        let super::PtpMessage::FollowUp(follow_up) = parsed else {
            panic!("expected follow_up");
        };
        assert_eq!(follow_up.header.kind, PtpMessageKind::FollowUp);
        assert_eq!(follow_up.header.sequence_id, 7);
        assert_eq!(follow_up.header.correction_field_ns(), 3);
        assert_eq!(follow_up.precise_origin_timestamp_ns, 10_000_000_250);
    }

    #[test]
    fn parses_announce_required_fields() {
        let parsed = parse_ptp_message(&make_announce()).expect("announce should parse");
        let super::PtpMessage::Announce(announce) = parsed else {
            panic!("expected announce");
        };
        assert_eq!(announce.grandmaster_priority_1, 248);
        assert_eq!(announce.grandmaster_priority_2, 248);
        assert_eq!(announce.grandmaster_clock_quality, 0x1122_3344);
        assert_eq!(announce.grandmaster_identity, 0xAABB_CCDD_EEFF_0011);
        assert_eq!(announce.steps_removed, 7);
    }

    #[test]
    fn rejects_truncated_packets() {
        let err = parse_ptp_message(&[0u8; 20]).expect_err("packet is too short");
        assert!(matches!(
            err,
            super::PtpParseError::TruncatedPacket {
                expected_at_least: PTP_COMMON_HEADER_LEN,
                actual: 20,
                ..
            }
        ));
    }

    #[test]
    fn rejects_declared_length_too_small() {
        let mut packet = make_sync(1, 0, 0, 0);
        packet[2..4].copy_from_slice(&33u16.to_be_bytes());
        let err = parse_ptp_message(&packet).expect_err("declared length should be rejected");
        assert!(matches!(
            err,
            super::PtpParseError::DeclaredLengthTooSmall { declared: 33 }
        ));
    }

    #[test]
    fn rejects_declared_length_exceeding_packet() {
        let mut packet = make_sync(1, 0, 0, 0);
        packet[2..4].copy_from_slice(&128u16.to_be_bytes());
        let err = parse_ptp_message(&packet).expect_err("oversized declared length should fail");
        assert!(matches!(
            err,
            super::PtpParseError::DeclaredLengthExceedsPacket {
                declared: 128,
                actual
            } if actual == packet.len()
        ));
    }

    #[test]
    fn rejects_invalid_timestamp_nanoseconds() {
        let packet = make_follow_up(1, 0, 0, 1_000_000_000);
        let err = parse_ptp_message(&packet).expect_err("invalid nanos should fail");
        assert!(matches!(
            err,
            super::PtpParseError::InvalidTimestampNanoseconds {
                nanos: 1_000_000_000
            }
        ));
    }

    #[test]
    fn rejects_timestamp_seconds_overflow() {
        let packet = make_follow_up(1, 0, u64::MAX, 0);
        let err = parse_ptp_message(&packet).expect_err("overflow seconds should fail");
        assert!(matches!(
            err,
            super::PtpParseError::TimestampSecondsOverflow { .. }
        ));
    }

    #[test]
    fn derives_offset_data_only_when_sender_and_sequence_match() {
        let mut router = PtpIngressRouter::default();
        let sender_ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 22));

        let sync = make_sync(42, 65_536, 100, 0);
        let follow_up = make_follow_up(42, 65_536 * 2, 120, 10);

        let event = router
            .ingest_packet(sender_ip, &sync, 1_000_000)
            .expect("sync ingest should succeed");
        assert!(matches!(event, PtpIngressEvent::SyncSeen(_)));

        let event = router
            .ingest_packet(sender_ip, &follow_up, 1_000_200)
            .expect("follow_up ingest should succeed");
        let PtpIngressEvent::OffsetDerivable(sample) = event else {
            panic!("expected derivable offset sample");
        };
        assert_eq!(sample.sequence_id, 42);
        assert_eq!(sample.sync_reception_time_ns, 1_000_000);
        assert_eq!(
            sample.corrected_precise_origin_timestamp_ns,
            120_000_000_013
        );
    }

    #[test]
    fn reports_follow_up_without_sync_for_same_sender() {
        let mut router = PtpIngressRouter::default();
        let sender_ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 22));
        let follow_up = make_follow_up(99, 0, 5, 0);

        let err = router
            .ingest_packet(sender_ip, &follow_up, 1_000_200)
            .expect_err("follow_up without sync should fail");
        assert!(matches!(
            err,
            PtpIngressError::FollowUpWithoutMatchingSync {
                sequence_id: 99,
                ..
            }
        ));
    }

    #[test]
    fn consumes_sync_after_successful_follow_up() {
        let mut router = PtpIngressRouter::default();
        let sender_ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 22));
        let sync = make_sync(7, 0, 1, 0);
        let follow_up = make_follow_up(7, 0, 2, 0);

        router
            .ingest_packet(sender_ip, &sync, 10)
            .expect("sync ingest should succeed");
        assert!(matches!(
            router
                .ingest_packet(sender_ip, &follow_up, 11)
                .expect("first follow_up should succeed"),
            PtpIngressEvent::OffsetDerivable(_)
        ));
        let err = router
            .ingest_packet(sender_ip, &follow_up, 12)
            .expect_err("replayed follow_up should fail after sync consumption");
        assert!(matches!(
            err,
            PtpIngressError::FollowUpWithoutMatchingSync { .. }
        ));
    }

    #[test]
    fn derives_offset_data_only_when_source_port_matches() {
        let mut router = PtpIngressRouter::default();
        let sender_ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 22));
        let sync = make_sync_with_source(42, 0, 100, 0, 0x0102_0304_0506_0708, 1);
        let follow_up_wrong_port =
            make_follow_up_with_source(42, 0, 120, 10, 0x0102_0304_0506_0708, 2);

        router
            .ingest_packet(sender_ip, &sync, 1_000_000)
            .expect("sync ingest should succeed");
        let err = router
            .ingest_packet(sender_ip, &follow_up_wrong_port, 1_000_200)
            .expect_err("mismatched source port should fail");
        assert!(matches!(
            err,
            PtpIngressError::FollowUpWithoutMatchingSync {
                sequence_id: 42,
                ..
            }
        ));
    }

    #[test]
    fn reports_corrected_origin_overflow() {
        let mut router = PtpIngressRouter::default();
        let sender_ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 22));
        let sync = make_sync(11, -65_536, 100, 0);
        let follow_up = make_follow_up(11, 0, 0, 0);

        router
            .ingest_packet(sender_ip, &sync, 1_000_000)
            .expect("sync ingest should succeed");
        let err = router
            .ingest_packet(sender_ip, &follow_up, 1_000_200)
            .expect_err("corrected origin underflow should fail");
        assert!(matches!(
            err,
            PtpIngressError::CorrectedOriginOverflow {
                precise_origin_timestamp_ns: 0,
                correction_ns: -1
            }
        ));
    }

    #[test]
    fn caps_pending_sync_growth_under_soak() {
        let mut router = PtpIngressRouter::default();
        let sender_ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 22));

        for i in 0..(super::MAX_PENDING_SYNCS + 2_000) {
            let mut sync = make_sync(1, 0, 100 + i as u64, 0);
            sync[20..28].copy_from_slice(&(i as u64).to_be_bytes());
            router
                .ingest_packet(sender_ip, &sync, 1_000_000 + i as u64)
                .expect("sync ingest should succeed");
        }

        assert!(router.pending_sync_count() <= super::MAX_PENDING_SYNCS);
        for i in 0..(super::MAX_PENDING_SYNCS * 2) {
            let sync = make_sync(1, 0, 100, 0);
            router
                .ingest_packet(sender_ip, &sync, i as u64)
                .expect("repeated sync should succeed");
        }
        assert!(router.insertion_order.len() <= super::MAX_PENDING_SYNCS);
    }
}
