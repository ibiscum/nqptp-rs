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

pub fn parse_control_message(input: &str) -> Option<ControlMessage> {
    let mut fields = input.split_whitespace();
    let shm_interface_name = fields.next()?.to_string();
    let command = fields.next()?;

    let parsed_command = match command {
        "B" => ControlCommand::Begin,
        "E" => ControlCommand::End,
        "P" => ControlCommand::Pause,
        "T" => ControlCommand::Timing {
            peers: fields.map(ToString::to_string).collect(),
        },
        _ => return None,
    };

    Some(ControlMessage {
        shm_interface_name,
        command: parsed_command,
    })
}
