fn main() {
    if let Err(err) = nqptp_rs::daemon::run() {
        eprintln!("nqptp-rs failed: {err}");
        std::process::exit(1);
    }
}
