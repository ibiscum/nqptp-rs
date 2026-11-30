use crate::daemon::DaemonError;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verbosity {
    #[default]
    Quiet,
    V,
    Vv,
    Vvv,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliArgs {
    pub show_version: bool,
    pub show_help: bool,
    pub verbosity: Verbosity,
}

impl CliArgs {
    pub fn parse<I>(args: I) -> Result<Self, DaemonError>
    where
        I: IntoIterator<Item = String>,
    {
        let mut show_version = false;
        let mut show_help = false;
        let mut verbosity = Verbosity::Quiet;

        for arg in args.into_iter().skip(1) {
            match arg.as_str() {
                "-V" => show_version = true,
                "-h" => show_help = true,
                "-v" => verbosity = Verbosity::V,
                "-vv" => verbosity = Verbosity::Vv,
                "-vvv" => verbosity = Verbosity::Vvv,
                _ => return Err(DaemonError::UnknownOption(arg)),
            }
        }

        Ok(Self {
            show_version,
            show_help,
            verbosity,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{CliArgs, Verbosity};

    #[test]
    fn parses_version_and_verbosity() {
        let args = vec!["nqptp-rs".to_string(), "-V".to_string(), "-vv".to_string()];
        let parsed = CliArgs::parse(args).expect("cli args should parse");
        assert!(parsed.show_version);
        assert_eq!(parsed.verbosity, Verbosity::Vv);
    }

    #[test]
    fn rejects_unknown_option() {
        let args = vec!["nqptp-rs".to_string(), "--invalid".to_string()];
        let err = CliArgs::parse(args).expect_err("unknown option should fail");
        assert_eq!(err.to_string(), "unknown option: --invalid");
    }
}
