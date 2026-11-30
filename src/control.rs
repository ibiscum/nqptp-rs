use std::net::IpAddr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlCommand {
    Begin,
    End,
    Pause,
    Timing { peers: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlMessage {
    pub shm_interface_name: String,
    pub command: ControlCommand,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlParseError {
    EmptyMessage,
    InvalidShmInterfaceName(String),
    MissingCommand,
    UnknownCommand(String),
    UnexpectedArguments(String),
    InvalidPeer(String),
}

impl core::fmt::Display for ControlParseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::EmptyMessage => write!(f, "control message is empty"),
            Self::InvalidShmInterfaceName(name) => {
                write!(f, "invalid shared memory interface name: {name}")
            }
            Self::MissingCommand => write!(f, "control message missing command"),
            Self::UnknownCommand(command) => write!(f, "unknown control command: {command}"),
            Self::UnexpectedArguments(command) => {
                write!(f, "command {command} does not accept arguments")
            }
            Self::InvalidPeer(peer) => write!(f, "invalid timing peer address: {peer}"),
        }
    }
}

impl std::error::Error for ControlParseError {}

pub fn parse_control_message(input: &str) -> Result<ControlMessage, ControlParseError> {
    let mut fields = input.split_whitespace();
    let Some(shm_interface_name) = fields.next() else {
        return Err(ControlParseError::EmptyMessage);
    };
    if !is_valid_shm_interface_name(shm_interface_name) {
        return Err(ControlParseError::InvalidShmInterfaceName(
            shm_interface_name.to_string(),
        ));
    }
    let Some(command) = fields.next() else {
        return Err(ControlParseError::MissingCommand);
    };
    let remaining: Vec<String> = fields.map(ToString::to_string).collect();

    let parsed_command = match command {
        "B" => {
            if remaining.is_empty() {
                ControlCommand::Begin
            } else {
                return Err(ControlParseError::UnexpectedArguments(command.to_string()));
            }
        }
        "E" => {
            if remaining.is_empty() {
                ControlCommand::End
            } else {
                return Err(ControlParseError::UnexpectedArguments(command.to_string()));
            }
        }
        "P" => {
            if remaining.is_empty() {
                ControlCommand::Pause
            } else {
                return Err(ControlParseError::UnexpectedArguments(command.to_string()));
            }
        }
        "T" => {
            for peer in &remaining {
                if peer.parse::<IpAddr>().is_err() {
                    return Err(ControlParseError::InvalidPeer(peer.clone()));
                }
            }
            ControlCommand::Timing { peers: remaining }
        }
        _ => return Err(ControlParseError::UnknownCommand(command.to_string())),
    };

    Ok(ControlMessage {
        shm_interface_name: shm_interface_name.to_string(),
        command: parsed_command,
    })
}

fn is_valid_shm_interface_name(name: &str) -> bool {
    let leaf = name.strip_prefix('/').unwrap_or(name);
    !leaf.is_empty() && !leaf.contains('/')
}

#[cfg(test)]
mod tests {
    use super::{ControlCommand, ControlParseError, parse_control_message};

    #[test]
    fn parses_timing_with_peers() {
        let message =
            parse_control_message("/kitchen T 192.168.1.10 192.168.1.11").expect("valid frame");
        assert_eq!(
            message.command,
            ControlCommand::Timing {
                peers: vec!["192.168.1.10".to_string(), "192.168.1.11".to_string()]
            }
        );
    }

    #[test]
    fn rejects_unknown_command() {
        let err = parse_control_message("/kitchen X").expect_err("unknown command");
        assert_eq!(err, ControlParseError::UnknownCommand("X".to_string()));
    }

    #[test]
    fn rejects_unexpected_arguments() {
        let err = parse_control_message("/kitchen B now").expect_err("B has no args");
        assert_eq!(err, ControlParseError::UnexpectedArguments("B".to_string()));
    }

    #[test]
    fn parses_begin_end_and_pause() {
        let begin = parse_control_message("/kitchen B").expect("begin parse");
        let end = parse_control_message("/kitchen E").expect("end parse");
        let pause = parse_control_message("/kitchen P").expect("pause parse");
        assert_eq!(begin.command, ControlCommand::Begin);
        assert_eq!(end.command, ControlCommand::End);
        assert_eq!(pause.command, ControlCommand::Pause);
    }

    #[test]
    fn allows_timing_without_peers() {
        let message = parse_control_message("/kitchen T").expect("timing stop parse");
        assert_eq!(message.command, ControlCommand::Timing { peers: vec![] });
    }

    #[test]
    fn rejects_empty_message() {
        let err = parse_control_message("   ").expect_err("empty should fail");
        assert_eq!(err, ControlParseError::EmptyMessage);
    }

    #[test]
    fn rejects_missing_command() {
        let err = parse_control_message("/kitchen").expect_err("missing command should fail");
        assert_eq!(err, ControlParseError::MissingCommand);
    }

    #[test]
    fn rejects_invalid_shm_interface_name() {
        let err =
            parse_control_message("/kitchen/room B").expect_err("nested shm name should fail");
        assert_eq!(
            err,
            ControlParseError::InvalidShmInterfaceName("/kitchen/room".to_string())
        );
    }

    #[test]
    fn rejects_invalid_timing_peer() {
        let err = parse_control_message("/kitchen T not-an-ip").expect_err("invalid peer");
        assert_eq!(err, ControlParseError::InvalidPeer("not-an-ip".to_string()));
    }
}
