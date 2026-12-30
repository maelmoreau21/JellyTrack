#![allow(clippy::unwrap_used)]

//! The `jellytrack` program itself: startup, both protocols, healthcheck and errors.

use std::net::{Ipv6Addr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Self-signed certificate for `jellytrack.test`, used by this test only.
const CERTIFICATE: &str = "\
MIIBizCCATGgAwIBAgIUKbWLbvtvIHv/THl5ziPIA87m9QIwCgYIKoZIzj0EAwIw
GjEYMBYGA1UEAwwPamVsbHl0cmFjay50ZXN0MCAXDTI2MTIyNjE2NDIzNVoYDzIx
MjYxMjAyMTY0MjM1WjAaMRgwFgYDVQQDDA9qZWxseXRyYWNrLnRlc3QwWTATBgcq
hkjOPQIBBggqhkjOPQMBBwNCAAS4VFuwW+44iC2Q2g+lBC6p+jVnDN285MDI9bul
N8dPhyIljyD3mCQ6HcLkyzcenU93bg9IJR+6vFLBx+EaXJCao1MwUTAdBgNVHQ4E
FgQUpJqBfC6P1YgbFa3+tYlejcrRBvswHwYDVR0jBBgwFoAUpJqBfC6P1YgbFa3+
tYlejcrRBvswDwYDVR0TAQH/BAUwAwEB/zAKBggqhkjOPQQDAgNIADBFAiAc3rFj
froauMdmhCM21H92xradJAVHNGkvMf8FqI3WswIhAOUCCLZYDdL/yQhJNqASxDhw
rh1HtEyE9iQOSsqFb4Hm";
const PRIVATE_KEY: &str = "\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgjevrfVZF2ErzOTbL
SoCHdvY2m8NNgeWgrvun8MQix/KhRANCAAS4VFuwW+44iC2Q2g+lBC6p+jVnDN28
5MDI9bulN8dPhyIljyD3mCQ6HcLkyzcenU93bg9IJR+6vFLBx+EaXJCa";

/// A running server, killed when the test ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn pem(label: &str, body: &str) -> String {
    format!("-----BEGIN {label}-----\n{body}\n-----END {label}-----\n")
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// The program in `directory`, isolated from the settings of the machine running the test.
fn jellytrack(directory: &Path, port: u16, tls: bool, argument: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_jellytrack"));
    command
        .arg(argument)
        .current_dir(directory)
        .env("PORT", port.to_string())
        .env("DATABASE_DRIVER", "sqlite")
        .env("DATABASE_PATH", directory.join("jellytrack.db"))
        .env("BACKUP_DIR", directory.join("backups"))
        .env("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef")
        // An unusable proxy: the healthcheck must reach the container itself.
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env_remove("JELLYTRACK_PORT")
        .env_remove("NO_PROXY")
        .env_remove("PQ_STRICT")
        .env_remove("TLS_CERT_FILE")
        .env_remove("TLS_KEY_FILE")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if tls {
        command
            .env("TLS_CERT_FILE", directory.join("cert.pem"))
            .env("TLS_KEY_FILE", directory.join("key.pem"));
    }
    command
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn serves_and_reports_health(tls: bool) {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("cert.pem"),
        pem("CERTIFICATE", CERTIFICATE),
    )
    .unwrap();
    std::fs::write(
        directory.path().join("key.pem"),
        pem("PRIVATE KEY", PRIVATE_KEY),
    )
    .unwrap();
    let port = free_port();
    let check = || {
        jellytrack(directory.path(), port, tls, "healthcheck")
            .output()
            .unwrap()
    };
    assert!(!check().status.success(), "nothing is listening yet");

    let _server = Running(
        jellytrack(directory.path(), port, tls, "serve")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let checked = check();
        if checked.status.success() {
            break;
        }
        assert!(Instant::now() < deadline, "{}", text(&checked));
        std::thread::sleep(Duration::from_millis(200));
    }

    let ipv6_available = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).is_ok();
    if ipv6_available {
        TcpStream::connect((Ipv6Addr::LOCALHOST, port)).unwrap();
    }

    let second = jellytrack(directory.path(), port, tls, "serve")
        .output()
        .unwrap();
    assert!(!second.status.success());
    let message = text(&second);
    assert!(
        message.contains(&format!("cannot listen on port {port}")),
        "{message}"
    );
    assert!(message.contains(r#""level":"ERROR""#), "{message}");
}

#[test]
fn plain_http_is_reachable_and_healthy() {
    serves_and_reports_health(false);
}

/// The container healthcheck must keep working with native HTTPS in strict mode.
#[test]
fn post_quantum_https_is_reachable_and_healthy() {
    serves_and_reports_health(true);
}

#[test]
fn a_missing_backup_is_named_in_the_error() {
    let directory = tempfile::tempdir().unwrap();
    let output = jellytrack(directory.path(), 1, false, "decrypt-backup")
        .args(["missing.jtb", "output.zip"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let message = text(&output);
    assert!(
        message.contains("decrypt-backup failed: missing.jtb"),
        "{message}"
    );
    assert!(!directory.path().join("output.zip").exists());
}
