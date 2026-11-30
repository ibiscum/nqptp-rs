use crate::shm::ShmStructureSet;

const CORRECTION_SCALE: i64 = 65_536;
const NEGATIVE_JITTER_CLAMP_NS: i64 = -2_500_000;
const EARLY_MASTERSHIP_WINDOW_NS: u64 = 1_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimingSample {
    pub reception_time_ns: u64,
    pub corrected_precise_origin_time_ns: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicationDecision {
    Publish(ShmStructureSet),
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimingUpdate {
    pub offset_ns: i64,
    pub smoothed_offset_ns: i64,
    pub grandmaster_change_offset_ns: i64,
    pub publication: PublicationDecision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingError {
    OffsetOutOfRange {
        precise_origin_ns: u64,
        reception_time_ns: u64,
    },
    CorrectedOriginOverflow {
        precise_origin_ns: u64,
        correction_ns: i64,
    },
}

impl core::fmt::Display for TimingError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::OffsetOutOfRange {
                precise_origin_ns,
                reception_time_ns,
            } => write!(
                f,
                "offset out of range for i64: precise_origin={precise_origin_ns}, reception={reception_time_ns}"
            ),
            Self::CorrectedOriginOverflow {
                precise_origin_ns,
                correction_ns,
            } => write!(
                f,
                "corrected origin timestamp overflow: precise_origin={precise_origin_ns}, correction_ns={correction_ns}"
            ),
        }
    }
}

impl std::error::Error for TimingError {}

pub fn normalize_correction_field_raw(correction_field_raw: i64) -> i64 {
    // PTP correctionField is a signed 16.16 fixed-point nanosecond value.
    // We intentionally truncate toward zero to match integer division behavior
    // used by the reference implementation.
    correction_field_raw / CORRECTION_SCALE
}

