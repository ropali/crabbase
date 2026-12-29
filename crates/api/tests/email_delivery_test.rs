//! End-to-end password-reset email delivery test.
//!
//! Starts a local STARTTLS SMTP server, configures Crabbase's mail/app/template
//! settings through the API, requests a reset code, and uses the code received
//! over SMTP to reset the password. This exercises the real lettre transport
//! rather than only seeded OTP rows.

mod common;

use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    thread,
    time::Duration,
};

use axum::http::StatusCode;
use common::{TestApp, expect, insert_superuser, login};
use native_tls::{Identity, TlsAcceptor};
use serde_json::json;

fn run_openssl(dir: &Path, args: &[&str]) {
    let output = Command::new("openssl")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run openssl");
    assert!(
        output.status.success(),
        "openssl {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Generates a throwaway CA and a `localhost` server certificate signed by it.
fn generate_test_certs(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    std::fs::create_dir_all(dir).expect("create cert dir");
    run_openssl(
        dir,
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            "ca.key",
            "-out",
            "ca.crt",
            "-days",
            "2",
            "-subj",
            "/CN=Crabbase Test CA",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
        ],
    );
    run_openssl(
        dir,
        &[
            "req",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            "server.key",
            "-out",
            "server.csr",
            "-subj",
            "/CN=localhost",
        ],
    );
    std::fs::write(
        dir.join("server.ext"),
        "subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n",
    )
    .expect("write ext file");
    run_openssl(
        dir,
        &[
            "x509",
            "-req",
            "-in",
            "server.csr",
            "-CA",
            "ca.crt",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-out",
            "server.crt",
            "-days",
            "2",
            "-extfile",
            "server.ext",
        ],
    );

    (
        dir.join("ca.crt"),
        dir.join("server.crt"),
        dir.join("server.key"),
    )
}

fn send<W: Write>(stream: &mut W, line: &str) -> Result<(), String> {
    stream
        .write_all(line.as_bytes())
        .and_then(|_| stream.flush())
        .map_err(|e| format!("smtp write failed: {e}"))
}

fn read_command<R: BufRead>(reader: &mut R) -> Result<Option<String>, String> {
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|e| format!("smtp read failed: {e}"))?;
    if n == 0 {
        return Ok(None);
    }
    Ok(Some(line))
}

fn handle_smtp_client(stream: TcpStream, acceptor: TlsAcceptor) -> Result<String, String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .map_err(|e| format!("set timeout: {e}"))?;

    let mut reader = BufReader::new(stream);
    send(reader.get_mut(), "220 localhost ESMTP CrabbaseTest\r\n")?;

    // Plaintext phase: advertise STARTTLS and wait for the upgrade.
    loop {
        let Some(line) = read_command(&mut reader)? else {
            return Err("client closed before STARTTLS".to_string());
        };
        let command = line.trim().to_ascii_uppercase();
        if command.starts_with("EHLO") || command.starts_with("HELO") {
            send(reader.get_mut(), "250-localhost\r\n250 STARTTLS\r\n")?;
        } else if command == "STARTTLS" {
            send(reader.get_mut(), "220 2.0.0 Ready to start TLS\r\n")?;
            break;
        } else if command.starts_with("QUIT") {
            send(reader.get_mut(), "221 2.0.0 Bye\r\n")?;
            return Err("client quit before STARTTLS".to_string());
        } else {
            send(reader.get_mut(), "250 OK\r\n")?;
        }
    }

    let tls = acceptor
        .accept(reader.into_inner())
        .map_err(|e| format!("TLS accept failed: {e}"))?;
    let mut reader = BufReader::new(tls);
    let mut captured: Option<String> = None;

    loop {
        let Some(line) = read_command(&mut reader)? else {
            return captured.ok_or_else(|| "client closed before sending DATA".to_string());
        };
        let command = line.trim().to_ascii_uppercase();

        if command.starts_with("EHLO") || command.starts_with("HELO") {
            send(reader.get_mut(), "250-localhost\r\n250 AUTH PLAIN\r\n")?;
        } else if command.starts_with("AUTH") {
            send(reader.get_mut(), "235 2.7.0 Authentication successful\r\n")?;
        } else if command.starts_with("MAIL FROM") || command.starts_with("RCPT TO") {
            send(reader.get_mut(), "250 2.1.0 OK\r\n")?;
        } else if command == "DATA" {
            send(reader.get_mut(), "354 End data with <CR><LF>.<CR><LF>\r\n")?;
            let mut message = String::new();
            loop {
                let Some(body_line) = read_command(&mut reader)? else {
                    return Err("client closed during DATA".to_string());
                };
                if body_line.trim_end_matches(['\r', '\n']) == "." {
                    break;
                }
                // Undo SMTP dot-stuffing.
                if let Some(rest) = body_line.strip_prefix("..") {
                    message.push('.');
                    message.push_str(rest);
                } else {
                    message.push_str(&body_line);
                }
            }
            captured = Some(message);
            send(reader.get_mut(), "250 2.0.0 OK queued\r\n")?;
        } else if command.starts_with("QUIT") {
            send(reader.get_mut(), "221 2.0.0 Bye\r\n")?;
            return captured.ok_or_else(|| "client quit before DATA".to_string());
        } else if command.is_empty() || command.starts_with("NOOP") || command.starts_with("RSET") {
            send(reader.get_mut(), "250 OK\r\n")?;
        } else {
            send(reader.get_mut(), "250 OK\r\n")?;
        }
    }
}

