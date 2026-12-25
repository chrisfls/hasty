//! Linux and macOS: the tray listens on a Unix socket and reads one byte per
//! command. SIGUSR2 toggles transcription and SIGUSR1 toggles it with
//! post-processing, as in Handy, for window managers that bind keys to
//! `pkill -USR2 hasty`.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::Mutex;

use super::{dispatch, Command, TX};
use crate::worker::Msg;

fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d).join("hasty.sock"),
        _ => crate::config::Config::dir().join("hasty.sock"),
    }
}

/// Starts the socket listener and the signal handler. Only the instance that
/// holds the single-instance lock calls this, so a socket file left by a
/// crashed run is stale and goes.
pub fn listen(tx: Sender<Msg>) {
    let _ = TX.set(Mutex::new(tx));
    let path = socket_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(&path);
    match UnixListener::bind(&path) {
        Ok(l) => {
            std::thread::Builder::new()
                .name("ipc".into())
                .spawn(move || {
                    for mut s in l.incoming().flatten() {
                        let mut b = [0u8; 1];
                        if s.read_exact(&mut b).is_ok() {
                            if b[0] == Command::ModelState as u8 {
                                let _ = s.write_all(&[crate::remote::selected_state() as u8]);
                            } else if b[0] == Command::TakenShortcuts as u8 {
                                let _ = s.write_all(&[super::TAKEN | crate::hotkey::taken()]);
                            } else if b[0] == Command::SecureHolder as u8 {
                                let _ = s.write_all(crate::secure_input::seen().unwrap_or_default().as_bytes());
                            } else if let Some(c) = Command::from(b[0] as usize) {
                                crate::log!("remote command {c:?}");
                                dispatch(c);
                            }
                        }
                    }
                })
                .unwrap();
        }
        Err(e) => crate::log!("cannot listen on {}: {e}", path.display()),
    }
    signals();
}

static PIPE_W: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

extern "C" fn on_signal(sig: libc::c_int) {
    let b = sig as u8;
    let fd = PIPE_W.load(std::sync::atomic::Ordering::Relaxed);
    if fd >= 0 {
        unsafe { libc::write(fd, &b as *const u8 as *const libc::c_void, 1) };
    }
}

/// A self-pipe: the handler only writes the signal number, a thread acts on it.
fn signals() {
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return;
    }
    PIPE_W.store(fds[1], std::sync::atomic::Ordering::Relaxed);
    let r = fds[0];
    std::thread::Builder::new()
        .name("signals".into())
        .spawn(move || loop {
            let mut b = 0u8;
            if unsafe { libc::read(r, &mut b as *mut u8 as *mut libc::c_void, 1) } != 1 {
                return;
            }
            match b as libc::c_int {
                libc::SIGUSR2 => dispatch(Command::ToggleTranscription),
                libc::SIGUSR1 => dispatch(Command::TogglePostProcess),
                _ => {}
            }
        })
        .unwrap();
    unsafe {
        libc::signal(libc::SIGUSR1, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGUSR2, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
}

/// Sends a command to the running instance. False when none runs.
pub fn send(c: Command) -> bool {
    match UnixStream::connect(socket_path()) {
        Ok(mut s) => s.write_all(&[c as u8]).is_ok(),
        Err(_) => false,
    }
}

/// The running instance's answer to `c`, when it is a number.
pub(super) fn answer(c: Command) -> Option<usize> {
    ask(c)?.first().map(|b| *b as usize)
}

#[cfg(target_os = "macos")]
pub fn secure_holder() -> Option<String> {
    String::from_utf8(ask(Command::SecureHolder)?).ok().filter(|n| !n.is_empty())
}

/// The running instance's answer to `c`.
fn ask(c: Command) -> Option<Vec<u8>> {
    let mut s = UnixStream::connect(socket_path()).ok()?;
    s.set_read_timeout(Some(std::time::Duration::from_millis(200))).ok()?;
    s.write_all(&[c as u8]).ok()?;
    let mut answer = Vec::new();
    s.read_to_end(&mut answer).ok()?;
    Some(answer)
}

pub fn running() -> bool {
    UnixStream::connect(socket_path()).is_ok()
}