pub fn apply_correction_ns(precise_origin_ns: u64, correction_ns: i64) -> Result<u64, TimingError> {
    let corrected = i128::from(precise_origin_ns) + i128::from(correction_ns);
    u64::try_from(corrected).map_err(|_| TimingError::CorrectedOriginOverflow {
        precise_origin_ns,
        correction_ns,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TimingSmoother {
    previous_offset_ns: Option<i64>,
    previous_offset_time_ns: Option<u64>,
    previous_reception_time_ns: Option<u64>,
    previous_grandmaster_identity: Option<u64>,
    mastership_start_time_ns: Option<u64>,
    grandmaster_change_offset_ns: i64,
}

impl TimingSmoother {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.previous_offset_ns = None;
        self.previous_offset_time_ns = None;
        self.previous_reception_time_ns = None;
        self.previous_grandmaster_identity = None;
        self.mastership_start_time_ns = None;
        self.grandmaster_change_offset_ns = 0;
    }

    pub fn apply(
        &mut self,
        sample: TimingSample,
        grandmaster_identity: u64,
        clock_is_active: bool,
    ) -> Result<TimingUpdate, TimingError> {
        let offset = i64::try_from(
            i128::from(sample.corrected_precise_origin_time_ns)
                - i128::from(sample.reception_time_ns),
        )
        .map_err(|_| TimingError::OffsetOutOfRange {
            precise_origin_ns: sample.corrected_precise_origin_time_ns,
            reception_time_ns: sample.reception_time_ns,
        })?;

        if self.previous_grandmaster_identity != Some(grandmaster_identity) {
            if self.previous_grandmaster_identity.is_some() {
                if let Some(previous_smoothed) = self.previous_offset_ns {
                    self.grandmaster_change_offset_ns = previous_smoothed - offset;
                }
            } else {
                self.grandmaster_change_offset_ns = 0;
            }
            self.mastership_start_time_ns = Some(sample.reception_time_ns);
            self.previous_offset_ns = None;
            self.previous_offset_time_ns = None;
        }

        let smoothed_offset = if self.previous_offset_time_ns.is_some() {
            let previous_offset = self.previous_offset_ns.unwrap_or(offset);
            let jitter = offset - previous_offset;
            let mastership_time = self
                .mastership_start_time_ns
                .map_or(0, |start| sample.reception_time_ns.saturating_sub(start));

            if jitter < 0 {
                let clamped_jitter = jitter.max(NEGATIVE_JITTER_CLAMP_NS);
                let mut smoothed = previous_offset;
                if mastership_time > EARLY_MASTERSHIP_WINDOW_NS {
                    smoothed += clamped_jitter / 256;
                }
                smoothed
            } else if mastership_time < EARLY_MASTERSHIP_WINDOW_NS {
                previous_offset + jitter
            } else {
                previous_offset + jitter / 16
            }
        } else {
            self.mastership_start_time_ns = Some(sample.reception_time_ns);
            offset
        };

        self.previous_offset_ns = Some(smoothed_offset);
        self.previous_offset_time_ns = Some(sample.reception_time_ns);
        self.previous_reception_time_ns = Some(sample.reception_time_ns);
        self.previous_grandmaster_identity = Some(grandmaster_identity);

        let publication = if clock_is_active {
            PublicationDecision::Publish(ShmStructureSet {
                master_clock_id: grandmaster_identity,
                local_time: sample.reception_time_ns,
                local_to_master_time_offset: encode_signed_offset_ns(smoothed_offset),
                clock_change_offset: encode_signed_offset_ns(self.grandmaster_change_offset_ns),
                master_clock_start_time: self.mastership_start_time_ns.unwrap_or(0),
            })
        } else {
            PublicationDecision::Clear
        };

        Ok(TimingUpdate {
            offset_ns: offset,
            smoothed_offset_ns: smoothed_offset,
            grandmaster_change_offset_ns: self.grandmaster_change_offset_ns,
            publication,
        })
    }
}

fn encode_signed_offset_ns(offset_ns: i64) -> u64 {
    u64::from_ne_bytes(offset_ns.to_ne_bytes())
}

#[cfg(test)]
mod tests {
    use super::{
        PublicationDecision, TimingSample, TimingSmoother, apply_correction_ns,
        normalize_correction_field_raw,
    };

    #[test]
    fn normalizes_correction_field_in_16_16_ns_units() {
        assert_eq!(normalize_correction_field_raw(65_536), 1);
        assert_eq!(normalize_correction_field_raw(-131_072), -2);
        assert_eq!(normalize_correction_field_raw(-1), 0);
    }

    #[test]
    fn applies_precise_origin_correction_with_overflow_checks() {
        assert_eq!(
            apply_correction_ns(100, 25).expect("correction should apply"),
            125
        );
        assert!(apply_correction_ns(1, -2).is_err());
    }

    #[test]
    fn clamps_negative_jitter_after_mastership_window() {
        let mut smoother = TimingSmoother::new();
        let gm = 0x1111_u64;
        let first = smoother
            .apply(
                TimingSample {
                    reception_time_ns: 1_000_000_000,
                    corrected_precise_origin_time_ns: 1_000_000_100,
                },
                gm,
                true,
            )
            .expect("first sample should apply");
        assert_eq!(first.smoothed_offset_ns, 100);

        let second = smoother
            .apply(
                TimingSample {
                    reception_time_ns: 2_500_000_000,
                    corrected_precise_origin_time_ns: 2_497_000_100,
                },
                gm,
                true,
            )
            .expect("second sample should apply");
        assert_eq!(second.offset_ns, -2_999_900);
        assert_eq!(second.smoothed_offset_ns, -9_665);
    }

    #[test]
    fn tracks_grandmaster_change_offset() {
        let mut smoother = TimingSmoother::new();
        let first = smoother
            .apply(
                TimingSample {
                    reception_time_ns: 1_000,
                    corrected_precise_origin_time_ns: 1_120,
                },
                0xAAAA,
                true,
            )
            .expect("first sample should apply");
        assert_eq!(first.smoothed_offset_ns, 120);

        let second = smoother
            .apply(
                TimingSample {
                    reception_time_ns: 2_000,
                    corrected_precise_origin_time_ns: 2_020,
                },
                0xBBBB,
                true,
            )
            .expect("second sample should apply");
        assert_eq!(second.offset_ns, 20);
        assert_eq!(second.smoothed_offset_ns, 20);
        assert_eq!(second.grandmaster_change_offset_ns, 100);
        let PublicationDecision::Publish(shm) = second.publication else {
            panic!("active sample should publish");
        };
        assert_eq!(shm.master_clock_start_time, 2_000);
    }

    #[test]
    fn gates_shm_publication_on_clock_activity() {
        let mut smoother = TimingSmoother::new();
        let active = smoother
            .apply(
                TimingSample {
                    reception_time_ns: 10,
                    corrected_precise_origin_time_ns: 50,
                },
                0x1234,
                true,
            )
            .expect("active sample should apply");
        assert!(matches!(
            active.publication,
            PublicationDecision::Publish(_)
        ));

        let inactive = smoother
            .apply(
                TimingSample {
                    reception_time_ns: 20,
                    corrected_precise_origin_time_ns: 65,
                },
                0x1234,
                false,
            )
            .expect("inactive sample should apply");
        assert_eq!(inactive.smoothed_offset_ns, 45);
        assert!(matches!(inactive.publication, PublicationDecision::Clear));
    }

    #[test]
    fn publishes_negative_offsets_with_explicit_twos_complement_encoding() {
        let mut smoother = TimingSmoother::new();
        let update = smoother
            .apply(
                TimingSample {
                    reception_time_ns: 1_000,
                    corrected_precise_origin_time_ns: 900,
                },
                0x1234,
                true,
            )
            .expect("sample should apply");
        let PublicationDecision::Publish(shm) = update.publication else {
            panic!("active sample should publish");
        };
        assert_eq!(
            shm.local_to_master_time_offset,
            u64::from_ne_bytes((-100_i64).to_ne_bytes())
        );
    }

    #[test]
    fn reset_clears_grandmaster_identity_and_offsets() {
        let mut smoother = TimingSmoother::new();
        let _ = smoother
            .apply(
                TimingSample {
                    reception_time_ns: 1_000,
                    corrected_precise_origin_time_ns: 1_120,
                },
                0xAAAA,
                true,
            )
            .expect("first sample should apply");
        smoother.reset();
        let after_reset = smoother
            .apply(
                TimingSample {
                    reception_time_ns: 2_000,
                    corrected_precise_origin_time_ns: 1_950,
                },
                0xBBBB,
                true,
            )
            .expect("sample after reset should apply");
        assert_eq!(after_reset.grandmaster_change_offset_ns, 0);
        assert_eq!(after_reset.smoothed_offset_ns, -50);
    }
}
