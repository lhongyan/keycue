use crate::ui::UiMsg;
use eframe::egui;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

fn canonical_session_bus() -> String {
    let raw = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_else(|_| "default-session".to_string());
    raw.split(',')
        .filter(|part| !part.starts_with("guid="))
        .collect::<Vec<_>>()
        .join(",")
}

fn session_hash() -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in canonical_session_bus().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn socket_path() -> PathBuf {
    let uid = fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0);
    PathBuf::from(format!("/tmp/keycue-{uid}-{:016x}.sock", session_hash()))
}

pub fn try_send_toggle() -> Result<(), String> {
    let mut stream = UnixStream::connect(socket_path()).map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_millis(800)))
        .map_err(|e| e.to_string())?;
    stream.write_all(b"toggle\n").map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())
}

pub fn run_toggle_client(spawn_if_needed: bool) -> Result<(), String> {
    if try_send_toggle().is_ok() {
        return Ok(());
    }
    if !spawn_if_needed {
        return Err("keycue daemon is not listening".to_string());
    }

    let exe = std::env::current_exe().map_err(|e| format!("cannot locate self binary: {e}"))?;
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    let log_dir = PathBuf::from(home).join(".cache/keycue");
    let _ = fs::create_dir_all(&log_dir);
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join("keycue.log"))
        .map_err(|e| format!("cannot open log file: {e}"))?;
    let stderr_file = log_file.try_clone().map_err(|e| e.to_string())?;

    Command::new(exe)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .map_err(|e| format!("cannot spawn keycue daemon: {e}"))?;

    for _ in 0..40 {
        thread::sleep(Duration::from_millis(100));
        if try_send_toggle().is_ok() {
            return Ok(());
        }
    }
    Err("daemon did not start listening on socket within 4s".to_string())
}

pub fn start_server(ui_tx: mpsc::Sender<UiMsg>, egui_ctx: egui::Context) {
    let path = socket_path();
    let _ = fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot bind IPC socket {:?}: {e}", path);
            return;
        }
    };
    let _ = fs::set_permissions(&path, Permissions::from_mode(0o600));

    thread::Builder::new()
        .name("keycue-ipc".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    thread::sleep(Duration::from_millis(50));
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) > 0 {
                    if line.trim() == "toggle" {
                        let _ = ui_tx.send(UiMsg::Toggle { target: None, ts: 0 });
                        egui_ctx.request_repaint();
                    }
                }
            }
        })
        .expect("spawn keycue ipc thread");
}

#[cfg(test)]
mod tests {
    use super::socket_path;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn socket_path_is_uid_scoped_and_deterministic() {
        let uid = std::fs::metadata("/proc/self").unwrap().uid();
        let p = socket_path();
        let name = p.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with(&format!("keycue-{uid}-")));
        assert!(name.ends_with(".sock"));
        assert_eq!(p, socket_path());
    }
}
