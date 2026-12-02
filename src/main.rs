//! herdr-tab-sync keeps Herdr tab names and agent session names in sync.
//!
//! `start` (Herdr startup hook) launches one detached `run` listener per Herdr
//! server; `ensure` does the same only when none is running. The listener
//! follows the server's event stream and exits when the server stops.

mod claude;
mod codex;
mod herdr;
mod sync;

use std::fs::{self, File, TryLockError};
use std::io;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use herdr::Herdr;

fn main() -> ExitCode {
    let Some(herdr) = Herdr::from_env() else {
        eprintln!("herdr-tab-sync: HERDR_SOCKET_PATH is not set; Herdr runs this plugin itself");
        return ExitCode::FAILURE;
    };
    let result = match std::env::args().nth(1).as_deref() {
        Some("start") => spawn_listener(&herdr),
        Some("ensure") => match listener_running(&herdr) {
            Ok(true) => Ok(()),
            Ok(false) => spawn_listener(&herdr),
            Err(err) => Err(err),
        },
        Some("run") => run(herdr),
        _ => {
            eprintln!("usage: herdr-tab-sync start|ensure|run");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("herdr-tab-sync: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Lock and log files live in the plugin state dir, one pair per Herdr server.
fn state_file(herdr: &Herdr, ext: &str) -> io::Result<PathBuf> {
    let dir = std::env::var_os("HERDR_PLUGIN_STATE_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    fs::create_dir_all(&dir)?;
    let server: String = herdr
        .socket()
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    Ok(dir.join(format!("listener{server}.{ext}")))
}

fn open_lock(herdr: &Herdr) -> io::Result<File> {
    File::options().create(true).truncate(false).write(true).open(state_file(herdr, "lock")?)
}

fn listener_running(herdr: &Herdr) -> io::Result<bool> {
    match open_lock(herdr)?.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

fn spawn_listener(herdr: &Herdr) -> io::Result<()> {
    let log = File::options().create(true).append(true).open(state_file(herdr, "log")?)?;
    Command::new(std::env::current_exe()?)
        .arg("run")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .process_group(0)
        .spawn()
        .map(drop)
}

fn run(herdr: Herdr) -> io::Result<()> {
    let lock = open_lock(&herdr)?;
    // The listener of a server being replaced (live handoff) may hold the lock
    // for a moment; anything holding it longer is a listener already running.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => thread::sleep(Duration::from_millis(200)),
            Err(TryLockError::WouldBlock) => return Ok(()),
            Err(TryLockError::Error(err)) => return Err(err),
        }
    }
    // Every writer appends, so emptying the log here is safe.
    File::options().write(true).open(state_file(&herdr, "log")?)?.set_len(0)?;
    eprintln!("listening on {}", herdr.socket().display());

    let sync = sync::Sync::new(herdr.clone());
    'subscribe: loop {
        let stream = herdr.subscribe(sync::EVENTS)?;
        sync.reconcile_all();
        for event in stream {
            match event {
                Ok(event) => sync.handle(&event),
                Err(err) => {
                    eprintln!("event stream: {err}; resubscribing");
                    thread::sleep(Duration::from_secs(1));
                    continue 'subscribe;
                }
            }
        }
        eprintln!("herdr server stopped");
        return Ok(());
    }
}
