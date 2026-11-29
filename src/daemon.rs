use crate::cli::CliArgs;

#[derive(Debug)]
pub enum DaemonError {
    UnknownOption(String),
}

impl core::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnknownOption(option) => write!(f, "unknown option: {option}"),
        }
    }
}

impl std::error::Error for DaemonError {}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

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
