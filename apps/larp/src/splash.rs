//! [nvfix] The title's own splash picture while it starts, as its console shows it: the
//! `SplashScreenImage` its `MicrosoftGame.config` names (`xbs_splash.png`), read from the player's
//! game folder (nothing of the title's is in this repository). It covers the monitor the title is shown on, and
//! once the window has shown about a second of pictures it fades out over the title.
//! Off unless `LARP_SPLASH=1`: LarpCity, which does not hold the title at the start, shows the
//! game's own splash instead, which is likely the better one (`LARP_PIPELINE_HOLD=drawn` here).
//!
//! The splash is a process of its own (`victorylarp2077.exe --splash <picture> <pid>`): a window
//! of the runner's process would be among those the layer and the mods search for the title's
//! window. The runner tells it to fade through an event named for its process ([`event_name`]);
//! it also fades when the runner is gone, and after [`AT_MOST`] whatever happens.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Pictures the title's window has shown before the splash goes.
const SHOWN_BEFORE_FADE: u64 = 60;
/// The least time the splash stays, and the most (then it goes whatever the window shows).
const AT_LEAST: Duration = Duration::from_millis(2500);
const AT_MOST: Duration = Duration::from_secs(180);
const FADE: Duration = Duration::from_millis(700);

/// The argument that makes a start of the program the splash.
pub const ARG: &str = "--splash";

/// The splash picture the title's manifest names, beside its executable, if it is there.
pub fn picture(title_dir: &Path) -> Option<PathBuf> {
    let manifest = std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    named_in(&manifest)
        .map(|name| title_dir.join(name))
        .into_iter()
        .chain([title_dir.join("xbs_splash.png")])
        .find(|p| p.is_file())
}

/// The `SplashScreenImage` attribute's value in a `MicrosoftGame.config`.
fn named_in(manifest: &str) -> Option<String> {
    let at = manifest.find("SplashScreenImage")?;
    let rest = &manifest[at..];
    let rest = &rest[rest.find('=')? + 1..];
    let rest = rest.trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let rest = &rest[1..];
    let value = &rest[..rest.find(quote)?];
    // A name in the folder only: no way out of it.
    (!value.is_empty() && !value.contains("..") && !value.contains(':')).then(|| value.replace('/', "\\"))
}

/// The event the runner of process `pid` sets when its splash is to fade.
fn event_name(pid: u32) -> Vec<u16> {
    format!("Local\\larp-splash-{pid}").encode_utf16().chain([0]).collect()
}

/// Starts the splash beside this run, and tells it to fade once the title's window has shown
/// [`SHOWN_BEFORE_FADE`] pictures.
pub fn show(title_dir: &Path) {
    if !std::env::var("LARP_SPLASH").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    let Some(path) = picture(title_dir) else {
        tracing::info!("splash: the title's folder has no splash picture");
        return;
    };
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
        let pid = std::process::id();
        let name = event_name(pid);
        // SAFETY: a named manual-reset event, kept open for the run.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) } as usize;
        if event == 0 {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        match std::process::Command::new(exe).arg(ARG).arg(&path).arg(pid.to_string()).spawn() {
            Ok(_) => tracing::info!(path = %path.display(), "splash: the title's splash picture is shown while it starts"),
            Err(why) => {
                tracing::warn!(%why, "splash: not started");
                return;
            }
        }
        let _ = std::thread::Builder::new().name("larp-splash".into()).spawn(move || {
            let started = Instant::now();
            while larp_hle::frames_presented() < SHOWN_BEFORE_FADE && started.elapsed() < AT_MOST {
                std::thread::sleep(Duration::from_millis(50));
            }
            // SAFETY: the event made above.
            unsafe { SetEvent(event as _) };
        });
    }
}

/// The splash process: `args` are the picture and the runner's process id.
pub fn run(args: &[std::ffi::OsString]) -> i32 {
    let (Some(path), Some(pid)) = (args.first(), args.get(1).and_then(|p| p.to_str()?.parse::<u32>().ok())) else {
        return 2;
    };
    #[cfg(windows)]
    if imp::run(Path::new(path), pid).is_err() {
        return 1;
    }
    0
}

#[cfg(windows)]
mod imp {
    use super::{AT_LEAST, AT_MOST, FADE, Instant, Path, event_name};
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, SIZE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::Graphics::GdiPlus::*;
    // GDI+ names a status `Ok`: the Result one is meant.
    use std::result::Result::Ok;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::{OpenEventW, OpenProcess, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject};
    use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
        // SAFETY: the default handling of our own window's messages.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// The picture, decoded: a bitmap and its size.
    struct Picture {
        bitmap: HBITMAP,
        width: i32,
        height: i32,
    }

