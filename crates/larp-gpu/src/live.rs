//! [nvfix] A live picture of the runner's in one of the title's screens.
//!
//! The title's UI draws pictures from textures it streams by name. One of them is borrowed
//! ([`over`]): while the picture is shown ([`show`]) every view of that texture
//! (`crate::descriptor::host` `make_event_found`) is a view of a texture of ours instead, whose
//! texels [`frame`] sends. The title's texture, its levels and its release are untouched, so
//! [`show`]`(false)` gives it back by making the same views again.
//!
//! The texels go to the card as a mip change's do (`crate::mips` `Op::Upload`), ahead of the next
//! submission's lists, and the views are made again right after them in the same drain
//! (`Op::Again`): a view never shows our texture before its first picture is there.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::mips::Op;
use crate::texevents::Hosted;

/// The name hash of the texture borrowed (0: none).
static NAME: AtomicU64 = AtomicU64::new(0);
static ON: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct State {
    /// The mip handles that show the borrowed texture, and their host textures.
    borrowed: Vec<(u64, Weak<Hosted>)>,
    /// Ours, made with the first picture and kept.
    ours: Option<Arc<Hosted>>,
}

static STATE: Mutex<State> = Mutex::new(State { borrowed: Vec::new(), ours: None });

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The live picture goes over the title's texture called `name`. Call before the title streams.
pub fn over(name: &str) {
    NAME.store(crate::pictures::key(name), Ordering::Release);
}

/// `handle` shows `hosted` from its next drain on (`crate::mips` `exchange`): noted when it is
/// the texture borrowed.
pub(crate) fn shown(name: u64, handle: u64, hosted: &Arc<Hosted>) {
    if name == 0 || name != NAME.load(Ordering::Acquire) {
        return;
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        let d = hosted.desc();
        tracing::info!(w = d.Width, h = d.Height, format = d.Format.0, "live picture: the title's texture for it is there");
    });
    let mut s = state();
    s.borrowed.retain(|(h, t)| *h != handle && t.strong_count() > 0);
    s.borrowed.push((handle, Arc::downgrade(hosted)));
}

/// Shows the live picture where the title draws the borrowed texture, or the title's own again.
pub fn show(on: bool) {
    if ON.swap(on, Ordering::AcqRel) != on {
        again();
    }
}

/// The views of the borrowed texture made again at the next drain.
fn again() {
    let handles: Vec<u64> = state().borrowed.iter().map(|(h, _)| *h).collect();
    crate::mips::queue(handles.into_iter().map(|handle| Op::Again { handle }));
}

/// The picture: rows of blue, green, red, alpha from the top, `width` * 4 bytes each. Its size is
/// that of the first one for the whole run. False when it could not be sent.
pub fn frame(width: u32, height: u32, bgra: &[u8]) -> bool {
    if width == 0 || height == 0 || bgra.len() != width as usize * height as usize * 4 {
        return false;
    }
    let (ours, first) = {
        let mut s = state();
        match &s.ours {
            Some(o) => (o.clone(), false),
            None => {
                let Some(o) = Hosted::plain(width, height, DXGI_FORMAT_B8G8R8A8_TYPELESS) else {
                    tracing::warn!(width, height, "live picture: no texture for it");
                    return false;
                };
                s.ours = Some(o.clone());
                (o, true)
            }
        }
    };
    if (ours.desc().Width, ours.desc().Height) != (u64::from(width), height) {
        return false;
    }
    let Some((mut footprint, rows, _, bytes)) = crate::mips::footprint(ours.desc(), 0) else { return false };
    let Some((buffer, at, data)) = crate::texevents::upload_memory(bytes) else { return false };
    let (row, pitch) = (width as usize * 4, footprint.Footprint.RowPitch as usize);
    debug_assert!(rows == height && pitch >= row);
    for (y, line) in bgra.chunks_exact(row).enumerate() {
        // SAFETY: the upload memory holds the footprint: `height` rows, `pitch` apart.
        unsafe { std::ptr::copy_nonoverlapping(line.as_ptr(), data.add(y * pitch), row) };
    }
    footprint.Offset = at;
    crate::mips::queue([Op::Upload { into: ours, buffer, copies: vec![(0, footprint)] }]);
    if first && ON.load(Ordering::Acquire) {
        again();
    }
    true
}

/// What a view of `hosted` (the title's description `asked`) shows instead: our texture while the
/// live picture is shown and `hosted` is the one borrowed.
pub(crate) fn instead(hosted: &Arc<Hosted>, asked: &D3D12_SHADER_RESOURCE_VIEW_DESC) -> Option<(ID3D12Resource, D3D12_SHADER_RESOURCE_VIEW_DESC)> {
    if !ON.load(Ordering::Acquire) {
        return None;
    }
    let ours = {
        let s = state();
        if !s.borrowed.iter().any(|(_, t)| std::ptr::eq(t.as_ptr(), Arc::as_ptr(hosted))) {
            return None;
        }
        s.ours.clone()?
    };
    // (Not before its first picture: the texture is still in the copy state then.)
    if !ours.ready() {
        return None;
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| tracing::info!("live picture: shown in the title's texture's place"));
    Some((ours.made()?.clone(), view_like(asked)?))
}

/// A view of our one level, of the dimension and in the colour form the title's shader reads.
fn view_like(asked: &D3D12_SHADER_RESOURCE_VIEW_DESC) -> Option<D3D12_SHADER_RESOURCE_VIEW_DESC> {
    let srgb = matches!(
        asked.Format,
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
            | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
            | DXGI_FORMAT_BC1_UNORM_SRGB
            | DXGI_FORMAT_BC3_UNORM_SRGB
            | DXGI_FORMAT_BC7_UNORM_SRGB
    );
    let levels = match asked.ViewDimension {
        D3D12_SRV_DIMENSION_TEXTURE2D => {
            D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } }
        }
        D3D12_SRV_DIMENSION_TEXTURE2DARRAY => D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2DArray: D3D12_TEX2D_ARRAY_SRV { MipLevels: 1, ArraySize: 1, ..Default::default() },
        },
        _ => return None,
    };
    Some(D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: if srgb { DXGI_FORMAT_B8G8R8A8_UNORM_SRGB } else { DXGI_FORMAT_B8G8R8A8_UNORM },
        ViewDimension: asked.ViewDimension,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: levels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_is_the_title_s_kind_in_our_format() {
        let mut asked = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_BC7_UNORM,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        assert_eq!(view_like(&asked).unwrap().Format, DXGI_FORMAT_B8G8R8A8_UNORM);
        asked.Format = DXGI_FORMAT_BC7_UNORM_SRGB;
        asked.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2DARRAY;
        let v = view_like(&asked).unwrap();
        assert_eq!((v.Format, v.ViewDimension), (DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, D3D12_SRV_DIMENSION_TEXTURE2DARRAY));
        // SAFETY: the array form was written above.
        assert_eq!(unsafe { v.Anonymous.Texture2DArray.ArraySize }, 1);
        asked.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE3D;
        assert!(view_like(&asked).is_none());
    }

    #[test]
    fn a_picture_of_another_size_than_its_bytes_is_refused() {
        assert!(!frame(4, 4, &[0; 60]));
        assert!(!frame(0, 4, &[]));
    }
}
