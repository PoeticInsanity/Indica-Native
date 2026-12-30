//! The icon of the Indica game's window, and so of its button on the taskbar: the verified VI-only
//! Indica `game.ico` embedded in the program. Its PNG frames (16 through 256 pixels) are decoded in
//! memory to the big and small sizes the window's DPI asks for and posted to the window
//! asynchronously with `WM_SETICON`. No game-folder, manifest or cover-art lookup is made; if
//! decoding or icon creation fails the window stays as Windows makes it and the log says why.
//! (`darner.exe`, which starts the game, keeps the launcher's own icon.)

/// Exact VI-only Indica game icon copied from the launcher's `assets/launcher/game.ico`
/// (76,630 bytes; SHA-256 b31c16c70b6aeced57087992574c497f56ad61005dfc3b0ea14479ba6f6af63a).
const GAME_ICON: &[u8] = include_bytes!("../../assets/n3-system/game.ico");

/// An ICO directory entry whose image is an embedded PNG.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Frame {
    side: u32,
    png_offset: usize,
    png_len: usize,
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Parses the ICO directory and validates that every frame is a PNG inside the file.
fn frames(ico: &[u8]) -> Result<Vec<Frame>, String> {
    if ico.len() < 6 {
        return Err("icon file is too short".into());
    }
    let reserved = le16(ico, 0).unwrap_or(1);
    let kind = le16(ico, 2).unwrap_or(0);
    let count = usize::from(le16(ico, 4).unwrap_or(0));
    if reserved != 0 || kind != 1 || count == 0 {
        return Err("not an ICO file".into());
    }
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let at = 6 + index * 16;
        if at + 16 > ico.len() {
            return Err(format!("icon directory entry {index} is out of bounds"));
        }
        let width = ico[at];
        let height = ico[at + 1];
        if width != height {
            return Err(format!("icon frame {index} is not square"));
        }
        let side = if width == 0 { 256 } else { u32::from(width) };
        let len = le32(ico, at + 8).unwrap_or(0) as usize;
        let offset = le32(ico, at + 12).unwrap_or(0) as usize;
        let end = offset
            .checked_add(len)
            .ok_or_else(|| format!("icon frame {index} size overflows"))?;
        if len == 0 || end > ico.len() {
            return Err(format!("icon frame {index} is out of bounds"));
        }
        let png = &ico[offset..end];
        if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err(format!("icon frame {index} is not a PNG image"));
        }
        out.push(Frame {
            side,
            png_offset: offset,
            png_len: len,
        });
    }
    out.sort_by_key(|frame| frame.side);
    Ok(out)
}

/// Picks the exact frame for `want`, else the smallest larger frame, else the largest there is.
fn pick_frame(frames: &[Frame], want: u32) -> Option<Frame> {
    let want = want.max(1);
    frames
        .iter()
        .find(|frame| frame.side == want)
        .copied()
        .or_else(|| frames.iter().filter(|frame| frame.side > want).min_by_key(|frame| frame.side).copied())
        .or_else(|| frames.iter().max_by_key(|frame| frame.side).copied())
}

/// Decodes the best embedded frame to `size` square, straight-alpha BGRA (CPU/WIC only).
fn decode_icon(ico: &[u8], size: u32) -> Result<Vec<u8>, String> {
    if !(1..=512).contains(&size) {
        return Err(format!("icon size {size} is out of range"));
    }
    let frames = frames(ico)?;
    let frame = pick_frame(&frames, size).ok_or_else(|| "icon has no frames".to_owned())?;
    let png = &ico[frame.png_offset..frame.png_offset + frame.png_len];
    imp::decode_png(png, size).map_err(|error| format!("embedded icon frame {}px: {error}", frame.side))
}

pub(crate) use imp::dress;

mod imp {
    use super::*;
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource,
        IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
        WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    use windows::core::Interface;
    use windows_sys::Win32::Foundation::{HWND, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, GetDC, ReleaseDC,
    };
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;

    /// The game's window gets the embedded Indica icon. Returns at once: decoding happens on a
    /// thread of its own.
    pub(crate) fn dress(window: HWND) {
        let window = window as usize;
        let begun = std::thread::Builder::new().name("pc-icon".into()).spawn(move || {
            if let Err(why) = run(window as HWND) {
                tracing::warn!("window: it has no icon: {why}");
            }
        });
        if let Err(e) = begun {
            tracing::warn!("window: it has no icon: {e}");
        }
    }

