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
