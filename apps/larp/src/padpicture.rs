//! [nvfix] The DualSense in the title's settings (Control Scheme), where it shows an Xbox
//! controller.
//!
//! The title has one picture there for every pad, the texture `CONTROLLER`. With PlayStation
//! button prompts ([`crate::run`] picks the style) the player's own picture goes in its place
//! (`larp_hle::pictures`): `pictures\dualsense.png` in `%LOCALAPPDATA%\larp` or in the runner's
//! folder, or the file `LARP_PAD_PICTURE` names. None is shipped. With no such file, or with
//! `LARP_PAD_PICTURE=0`, the title's picture stays.

use std::path::{Path, PathBuf};

/// The title's picture and the shape of the box it is drawn in (972 by 648).
const TEXTURE: &str = "CONTROLLER";
const SHAPE: f64 = 1.5;
const FILE: &str = r"pictures\dualsense.png";
/// The most a side may have: the title shows it under 1000 wide.
const LARGEST: u32 = 8192;

fn file() -> Option<PathBuf> {
    match std::env::var("LARP_PAD_PICTURE") {
        Ok(v) if matches!(v.trim(), "0" | "off") => return None,
        Ok(v) if !v.trim().is_empty() => return Some(PathBuf::from(v.trim())),
        _ => {}
    }
    let local = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("larp"));
    let program = larp_core::launch::program_dir();
    let beside = program.as_deref().and_then(Path::parent).map(Path::to_path_buf);
    [local, beside, program].into_iter().flatten().map(|d| d.join(FILE)).find(|f| f.is_file())
}

/// Gives the title the player's picture of their pad, if there is one.
pub fn show() {
    let Some(path) = file() else { return };
    let given = read(&path).is_some_and(|(w, h, rgba)| larp_hle::pictures::set(TEXTURE, w, h, rgba, SHAPE));
    match given {
        true => println!("prompts        the pad's picture in the settings: {}", path.display()),
        false => println!("prompts        the pad's picture could not be read: {}", path.display()),
    }
}

/// A picture file's size and texels: red, green, blue, straight alpha, from the top.
#[cfg(windows)]
pub(crate) fn read(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Graphics::GdiPlus::*;
    /// `PixelFormat32bppARGB`: blue, green, red, alpha in memory, straight alpha.
    const ARGB: i32 = 0x0026_200A;
    const READ: u32 = 1;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: GDI+ started for the reading and shut down after it; the bitmap is unlocked and let
    // go before that, and its rows are read while it is locked.
    unsafe {
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..std::mem::zeroed() };
        let mut token = 0usize;
        if GdiplusStartup(&mut token, &input, std::ptr::null_mut()) != 0 {
            return None;
        }
        let mut image: *mut GpBitmap = std::ptr::null_mut();
        let (mut w, mut h) = (0u32, 0u32);
        let mut out = None;
        if GdipCreateBitmapFromFile(wide.as_ptr(), &mut image) == 0
            && GdipGetImageWidth(image.cast(), &mut w) == 0
            && GdipGetImageHeight(image.cast(), &mut h) == 0
            && (1..=LARGEST).contains(&w)
            && (1..=LARGEST).contains(&h)
        {
            let mut data: BitmapData = std::mem::zeroed();
            let all = Rect { X: 0, Y: 0, Width: w as i32, Height: h as i32 };
            if GdipBitmapLockBits(image, &all, READ, ARGB, &mut data) == 0 {
                let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
                for y in 0..h as isize {
                    let row = data.Scan0.cast::<u8>().offset(y * data.Stride as isize);
                    let row = std::slice::from_raw_parts(row, w as usize * 4);
                    rgba.extend(row.chunks_exact(4).flat_map(|t| [t[2], t[1], t[0], t[3]]));
                }
                GdipBitmapUnlockBits(image, &mut data);
                out = Some((w, h, rgba));
            }
        }
        if !image.is_null() {
            GdipDisposeImage(image.cast());
        }
        GdiplusShutdown(token);
        out
    }
}

#[cfg(not(windows))]
pub(crate) fn read(_: &Path) -> Option<(u32, u32, Vec<u8>)> {
    None
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A 2 by 2 PNG: red, half clear green; blue, clear.
    #[test]
    fn a_png_is_read_with_its_colours_and_its_alpha() {
        let png: &[u8] = PNG;
        let path = std::env::temp_dir().join(format!("larp_pad_{}.png", std::process::id()));
        std::fs::write(&path, png).unwrap();
        let got = read(&path);
        std::fs::remove_file(&path).unwrap();
        let (w, h, rgba) = got.unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(rgba[..12], [255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 255]);
        assert_eq!(rgba[15], 0);
        assert!(read(Path::new("no such file.png")).is_none());
    }

    const PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2,
        8, 6, 0, 0, 0, 114, 182, 13, 36, 0, 0, 0, 23, 73, 68, 65, 84, 120, 156, 13, 193, 1, 1, 0,
        0, 8, 195, 32, 162, 219, 124, 23, 68, 114, 40, 111, 58, 220, 5, 124, 61, 218, 26, 23, 0, 0, 0, 0,
        73, 69, 78, 68, 174, 66, 96, 130,
    ];
}