    fn decode(path: &Path) -> Result<Picture, ()> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: GDI+ started for the decode and shut down after it; the bitmap handle outlives it.
        unsafe {
            let input = GdiplusStartupInput { GdiplusVersion: 1, ..std::mem::zeroed() };
            let mut token = 0usize;
            if GdiplusStartup(&mut token, &input, std::ptr::null_mut()) != 0 {
                return Err(());
            }
            let mut image: *mut GpBitmap = std::ptr::null_mut();
            let mut bitmap: HBITMAP = std::ptr::null_mut();
            let (mut width, mut height) = (0u32, 0u32);
            let ok = GdipCreateBitmapFromFile(wide.as_ptr(), &mut image) == 0
                && GdipGetImageWidth(image.cast(), &mut width) == 0
                && GdipGetImageHeight(image.cast(), &mut height) == 0
                && GdipCreateHBITMAPFromBitmap(image, &mut bitmap, 0xFF00_0000) == 0;
            if !image.is_null() {
                GdipDisposeImage(image.cast());
            }
            GdiplusShutdown(token);
            if !ok || bitmap.is_null() || width == 0 || height == 0 {
                return Err(());
            }
            Ok(Picture { bitmap, width: width as i32, height: height as i32 })
        }
    }

    /// The runner's largest shown window that is not a layered one (a mod's overlay is): the
    /// title's, once it has one.
    fn runner_window(pid: u32) -> Option<RECT> {
        struct Search {
            pid: u32,
            best: Option<(i64, RECT)>,
        }
        unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> i32 {
            // SAFETY: `data` is the search below; the queries fail on a window that is gone.
            unsafe {
                let search = &mut *(data as *mut Search);
                let mut process = 0;
                GetWindowThreadProcessId(hwnd, &mut process);
                if process != search.pid
                    || IsWindowVisible(hwnd) == 0
                    || IsIconic(hwnd) != 0
                    || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYERED != 0
                {
                    return 1;
                }
                let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                let mut origin = POINT { x: 0, y: 0 };
                if GetClientRect(hwnd, &mut client) == 0 || ClientToScreen(hwnd, &mut origin) == 0 {
                    return 1;
                }
                let area = i64::from(client.right) * i64::from(client.bottom);
                if area > 64 * 64 && search.best.is_none_or(|(a, _)| area > a) {
                    let rect = RECT { left: origin.x, top: origin.y, right: origin.x + client.right, bottom: origin.y + client.bottom };
                    search.best = Some((area, rect));
                }
                1
            }
        }
        let mut search = Search { pid, best: None };
        // SAFETY: the callback only writes `search`, which outlives the call.
        unsafe { EnumWindows(Some(visit), &raw mut search as LPARAM) };
        search.best.map(|(_, r)| r)
    }

    /// Where the splash lies: the monitor the title is shown on.
    fn place(pid: u32) -> RECT {
        // [nvfix] The whole monitor, from the start: the title's window's once it has one (it goes
        // full screen there), else the primary one. The window's own size changes on the way to
        // full screen, which the splash does not follow.
        let point = runner_window(pid).map_or(POINT { x: 0, y: 0 }, |r| POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 });
        // SAFETY: plain queries.
        unsafe {
            let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut info) != 0 {
                return info.rcMonitor;
            }
            RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) }
        }
    }

    /// The picture drawn to cover `w` x `h` (cut at the edges to keep its shape), in a fresh DC.
    unsafe fn draw(picture: &Picture, screen: HDC, w: i32, h: i32) -> (HDC, HBITMAP) {
        // SAFETY: DCs and bitmaps made and selected here; the caller frees them.
        unsafe {
            let target = CreateCompatibleDC(screen);
            let canvas = CreateCompatibleBitmap(screen, w, h);
            SelectObject(target, canvas);
            let source = CreateCompatibleDC(screen);
            let old = SelectObject(source, picture.bitmap);
            let (pw, ph) = (i64::from(picture.width), i64::from(picture.height));
            let (sw, sh) = if pw * i64::from(h) > ph * i64::from(w) {
                ((ph * i64::from(w) / i64::from(h)) as i32, picture.height)
            } else {
                (picture.width, (pw * i64::from(h) / i64::from(w)) as i32)
            };
            SetStretchBltMode(target, HALFTONE);
            SetBrushOrgEx(target, 0, 0, std::ptr::null_mut());
            StretchBlt(target, 0, 0, w, h, source, (picture.width - sw) / 2, (picture.height - sh) / 2, sw, sh, SRCCOPY);
            SelectObject(source, old);
            DeleteDC(source);
            (target, canvas)
        }
    }

    pub fn run(path: &Path, pid: u32) -> Result<(), ()> {
        // SAFETY: process-wide, before any window: coordinates in the screen's pixels, as the
        // runner's.
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let picture = decode(path)?;
        let class: Vec<u16> = "larp-splash".encode_utf16().chain([0]).collect();
        let name = event_name(pid);
        // SAFETY: a layered, click-through window of our own class, drawn and moved on this thread
        // until it has faded, then destroyed with what it drew with.
        unsafe {
            let event = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
            let runner = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            let instance = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
            RegisterClassW(&wc);
            let ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
            let hwnd = CreateWindowExW(ex, class.as_ptr(), class.as_ptr(), WS_POPUP, 0, 0, 1, 1, std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null());
            if hwnd.is_null() {
                DeleteObject(picture.bitmap);
                return Err(());
            }
            let screen = GetDC(std::ptr::null_mut());
            let started = Instant::now();
            let mut fading: Option<Instant> = None;
            let mut drawn: Option<(RECT, HDC, HBITMAP)> = None;
            let mut shown = false;
            let set = |h: *mut core::ffi::c_void| !h.is_null() && WaitForSingleObject(h, 0) == WAIT_OBJECT_0;
            loop {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let runner_gone = runner.is_null() || WaitForSingleObject(runner, 0) != WAIT_TIMEOUT;
                if fading.is_none() && (runner_gone || started.elapsed() >= AT_MOST || (started.elapsed() >= AT_LEAST && set(event))) {
                    fading = Some(Instant::now());
                }
                let alpha = match fading {
                    None => 255.0,
                    Some(t) => 255.0 * (1.0 - t.elapsed().as_secs_f32() / FADE.as_secs_f32()),
                };
                if alpha <= 0.0 {
                    break;
                }
                let rect = place(pid);
                let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
                let same = drawn.as_ref().is_some_and(|(r, ..)| (r.left, r.top, r.right, r.bottom) == (rect.left, rect.top, rect.right, rect.bottom));
                if !same && w > 0 && h > 0 {
                    if let Some((_, dc, bitmap)) = drawn.take() {
                        DeleteDC(dc);
                        DeleteObject(bitmap);
                    }
                    let (dc, bitmap) = draw(&picture, screen, w, h);
                    drawn = Some((rect, dc, bitmap));
                }
                if let Some((r, dc, _)) = drawn.as_ref() {
                    let at = POINT { x: r.left, y: r.top };
                    let size = SIZE { cx: r.right - r.left, cy: r.bottom - r.top };
                    let from = POINT { x: 0, y: 0 };
                    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha as u8, AlphaFormat: 0 };
                    UpdateLayeredWindow(hwnd, screen, &at, &size, *dc, &from, 0, &blend, ULW_ALPHA);
                    if !shown {
                        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        shown = true;
                    }
                    SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
                std::thread::sleep(std::time::Duration::from_millis(16));
            }
            if let Some((_, dc, bitmap)) = drawn.take() {
                DeleteDC(dc);
                DeleteObject(bitmap);
            }
            ReleaseDC(std::ptr::null_mut(), screen);
            DestroyWindow(hwnd);
            DeleteObject(picture.bitmap);
            for h in [event, runner] {
                if !h.is_null() {
                    CloseHandle(h);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::named_in;

    #[test]
    fn the_manifest_names_the_splash() {
        let manifest = r#"<ShellVisuals DefaultDisplayName="X" SplashScreenImage="xbs_splash.png" Square150x150Logo="a.png"/>"#;
        assert_eq!(named_in(manifest).as_deref(), Some("xbs_splash.png"));
        assert_eq!(named_in(r#"SplashScreenImage = 'art/s.png'"#).as_deref(), Some("art\\s.png"));
        assert_eq!(named_in(r#"SplashScreenImage="..\..\x.png""#), None);
        assert_eq!(named_in(r#"SplashScreenImage="C:\x.png""#), None);
        assert_eq!(named_in("<Game/>"), None);
    }
}
