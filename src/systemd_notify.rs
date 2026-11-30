use std::io;

#[derive(Debug, Clone)]
pub struct SystemdNotifier {
    notify_socket: Option<String>,
}

impl SystemdNotifier {
    pub fn from_env() -> Self {
        Self {
            notify_socket: std::env::var("NOTIFY_SOCKET")
                .ok()
                .filter(|value| !value.is_empty()),
        }
    }

    pub fn notify_ready(&self) -> io::Result<()> {
        self.notify("READY=1")
    }

    pub fn notify_watchdog(&self) -> io::Result<()> {
        self.notify("WATCHDOG=1")
    }

    pub fn notify_stopping(&self) -> io::Result<()> {
        self.notify("STOPPING=1")
    }

    pub fn notify_status(&self, status: &str) -> io::Result<()> {
        let sanitized = status.replace(['\r', '\n'], " ");
        self.notify(&format!("STATUS={sanitized}"))
    }

    fn notify(&self, payload: &str) -> io::Result<()> {
        let Some(socket) = &self.notify_socket else {
            return Ok(());
        };
        send_notify_message(socket, payload)
    }
}

#[cfg(unix)]
fn send_notify_message(socket: &str, payload: &str) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if let Some(name) = socket.strip_prefix('@') {
        return send_to_abstract_socket(name, payload.as_bytes());
    }

    use std::os::unix::net::UnixDatagram;
    let datagram = UnixDatagram::unbound()?;
    datagram.send_to(payload.as_bytes(), socket)?;
    Ok(())
}

#[cfg(not(unix))]
fn send_notify_message(_socket: &str, _payload: &str) -> io::Result<()> {
    Ok(())
}

