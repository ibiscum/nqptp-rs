#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimingSample {
    pub reception_time_ns: u64,
    pub precise_origin_time_ns: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimingResult {
    pub offset_ns: i64,
    pub smoothed_offset_ns: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimingSmoother {
    previous_offset_ns: Option<i64>,
}

impl TimingSmoother {
    pub fn new() -> Self {
        Self {
            previous_offset_ns: None,
        }
    }

    pub fn reset(&mut self) {
        self.previous_offset_ns = None;
    }

    pub fn apply(&mut self, sample: TimingSample) -> TimingResult {
        let offset = sample.precise_origin_time_ns as i64 - sample.reception_time_ns as i64;
        let smoothed_offset = self.previous_offset_ns.unwrap_or(offset);
        self.previous_offset_ns = Some(smoothed_offset);

        TimingResult {
            offset_ns: offset,
            smoothed_offset_ns: smoothed_offset,
        }
    }
}

impl Default for TimingSmoother {
    fn default() -> Self {
        Self::new()
    }
}