    fn run(window: HWND) -> Result<(), String> {
        // SAFETY: plain metric questions; Windows takes any number for a window.
        let [big, small] = unsafe {
            let dpi = GetDpiForWindow(window).max(96);
            [wm::SM_CXICON, wm::SM_CXSMICON].map(|which| GetSystemMetricsForDpi(which, dpi).clamp(16, 256) as u32)
        };
        let [large, little] = icons([big, small])?;
        // SAFETY: icons that are never destroyed. Posted, not sent: the engine's thread has the window and may be at work.
        unsafe {
            wm::PostMessageW(window, wm::WM_SETICON, wm::ICON_BIG as WPARAM, large);
            wm::PostMessageW(window, wm::WM_SETICON, wm::ICON_SMALL as WPARAM, little);
        }
        tracing::info!("window: it has the embedded Indica game icon, {big} and {small} pixels wide");
        Ok(())
    }

    /// Decodes both requested sizes from the embedded icon and wraps them as HICONs.
    fn icons(sizes: [u32; 2]) -> Result<[isize; 2], String> {
        let big = decode_icon(GAME_ICON, sizes[0])?;
        let small = decode_icon(GAME_ICON, sizes[1])?;
        Ok([make_icon(&big, sizes[0])?, make_icon(&small, sizes[1])?])
    }