#[cfg(target_os = "linux")]
fn send_to_abstract_socket(name: &str, payload: &[u8]) -> io::Result<()> {
    use std::mem::{offset_of, size_of};
    use std::os::fd::RawFd;

    if name.is_empty() || name.as_bytes().contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid abstract NOTIFY_SOCKET",
        ));
    }

    let max = size_of::<libc::sockaddr_un>() - offset_of!(libc::sockaddr_un, sun_path) - 1;
    if name.len() > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "abstract NOTIFY_SOCKET path too long",
        ));
    }

    let fd: RawFd =
        unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }

    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (index, byte) in name.as_bytes().iter().enumerate() {
        address.sun_path[index + 1] = *byte as libc::c_char;
    }

    let address_len = (offset_of!(libc::sockaddr_un, sun_path) + 1 + name.len()) as libc::socklen_t;
    let send_result = unsafe {
        libc::sendto(
            fd,
            payload.as_ptr().cast(),
            payload.len(),
            0,
            (&address as *const libc::sockaddr_un).cast(),
            address_len,
        )
    };
    let send_error = if send_result < 0 {
        Some(io::Error::last_os_error())
    } else {
        None
    };
    unsafe {
        libc::close(fd);
    }
    if let Some(err) = send_error {
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::SystemdNotifier;
    use std::sync::{Mutex, OnceLock};

    fn env_guard() -> &'static Mutex<()> {
        static GUARD: OnceLock<Mutex<()>> = OnceLock::new();
        GUARD.get_or_init(|| Mutex::new(()))
    }

    fn restore_notify_socket(previous: Option<String>) {
        match previous {
            Some(value) => unsafe {
                std::env::set_var("NOTIFY_SOCKET", value);
            },
            None => unsafe {
                std::env::remove_var("NOTIFY_SOCKET");
            },
        }
    }

    #[cfg(unix)]
    #[test]
    fn no_notify_socket_is_a_no_op() {
        let _lock = env_guard().lock().expect("lock");
        let previous = std::env::var("NOTIFY_SOCKET").ok();
        unsafe {
            std::env::remove_var("NOTIFY_SOCKET");
        }
        let notifier = SystemdNotifier::from_env();
        notifier.notify_ready().expect("no-op notify");
        notifier.notify_watchdog().expect("no-op notify");
        notifier.notify_stopping().expect("no-op notify");
        restore_notify_socket(previous);
    }

    #[cfg(unix)]
    #[test]
    fn empty_notify_socket_is_a_no_op() {
        let _lock = env_guard().lock().expect("lock");
        let previous = std::env::var("NOTIFY_SOCKET").ok();
        unsafe {
            std::env::set_var("NOTIFY_SOCKET", "");
        }
        let notifier = SystemdNotifier::from_env();
        notifier.notify_ready().expect("no-op notify");
        notifier.notify_watchdog().expect("no-op notify");
        notifier.notify_stopping().expect("no-op notify");
        restore_notify_socket(previous);
    }

    #[cfg(unix)]
    #[test]
    fn sends_ready_status_and_stopping_notifications() {
        use std::os::unix::net::UnixDatagram;

        let _lock = env_guard().lock().expect("lock");
        let previous = std::env::var("NOTIFY_SOCKET").ok();

        let dir = std::env::temp_dir().join(format!(
            "nqptp-rs-notify-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create dir");
        let socket_path = dir.join("notify.sock");
        let listener = UnixDatagram::bind(&socket_path).expect("bind notify socket");
        listener
            .set_read_timeout(Some(std::time::Duration::from_secs(1)))
            .expect("timeout");

        unsafe {
            std::env::set_var("NOTIFY_SOCKET", &socket_path);
        }
        let notifier = SystemdNotifier::from_env();
        notifier.notify_ready().expect("ready notify");
        notifier
            .notify_status("service running")
            .expect("status notify");
        notifier.notify_stopping().expect("stopping notify");

        let mut messages = Vec::new();
        for _ in 0..3 {
            let mut buffer = [0u8; 128];
            let (size, _) = listener.recv_from(&mut buffer).expect("receive");
            messages.push(String::from_utf8_lossy(&buffer[..size]).to_string());
        }

        assert!(messages.iter().any(|message| message == "READY=1"));
        assert!(
            messages
                .iter()
                .any(|message| message == "STATUS=service running")
        );
        assert!(messages.iter().any(|message| message == "STOPPING=1"));

        drop(listener);
        let _ = std::fs::remove_file(&socket_path);
        let _ = std::fs::remove_dir(&dir);
        restore_notify_socket(previous);
    }

    #[cfg(unix)]
    #[test]
    fn status_notification_sanitizes_newlines() {
        use std::os::unix::net::UnixDatagram;

        let _lock = env_guard().lock().expect("lock");
        let previous = std::env::var("NOTIFY_SOCKET").ok();

        let dir = std::env::temp_dir().join(format!(
            "nqptp-rs-notify-status-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create dir");
        let socket_path = dir.join("notify.sock");
        let listener = UnixDatagram::bind(&socket_path).expect("bind notify socket");
        listener
            .set_read_timeout(Some(std::time::Duration::from_secs(1)))
            .expect("timeout");

        unsafe {
            std::env::set_var("NOTIFY_SOCKET", &socket_path);
        }
        let notifier = SystemdNotifier::from_env();
        notifier
            .notify_status("service running\nWATCHDOG=1\rEXTRA")
            .expect("status notify");

        let mut buffer = [0u8; 128];
        let (size, _) = listener.recv_from(&mut buffer).expect("receive");
        let message = String::from_utf8_lossy(&buffer[..size]).to_string();
        assert_eq!(message, "STATUS=service running WATCHDOG=1 EXTRA");

        drop(listener);
        let _ = std::fs::remove_file(&socket_path);
        let _ = std::fs::remove_dir(&dir);
        restore_notify_socket(previous);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sends_notifications_to_abstract_socket() {
        use std::mem::{offset_of, size_of};
        use std::os::fd::RawFd;

        let _lock = env_guard().lock().expect("lock");
        let previous = std::env::var("NOTIFY_SOCKET").ok();
        let socket_name = format!(
            "nqptp-rs-notify-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let notify_value = format!("@{socket_name}");

        let fd: RawFd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_DGRAM, 0) };
        assert!(fd >= 0, "socket should open");
        let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        address.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (index, byte) in socket_name.as_bytes().iter().enumerate() {
            address.sun_path[index + 1] = *byte as libc::c_char;
        }
        let address_len =
            (offset_of!(libc::sockaddr_un, sun_path) + 1 + socket_name.len()) as libc::socklen_t;
        let bind_result = unsafe {
            libc::bind(
                fd,
                (&address as *const libc::sockaddr_un).cast(),
                address_len,
            )
        };
        assert_eq!(bind_result, 0, "bind should succeed");

        let timeout = libc::timeval {
            tv_sec: 1,
            tv_usec: 0,
        };
        let timeout_ptr = (&timeout as *const libc::timeval).cast();
        let _ = unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                timeout_ptr,
                size_of::<libc::timeval>() as libc::socklen_t,
            )
        };

        unsafe {
            std::env::set_var("NOTIFY_SOCKET", notify_value);
        }
        let notifier = SystemdNotifier::from_env();
        notifier.notify_ready().expect("ready notify");

        let mut buffer = [0u8; 128];
        let received = unsafe { libc::recv(fd, buffer.as_mut_ptr().cast(), buffer.len(), 0) };
        assert!(received > 0, "must receive one datagram");
        let message = String::from_utf8_lossy(&buffer[..received as usize]).to_string();
        assert_eq!(message, "READY=1");

        unsafe {
            libc::close(fd);
        }
        restore_notify_socket(previous);
    }
}
