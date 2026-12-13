//! The browser program: Microsoft Edge (or Google Chrome) of the player's, started with no window
//! and spoken to over two pipes in the DevTools protocol. It runs on a profile of its own, so the
//! player's own browser, its sign-ins and its open windows are not touched; it ends when the
//! pipes close, with the runner at the latest. It never has an administrator's rights
//! (`super::process`).

use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::json::{Json, parse, quote};
use super::process::{Process, elevated, in_a_job};

/// The largest message taken (a picture is well under 4 MB).
const LARGEST: usize = 64 << 20;

pub struct Edge {
    child: Process,
    to: File,
    next: u64,
    started: Instant,
    /// What it writes about itself, where it was asked to.
    log: Option<PathBuf>,
}

/// The program, where one is installed. `LARP_BROWSER_PROGRAM` names another.
fn program() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LARP_BROWSER_PROGRAM").filter(|p| !p.is_empty()) {
        return Some(p.into());
    }
    const PROGRAMS: [&str; 2] = [r"Microsoft\Edge\Application\msedge.exe", r"Google\Chrome\Application\chrome.exe"];
    let folders = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"].map(std::env::var_os);
    PROGRAMS.iter().find_map(|p| folders.iter().flatten().map(|f| Path::new(f).join(p)).find(|p| p.is_file()))
}

/// Both ends of a pipe, the one the program gets first (`theirs_reads`: it reads from it).
fn pipe(theirs_reads: bool) -> std::io::Result<(OwnedHandle, File)> {
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    let (read, write) = std::io::pipe()?;
    let (read, write) = (OwnedHandle::from(read), OwnedHandle::from(write));
    let (theirs, ours) = if theirs_reads { (read, write) } else { (write, read) };
    // SAFETY: live handles of ours; only the program's end goes to it.
    unsafe {
        if SetHandleInformation(theirs.as_raw_handle(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) == 0
            || SetHandleInformation(ours.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        use std::os::windows::io::IntoRawHandle;
        Ok((theirs, File::from_raw_handle(ours.into_raw_handle())))
    }
}

impl Edge {
    /// Starts it on the profile in `profile`; what it says comes to `said` on a thread of its
    /// own, and `None` once when it is gone. `explain`: it writes about itself ([`Edge::why`]).
    pub fn start(profile: &Path, explain: bool, mut said: impl FnMut(Option<Json>) + Send + 'static) -> Result<Edge, String> {
        let program = program().ok_or("neither Microsoft Edge nor Google Chrome is installed")?;
        let (theirs_in, to) = pipe(true).map_err(|e| e.to_string())?;
        let (theirs_out, mut from) = pipe(false).map_err(|e| e.to_string())?;
        let plainly = elevated() || (cfg!(test) && std::env::var_os("LARP_BROWSER_PLAINLY").is_some());
        let mut args = vec![
            "--headless=new".to_string(),
            "--remote-debugging-pipe".to_string(),
            format!("--remote-debugging-io-pipes={},{}", theirs_in.as_raw_handle() as usize, theirs_out.as_raw_handle() as usize),
            format!("--user-data-dir={}", profile.display()),
            format!("--force-device-scale-factor={}", super::SCALE),
        ];
        if plainly {
            // (Its rights are gone already: it must not start itself again to lose them.)
            args.push("--do-not-de-elevate".to_string());
        }
        let explain = explain || (cfg!(test) && std::env::var_os("LARP_BROWSER_EXPLAIN").is_some());
        let log = explain.then(|| profile.with_file_name("edge.log"));
        if let Some(log) = &log {
            let _ = std::fs::remove_file(log);
            args.extend(["--enable-logging".to_string(), "--v=1".to_string(), format!("--log-file={}", log.display())]);
        }
        args.extend(
            [
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-sync",
                "--disable-extensions",
                "--disable-background-mode",
                "--hide-scrollbars",
                // (The game has the card busy; pages are drawn as fast without it.)
                "--disable-gpu",
                "--autoplay-policy=user-gesture-required",
                "about:blank",
            ]
            .map(str::to_string),
        );
        let child = Process::start(&program, &args, plainly)?;
        drop((theirs_in, theirs_out));
        tracing::info!(program = %program.display(), profile = %profile.display(), plainly, job = in_a_job(), layer = ?std::env::var_os("__COMPAT_LAYER"), "browser: started with no window");
        let reader = std::thread::Builder::new().name("browser pipe".into()).spawn(move || {
            let mut held: Vec<u8> = Vec::new();
            let mut piece = vec![0u8; 256 << 10];
            loop {
                let n = match from.read(&mut piece) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                // (Each message ends in a zero byte.)
                let mut new = &piece[..n];
                while let Some(end) = new.iter().position(|&b| b == 0) {
                    held.extend_from_slice(&new[..end]);
                    if let Some(m) = parse(&held) {
                        said(Some(m));
                    }
                    held.clear();
                    new = &new[end + 1..];
                }
                held.extend_from_slice(new);
                if held.len() > LARGEST {
                    break;
                }
            }
            said(None);
        });
        reader.map_err(|e| e.to_string())?;
        Ok(Edge { child, to, next: 0, started: Instant::now(), log })
    }

    /// What the program ended with, once it has.
    pub fn ended(&self) -> Option<u32> {
        self.child.ended(500)
    }

    /// How long ago it was started.
    pub fn age(&self) -> Duration {
        self.started.elapsed()
    }

    /// The first it wrote about itself, where it was asked to.
    pub fn why(&self) -> Option<String> {
        let text = std::fs::read(self.log.as_ref()?).ok()?;
        Some(String::from_utf8_lossy(&text[..text.len().min(4000)]).into_owned())
    }

    /// Asks `method` with `params` (a JSON object's inside) of the page attached as `session`
    /// (empty: of the browser). The number its answer carries.
    pub fn ask(&mut self, session: &str, method: &str, params: &str) -> u64 {
        self.next += 1;
        let session = if session.is_empty() { String::new() } else { format!(",\"sessionId\":{}", quote(session)) };
        let message = format!("{{\"id\":{},\"method\":\"{method}\",\"params\":{{{params}}}{session}}}\0", self.next);
        // (A pipe that broke is the reader's to say.)
        let _ = self.to.write_all(message.as_bytes());
        self.next
    }
}

impl Drop for Edge {
    fn drop(&mut self) {
        self.ask("", "Browser.close", "");
        if self.child.ended(2000).is_none() {
            self.child.kill();
        }
    }
}
