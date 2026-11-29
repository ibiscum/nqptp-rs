#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtpPort {
    Event = 319,
    General = 320,
    Control = 9000,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSocketConfig {
    pub host: Option<String>,
    pub port: PtpPort,
}

pub fn default_socket_plan() -> [OpenSocketConfig; 3] {
    [
        OpenSocketConfig {
            host: None,
            port: PtpPort::Event,
        },
        OpenSocketConfig {
            host: None,
            port: PtpPort::General,
        },
        OpenSocketConfig {
            host: Some("localhost".to_string()),
            port: PtpPort::Control,
        },
    ]
}