    /// Decodes one embedded PNG frame to `size` square, straight-alpha BGRA.
    pub(super) fn decode_png(png: &[u8], size: u32) -> windows::core::Result<Vec<u8>> {
        // SAFETY: COM calls on this thread, with a byte slice and stream that outlive the decoder.
        unsafe {
            // Already initialised another way is fine too.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let stream = factory.CreateStream()?;
            stream.InitializeFromMemory(png)?;
            let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            let frame = decoder.GetFrame(0)?;
            // Scale premultiplied, so edges do not pick up the colour behind clear pixels.
            let to_pre = factory.CreateFormatConverter()?;
            to_pre.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&to_pre, size, size, WICBitmapInterpolationModeFant)?;
            let to_straight = factory.CreateFormatConverter()?;
            to_straight.Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let source: IWICBitmapSource = to_straight.cast()?;
            let mut pixels = vec![0u8; (size * size * 4) as usize];
            source.CopyPixels(std::ptr::null(), size * 4, &mut pixels)?;
            Ok(pixels)
        }
    }

    /// A 32-bit colour DIB section and an empty mask, as one icon.
    fn make_icon(bgra: &[u8], size: u32) -> Result<isize, String> {
        // SAFETY: GDI calls with a header we fill in; `bits` is written by the
        // system and holds `size * size * 4` bytes, as many as we copy.
        unsafe {
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = std::mem::size_of_val(&info.bmiHeader) as u32;
            info.bmiHeader.biWidth = size as i32;
            info.bmiHeader.biHeight = -(size as i32); // top-down
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            let dc = GetDC(std::ptr::null_mut());
            let mut bits = std::ptr::null_mut();
            let colour = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            ReleaseDC(std::ptr::null_mut(), dc);
            if colour.is_null() || bits.is_null() {
                return Err("no DIB section".into());
            }
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());
            let mask = CreateBitmap(size as i32, size as i32, 1, 1, std::ptr::null());
            let icon_info = wm::ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: colour,
            };
            let icon = wm::CreateIconIndirect(&icon_info);
            // The icon holds its own copies.
            DeleteObject(colour);
            DeleteObject(mask);
            if icon.is_null() { Err("CreateIconIndirect failed".into()) } else { Ok(icon as isize) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const EXPECTED_SHA256: &str = "b31c16c70b6aeced57087992574c497f56ad61005dfc3b0ea14479ba6f6af63a";

    fn sha256_hex(bytes: &[u8]) -> String {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
            0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
            0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
            0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
            0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
            0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
            0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
        ];
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
        ];
        let mut data = bytes.to_vec();
        let bit_len = (bytes.len() as u64) * 8;
        data.push(0x80);
        while data.len() % 64 != 56 {
            data.push(0);
        }
        data.extend(bit_len.to_be_bytes());
        for block in data.chunks_exact(64) {
            let mut w = [0u32; 64];
            for (i, word) in block.chunks_exact(4).enumerate() {
                w[i] = u32::from_be_bytes(word.try_into().unwrap());
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ (!e & g);
                let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(t1);
                d = c;
                c = b;
                b = a;
                a = t1.wrapping_add(t2);
            }
            for (slot, value) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
                *slot = slot.wrapping_add(value);
            }
        }
        h.iter().map(|word| format!("{word:08x}")).collect()
    }

    #[test]
    fn embedded_icon_is_the_verified_vi_only_asset_with_nine_png_frames() {
        assert_eq!(GAME_ICON.len(), 76_630);
        assert_eq!(sha256_hex(GAME_ICON), EXPECTED_SHA256);
        let frames = frames(GAME_ICON).expect("embedded ICO directory parses");
        let sides: Vec<u32> = frames.iter().map(|frame| frame.side).collect();
        assert_eq!(sides, [16, 20, 24, 32, 40, 48, 64, 128, 256]);
        for frame in frames {
            let png = &GAME_ICON[frame.png_offset..frame.png_offset + frame.png_len];
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
    }

    #[test]
    fn frame_selection_prefers_exact_then_next_larger_then_largest() {
        let frames = frames(GAME_ICON).expect("frames");
        for side in [16, 20, 24, 32, 40, 48, 64, 128, 256] {
            assert_eq!(pick_frame(&frames, side).map(|frame| frame.side), Some(side));
        }
        assert_eq!(pick_frame(&frames, 0).map(|frame| frame.side), Some(16));
        assert_eq!(pick_frame(&frames, 1).map(|frame| frame.side), Some(16));
        assert_eq!(pick_frame(&frames, 17).map(|frame| frame.side), Some(20));
        assert_eq!(pick_frame(&frames, 36).map(|frame| frame.side), Some(40));
        assert_eq!(pick_frame(&frames, 50).map(|frame| frame.side), Some(64));
        assert_eq!(pick_frame(&frames, 72).map(|frame| frame.side), Some(128));
        assert_eq!(pick_frame(&frames, 129).map(|frame| frame.side), Some(256));
        assert_eq!(pick_frame(&frames, 300).map(|frame| frame.side), Some(256));
        assert_eq!(pick_frame(&[], 32), None);
    }

    #[test]
    fn decodes_big_and_small_frames_to_straight_alpha_bgra_cpu_only() {
        for size in [16, 20, 24, 32, 40, 48, 64, 128, 256] {
            let pixels = decode_icon(GAME_ICON, size).unwrap_or_else(|e| panic!("decode {size}: {e}"));
            assert_eq!(pixels.len(), (size * size * 4) as usize, "{size}");
            let alphas: Vec<u8> = pixels.chunks_exact(4).map(|px| px[3]).collect();
            assert!(alphas.iter().any(|&a| a == 0), "{size}: expected transparent background");
            assert!(alphas.iter().any(|&a| a > 200), "{size}: expected opaque artwork");
            assert!(pixels.chunks_exact(4).any(|px| px[0] > 60 || px[1] > 60 || px[2] > 60), "{size}: not blank");
        }
        assert!(decode_icon(GAME_ICON, 0).is_err());
        assert!(decode_icon(GAME_ICON, 513).is_err());
        assert!(decode_icon(b"not an ico", 32).is_err());
        let mut truncated = GAME_ICON.to_vec();
        truncated.truncate(40);
        assert!(decode_icon(&truncated, 32).is_err());
        // Non-square directory entry is rejected before decoding.
        let mut bad = GAME_ICON.to_vec();
        bad[7] = bad[6].wrapping_add(1);
        assert!(frames(&bad).is_err());
    }

    #[test]
    fn source_no_longer_depends_on_the_game_folder_or_manifest() {
        let source = include_str!("icon.rs");
        let production = source.split("#[cfg(test)]").next().expect("production source");
        for banned in [
            "MicrosoftGame.config",
            "ShellVisuals",
            "DARNER_GAME_DIR",
            "game_logos",
            "find_manifest",
            "CreateDecoderFromFilename",
            "PathBuf",
            "game: &Path",
        ] {
            assert!(!production.contains(banned), "icon source still depends on {banned}");
        }
        let system_mod = include_str!("mod.rs");
        assert!(system_mod.contains("icon::dress(window)"));
        assert!(!system_mod.contains("icon::dress(window, &game.folder)"));
    }

    // ---- Offline CPU preview fixture (test-only PNG writer and montage) ---------------------------

    fn crc32(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0u32, |c, &b| {
            (0..8).fold(c ^ u32::from(b), |c, _| if c & 1 != 0 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 })
        })
    }

    fn adler32(bytes: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &value in bytes {
            a = (a + u32::from(value)) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }

    fn write_png_rgba(path: &Path, width: u32, height: u32, rgba: &[u8]) {
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        let mut rows = Vec::with_capacity((height * (1 + width * 4)) as usize);
        for row in rgba.chunks_exact((width * 4) as usize) {
            rows.push(0u8);
            rows.extend_from_slice(row);
        }
        let mut packed = vec![0x78, 0x01];
        let chunks: Vec<&[u8]> = rows.chunks(65535).collect();
        for (index, part) in chunks.iter().enumerate() {
            packed.push(u8::from(index + 1 == chunks.len()));
            packed.extend((part.len() as u16).to_le_bytes());
            packed.extend((!(part.len() as u16)).to_le_bytes());
            packed.extend_from_slice(part);
        }
        packed.extend(adler32(&rows).to_be_bytes());
        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        let head = [&width.to_be_bytes()[..], &height.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
        for (kind, data) in [(b"IHDR", head), (b"IDAT", packed), (b"IEND", Vec::new())] {
            let payload = [&kind[..], &data].concat();
            file.extend((data.len() as u32).to_be_bytes());
            file.extend(&payload);
            file.extend(crc32(&payload).to_be_bytes());
        }
        std::fs::write(path, file).unwrap();
    }

    fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
        bgra.chunks_exact(4)
            .flat_map(|px| [px[2], px[1], px[0], px[3]])
            .collect()
    }

    fn blit_icon(canvas: &mut [u8], canvas_w: u32, canvas_h: u32, icon: &[u8], side: u32, x: u32, y: u32, scale: u32) {
        for dy in 0..side * scale {
            for dx in 0..side * scale {
                let (cx, cy) = (x + dx, y + dy);
                if cx >= canvas_w || cy >= canvas_h {
                    continue;
                }
                let sx = dx / scale;
                let sy = dy / scale;
                let src = ((sy * side + sx) * 4) as usize;
                let alpha = f32::from(icon[src + 3]) / 255.0;
                let dst = ((cy * canvas_w + cx) * 4) as usize;
                for channel in 0..3 {
                    let value = f32::from(icon[src + channel]) * alpha + f32::from(canvas[dst + channel]) * (1.0 - alpha);
                    canvas[dst + channel] = value.round().clamp(0.0, 255.0) as u8;
                }
                canvas[dst + 3] = 255;
            }
        }
    }

    fn panel(canvas: &mut [u8], canvas_w: u32, canvas_h: u32, x: u32, y: u32, w: u32, h: u32, rgb: [u8; 3]) {
        for py in y..(y + h).min(canvas_h) {
            for px in x..(x + w).min(canvas_w) {
                let at = ((py * canvas_w + px) * 4) as usize;
                canvas[at..at + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
    }

    #[test]
    fn previews_render_actual_decoded_frames_when_requested() {
        let sizes = [256u32, 48, 32, 16];
        let mut icons = Vec::new();
        for size in sizes {
            let bgra = decode_icon(GAME_ICON, size).unwrap_or_else(|e| panic!("decode {size}: {e}"));
            assert_eq!(bgra.len(), (size * size * 4) as usize);
            icons.push((size, bgra_to_rgba(&bgra)));
        }
        let Some(dir) = std::env::var_os("DARNER_ICON_PREVIEW_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        for (size, rgba) in &icons {
            write_png_rgba(&dir.join(format!("icon-{size}.png")), *size, *size, rgba);
        }
        // Montage on the Indica haze ground: 256 at 1x, and 48/32/16 at native plus enlarged
        // nearest-neighbour views so taskbar-size detail and transparency are easy to inspect.
        let (canvas_w, canvas_h) = (740u32, 340u32);
        let mut canvas = vec![0u8; (canvas_w * canvas_h * 4) as usize];
        panel(&mut canvas, canvas_w, canvas_h, 0, 0, canvas_w, canvas_h, [7, 4, 13]);
        let (large, mid, small, tiny) = (&icons[0].1, &icons[1].1, &icons[2].1, &icons[3].1);
        panel(&mut canvas, canvas_w, canvas_h, 16, 32, 272, 272, [36, 20, 52]);
        blit_icon(&mut canvas, canvas_w, canvas_h, large, 256, 24, 40, 1);
        panel(&mut canvas, canvas_w, canvas_h, 312, 32, 64, 64, [36, 20, 52]);
        blit_icon(&mut canvas, canvas_w, canvas_h, mid, 48, 320, 40, 1);
        panel(&mut canvas, canvas_w, canvas_h, 312, 116, 112, 112, [36, 20, 52]);
        blit_icon(&mut canvas, canvas_w, canvas_h, mid, 48, 320, 124, 2);
        panel(&mut canvas, canvas_w, canvas_h, 452, 32, 48, 48, [36, 20, 52]);
        blit_icon(&mut canvas, canvas_w, canvas_h, small, 32, 460, 40, 1);
        panel(&mut canvas, canvas_w, canvas_h, 452, 116, 80, 80, [36, 20, 52]);
        blit_icon(&mut canvas, canvas_w, canvas_h, small, 32, 460, 124, 2);
        panel(&mut canvas, canvas_w, canvas_h, 560, 32, 32, 32, [36, 20, 52]);
        blit_icon(&mut canvas, canvas_w, canvas_h, tiny, 16, 568, 40, 1);
        panel(&mut canvas, canvas_w, canvas_h, 560, 116, 80, 80, [36, 20, 52]);
        blit_icon(&mut canvas, canvas_w, canvas_h, tiny, 16, 568, 124, 4);
        write_png_rgba(&dir.join("montage-256-48-32-16.png"), canvas_w, canvas_h, &canvas);
    }
}
