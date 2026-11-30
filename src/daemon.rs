use crate::cli::CliArgs;
use crate::control::{ControlParseError, parse_control_message};
use crate::state::{DaemonState, StateError};

#[derive(Debug)]
pub enum DaemonError {
    UnknownOption(String),
    ControlParse(ControlParseError),
    State(StateError),
}

impl core::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnknownOption(option) => write!(f, "unknown option: {option}"),
            Self::ControlParse(err) => write!(f, "{err}"),
            Self::State(err) => write!(f, "{err}"),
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

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn process_control_frame(
    state: &mut DaemonState,
    frame: &str,
    reception_time_ns: u64,
) -> Result<(), DaemonError> {
    let message = parse_control_message(frame)?;
    state.apply_control_message(&message, reception_time_ns)?;
    Ok(())
}

pub fn run() -> Result<(), DaemonError> {
    let args = CliArgs::parse(std::env::args())?;
    if args.show_help {
        println!(
            "    -V     print version,\n    -v     verbose log,\n    -vv    more verbose log,\n    -vvv   very verbose log,\n    -h     this help text."
        );
        return Ok(());
    }

    if args.show_version {
        println!("Version: {VERSION}. Shared Memory Interface Version: smi11.");
        return Ok(());
    }

    println!("nqptp-rs daemon bootstrap complete.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::state::{DaemonState, MAX_CLIENTS};

    use super::process_control_frame;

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
}