struct FakeSmtp {
    port: u16,
    messages: mpsc::Receiver<Result<String, String>>,
    cert_dir: PathBuf,
    ca_cert: PathBuf,
    _thread: thread::JoinHandle<()>,
}

impl FakeSmtp {
    fn start(prefix: &str) -> Self {
        let cert_dir =
            std::env::temp_dir().join(format!("{prefix}-{}-certs", uuid::Uuid::new_v4().simple()));
        let (ca_cert, server_cert, server_key) = generate_test_certs(&cert_dir);
        let identity = Identity::from_pkcs8(
            &std::fs::read(&server_cert).expect("read server cert"),
            &std::fs::read(&server_key).expect("read server key"),
        )
        .expect("build TLS identity");
        let acceptor = TlsAcceptor::new(identity).expect("build TLS acceptor");

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake SMTP");
        let port = listener.local_addr().expect("smtp local addr").port();

        let (tx, rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let result = match listener.accept() {
                Ok((stream, _)) => handle_smtp_client(stream, acceptor),
                Err(e) => Err(format!("accept failed: {e}")),
            };
            let _ = tx.send(result);
        });

        Self {
            port,
            messages: rx,
            cert_dir,
            ca_cert,
            _thread: handle,
        }
    }

    fn wait_for_message(&self) -> String {
        self.messages
            .recv_timeout(Duration::from_secs(20))
            .expect("SMTP server did not receive a message")
            .expect("SMTP conversation failed")
    }
}

impl Drop for FakeSmtp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.cert_dir);
    }
}

#[tokio::test]
async fn forget_password_delivers_otp_over_smtp_and_reset_works() {
    let app = TestApp::new("email_delivery").await;
    insert_superuser(&app.db.pool, "reset@example.com", "old_password").await;
    let admin = login(&app, "_superusers", "reset@example.com", "old_password").await;

    let smtp = FakeSmtp::start("crabbase-smtp-test");

    // OpenSSL (used by lettre's native-tls backend) reads this trust store.
    // SAFETY: this test binary only performs TLS in this test, and the value
    // is set before the request that creates the transport.
    unsafe {
        std::env::set_var("SSL_CERT_FILE", &smtp.ca_cert);
    }

    let res = app
        .post_json(
            "/api/settings/app",
            json!({
                "appName": "Email Test",
                "appUrl": "http://localhost:9898",
                "contactEmail": "support@example.com",
                "allowPublicUserRegistration": false
            }),
            Some(&admin),
        )
        .await;
    expect(res, StatusCode::OK).await;

    let res = app
        .post_json(
            "/api/settings/mail",
            json!({
                "senderName": "Email Test",
                "senderAddress": "no-reply@example.com",
                "smtpHost": "localhost",
                "smtpPort": smtp.port,
                "smtpUsername": "smtp-user",
                "smtpPassword": "smtp-password"
            }),
            Some(&admin),
        )
        .await;
    expect(res, StatusCode::OK).await;

    let res = app
        .post_json(
            "/api/settings/email-templates",
            json!({
                "passwordReset": {
                    "subject": "Reset your Email Test password",
                    "bodyHtml": "<p>Use reset code CODE-{{otp}}</p>",
                    "bodyText": "Use reset code CODE-{{otp}}"
                },
                "userRegistration": {
                    "subject": "Welcome",
                    "bodyHtml": "<p>Welcome {{name}}</p>",
                    "bodyText": "Welcome {{name}}"
                }
            }),
            Some(&admin),
        )
        .await;
    expect(res, StatusCode::OK).await;

    let res = app
        .post_json(
            "/api/auth/_superusers/forget-password",
            json!({ "email": "reset@example.com" }),
            None,
        )
        .await;
    expect(res, StatusCode::OK).await;

    let message = smtp.wait_for_message();
    assert!(
        message.to_ascii_lowercase().contains("to: ") && message.contains("reset@example.com"),
        "recipient missing from email:\n{message}"
    );
    let marker = "CODE-";
    let marker_idx = message
        .find(marker)
        .unwrap_or_else(|| panic!("OTP marker missing from email:\n{message}"))
        + marker.len();
    let otp: String = message[marker_idx..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    assert_eq!(otp.len(), 6, "expected 6-digit OTP in email:\n{message}");

    let res = app
        .post_json(
            "/api/auth/_superusers/reset-password",
            json!({
                "email": "reset@example.com",
                "otp": otp.parse::<u32>().unwrap(),
                "new_pwd": "new_password"
            }),
            None,
        )
        .await;
    expect(res, StatusCode::OK).await;

    let old_login = app
        .post_json(
            "/api/auth/_superusers/login",
            json!({ "email": "reset@example.com", "password": "old_password" }),
            None,
        )
        .await;
    expect(old_login, StatusCode::UNAUTHORIZED).await;

    login(&app, "_superusers", "reset@example.com", "new_password").await;

    // SAFETY: see above; keeps the test process clean for any later TLS users.
    unsafe {
        std::env::remove_var("SSL_CERT_FILE");
    }
}
