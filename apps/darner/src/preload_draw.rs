//! Drawing code for the Indica shader-preparation window, in the Indica Purple Haze design:
//! near-black ground (`#07040D`), one `#1A0E26` panel, the official Indica lockup, Archivo and
//! IBM Plex faces, violet/orchid accents and restrained leaf green.
//!
//! This module uses only the GDI+ flat API and `windows-sys`: the preparation window paints with
//! it, and the isolated offline preview harness calls [`draw`] with synthetic [`Scene`] values.
//! It has no dependency on the rest of the program, no COM/WIC setup, and never launches
//! anything.
//!
//! The geometry follows the original Indica shader-preparation window (`960 × 540`, lockup
//! centred over a violet aura, heading at 132, hint, one panel at `32, 294, 896 × 216`, a 30 px
//! mono percentage, step/count/ETA, a thin copper-to-flame bar and an outlined secondary button)
//! with the preparation window's extra controls inside the same panel: the start-when-done
//! check, Play now (primary `#C77DFF → #B45CFF` fill), Quit (outlined), the kept note and a
//! discreet log path below the panel.

use std::sync::OnceLock;

use windows_sys::Win32::Graphics::GdiPlus::*;

/// Logical client size at 96 dpi, as in the original Indica shader-preparation window.
pub const WIDTH: f32 = 960.0;
pub const HEIGHT: f32 = 540.0;

/// Official Indica lockup ink bounds inside the original 640 × 340 artwork, placed as in the
/// original preparation window (`translate(368, 12) scale(0.35)`).
pub const LOCKUP_RECT: [f32; 4] = [391.625, 18.748, 176.75, 102.277];
pub const AURA_CENTER: [f32; 2] = [480.0, 72.0];
pub const AURA_RADII: [f32; 2] = [220.0, 105.0];

pub const HEADING_RECT: [f32; 4] = [44.0, 132.0, 872.0, 60.0];
pub const HINT_RECT: [f32; 4] = [64.0, 202.0, 832.0, 54.0];
pub const CARD_RECT: [f32; 4] = [32.0, 294.0, 896.0, 216.0];
pub const INNER_LEFT: f32 = 64.0;
pub const INNER_RIGHT: f32 = 896.0;
pub const BUTTON_HEIGHT: f32 = 44.0;
pub const BUTTON_RADIUS: f32 = 10.0;
pub const CONTROL_TOP: f32 = 426.0;
pub const CHECK_SIZE: f32 = 20.0;
pub const BAR_TOP: f32 = 374.0;
pub const BAR_HEIGHT: f32 = 6.0;

/// Lockup raster: the official `indica-lockup-{dark,light}.svg` rendered on transparency with
/// the headless browser, cropped to the artwork's ink bounds (505 × 293 px, premultiplied BGRA).
const LOCKUP_W: i32 = 505;
const LOCKUP_H: i32 = 293;
const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;
const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;
static LOCKUP_DARK: &[u8] = include_bytes!("../assets/prep/lockup-dark.bgra");
static LOCKUP_LIGHT: &[u8] = include_bytes!("../assets/prep/lockup-light.bgra");

/// Embedded OFL fonts (same files as the original Indica launcher).
static FONT_SANS: &[u8] = include_bytes!("../assets/prep/IBMPlexSans-Regular.ttf");
static FONT_SEMIBOLD: &[u8] = include_bytes!("../assets/prep/IBMPlexSans-SemiBold.ttf");
static FONT_MONO: &[u8] = include_bytes!("../assets/prep/IBMPlexMono-Medium.ttf");
static FONT_LOGO: &[u8] = include_bytes!("../assets/prep/ArchivoExpanded-ExtraBold.ttf");

pub type Rgb = (u8, u8, u8);

/// Indica Purple Haze tokens used by the preparation window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub base: Rgb,
    pub card: Rgb,
    pub raised: Rgb,
    pub field: Rgb,
    pub ink: Rgb,
    pub muted: Rgb,
    pub faint: Rgb,
    pub accent: Rgb,
    /// Flame used as text/line (`#B45CFF` on dark; `#6D28D9` on paper).
    pub accent_line: Rgb,
    pub accent_hover: Rgb,
    pub copper: Rgb,
    pub brass: Rgb,
    pub teal: Rgb,
    pub amber: Rgb,
    pub accent_ink: Rgb,
    /// Aura tint behind the lockup (`#B45CFF` dark, `#6D28D9` light).
    pub aura: Rgb,
}

pub const DARK: Theme = Theme {
    dark: true,
    base: (7, 4, 13),
    card: (26, 14, 38),
    raised: (36, 20, 52),
    field: (10, 6, 18),
    ink: (244, 236, 255),
    muted: (185, 168, 214),
    faint: (138, 117, 173),
    accent: (180, 92, 255),
    accent_line: (180, 92, 255),
    accent_hover: (199, 125, 255),
    copper: (157, 107, 255),
    brass: (216, 180, 254),
    teal: (74, 222, 128),
    amber: (251, 191, 36),
    accent_ink: (7, 4, 13),
    aura: (180, 92, 255),
};

pub const LIGHT: Theme = Theme {
    dark: false,
    base: (244, 240, 250),
    card: (251, 249, 255),
    raised: (237, 228, 248),
    field: (237, 228, 248),
    ink: (18, 11, 29),
    muted: (85, 70, 110),
    faint: (111, 95, 140),
    accent: (180, 92, 255),
    accent_line: (109, 40, 217),
    accent_hover: (199, 125, 255),
    copper: (109, 40, 217),
    brass: (124, 58, 237),
    teal: (21, 128, 61),
    amber: (138, 90, 0),
    accent_ink: (7, 4, 13),
    aura: (109, 40, 217),
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Script {
    #[default]
    Latin,
    Cyrillic,
    Cjk,
}

impl Script {
    pub fn from_language(language: &str) -> Script {
        let language = language.to_ascii_lowercase();
        if language.starts_with("zh") || language.starts_with("ja") || language.starts_with("ko") {
            Script::Cjk
        } else if ["ru", "uk", "bg", "sr", "be", "kk", "mn"].iter().any(|p| language.starts_with(p)) {
            Script::Cyrillic
        } else {
            Script::Latin
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Part {
    #[default]
    None,
    Play,
    Quit,
    Check,
}

/// Everything the preparation window draws for one frame. Production fills this from the
/// localized strings and live progress; the preview harness fills it with synthetic values.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub heading: String,
    pub hint: String,
    pub percent: String,
    pub step: String,
    pub detail: String,
    pub eta: String,
    pub activity: String,
    pub kept: String,
    pub log: String,
    pub check: Option<String>,
    pub checked: bool,
    pub play: Option<String>,
    pub quit: String,
    pub hover: Part,
    pub focus: Part,
    pub finished: bool,
    pub fraction: f32,
    pub script: Script,
}

#[derive(Clone, Copy)]
struct Face {
    family: *mut GpFontFamily,
    style: i32,
}

struct Aura {
    bitmap: *mut GpBitmap,
    _pixels: Vec<u8>,
}

struct Fonts {
    _collection: *mut GpFontCollection,
    logo: Face,
    sans: Face,
    semibold: Face,
    mono: Face,
    heading_fallback: Face,
    cjk: Face,
    cjk_bold: Face,
    aura_dark: Option<Aura>,
    aura_light: Option<Aura>,
    _token: usize,
}

unsafe impl Send for Fonts {}
unsafe impl Sync for Fonts {}

static FONTS: OnceLock<Option<Fonts>> = OnceLock::new();

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn argb((r, g, b): Rgb, alpha: f32) -> u32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    (a << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

fn opaque((r, g, b): Rgb) -> u32 {
    0xFF00_0000 | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

unsafe fn system_face(name: &str, style: i32) -> Option<Face> {
    let wname = wide(name);
    let mut family: *mut GpFontFamily = std::ptr::null_mut();
    // SAFETY: `wname` is a live NUL-terminated wide string for the call; GDI+ allocates the
    // family and it is kept for the life of the process.
    let status = unsafe { GdipCreateFontFamilyFromName(wname.as_ptr(), std::ptr::null_mut(), &mut family) };
    (status == Ok && !family.is_null()).then_some(Face { family, style })
}

fn family_name(family: *const GpFontFamily) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: `family` is a live GDI+ family; `buf` is a 64-character buffer.
    let status = unsafe { GdipGetFamilyName(family, buf.as_mut_ptr(), 0) };
    if status != Ok {
        return String::new();
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

const AURA_W: i32 = 440;
const AURA_H: i32 = 210;

/// A smooth elliptical aura (`#B45CFF` 0.16 → 0.05 → 0 at `0, 0.45, 1`, or `#6D28D9`
/// 0.08 → 0.025 → 0 in light) as premultiplied BGRA, matching the original Indica art.
unsafe fn build_aura(dark: bool) -> Option<Aura> {
    let theme = if dark { &DARK } else { &LIGHT };
    let (center_a, mid_a) = if dark { (0.16f32, 0.05f32) } else { (0.08f32, 0.025f32) };
    // Ordered dither breaks the 8-bit contour rings a low-alpha violet glow would otherwise
    // show on the near-black ground.
    const BAYER: [[f32; 4]; 4] = [
        [0.0, 8.0, 2.0, 10.0],
        [12.0, 4.0, 14.0, 6.0],
        [3.0, 11.0, 1.0, 9.0],
        [15.0, 7.0, 13.0, 5.0],
    ];
    let mut pixels = vec![0u8; (AURA_W * AURA_H * 4) as usize];
    for y in 0..AURA_H {
        for x in 0..AURA_W {
            let nx = (x as f32 + 0.5 - AURA_W as f32 * 0.5) / (AURA_W as f32 * 0.5);
            let ny = (y as f32 + 0.5 - AURA_H as f32 * 0.5) / (AURA_H as f32 * 0.5);
            let r = (nx * nx + ny * ny).sqrt();
            if r >= 1.0 {
                continue;
            }
            let t = if r <= 0.45 {
                center_a + (mid_a - center_a) * (r / 0.45)
            } else {
                mid_a * (1.0 - (r - 0.45) / 0.55)
            };
            let threshold = (BAYER[(y & 3) as usize][(x & 3) as usize] / 16.0 - 0.5) * 0.85;
            let a8 = (t * 255.0 + threshold).round().clamp(0.0, 255.0) as u32;
            if a8 == 0 {
                continue;
            }
            let idx = ((y * AURA_W + x) * 4) as usize;
            // Premultiplied BGRA for PixelFormat32bppPARGB, consistent with `a8`.
            pixels[idx] = ((u32::from(theme.aura.2) * a8 + 127) / 255) as u8;
            pixels[idx + 1] = ((u32::from(theme.aura.1) * a8 + 127) / 255) as u8;
            pixels[idx + 2] = ((u32::from(theme.aura.0) * a8 + 127) / 255) as u8;
            pixels[idx + 3] = a8 as u8;
        }
    }
    let mut bitmap: *mut GpBitmap = std::ptr::null_mut();
    // SAFETY: `pixels` is leaked into `Aura` for the bitmap's lifetime.
    let status = unsafe {
        GdipCreateBitmapFromScan0(AURA_W, AURA_H, AURA_W * 4, PIXEL_FORMAT_32BPP_PARGB, pixels.as_ptr(), &mut bitmap)
    };
    if status == Ok && !bitmap.is_null() {
        Some(Aura { bitmap, _pixels: pixels })
    } else {
        None
    }
}

unsafe fn init_fonts() -> Option<Fonts> {
    let input = GdiplusStartupInput {
        GdiplusVersion: 1,
        DebugEventCallback: 0,
        SuppressBackgroundThread: 0,
        SuppressExternalCodecs: 0,
    };
    let mut token = 0usize;
    // SAFETY: standard GDI+ process startup; the token is kept for the process lifetime.
    if unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) } != Ok {
        return None;
    }
    let mut collection: *mut GpFontCollection = std::ptr::null_mut();
    // SAFETY: fresh private collection, populated before any family is handed out.
    if unsafe { GdipNewPrivateFontCollection(&mut collection) } != Ok || collection.is_null() {
        return None;
    }
    for bytes in [FONT_SANS, FONT_SEMIBOLD, FONT_MONO, FONT_LOGO] {
        // SAFETY: the embedded font bytes are static and outlive the collection.
        unsafe { GdipPrivateAddMemoryFont(collection, bytes.as_ptr().cast(), bytes.len() as i32) };
    }
    let mut count = 0i32;
    // SAFETY: querying the collection built just above.
    unsafe { GdipGetFontCollectionFamilyCount(collection, &mut count) };
    if std::env::var_os("INDICA_PREP_DEBUG").is_some() {
        eprintln!("prep fonts in private collection: {count}");
    }
    let mut families: Vec<*mut GpFontFamily> = Vec::new();
    if count > 0 {
        let mut ptrs = vec![std::ptr::null_mut::<GpFontFamily>(); count as usize];
        let mut found = 0i32;
        // SAFETY: `ptrs` has room for `count` family pointers.
        if unsafe { GdipGetFontCollectionFamilyList(collection, count, ptrs.as_mut_ptr(), &mut found) } == Ok {
            ptrs.truncate(found.max(0) as usize);
            families = ptrs;
        }
    }
    if std::env::var_os("INDICA_PREP_DEBUG").is_some() {
        for &family in &families {
            eprintln!("  family: {}", family_name(family));
        }
    }
    let find = |pred: &dyn Fn(&str) -> bool| -> Option<Face> {
        families.iter().find_map(|&family| {
            let name = family_name(family);
            pred(&name).then_some(Face { family, style: FontStyleRegular })
        })
    };
    let logo = find(&|name| name.to_ascii_lowercase().contains("archivo"))
        .or_else(|| unsafe { system_face("Segoe UI", FontStyleBold) })?;
    let sans = find(&|name| {
        let n = name.to_ascii_lowercase();
        n.contains("plex sans") && !n.contains("smbld") && !n.contains("semi")
    })
    .or_else(|| find(&|name| name.to_ascii_lowercase().contains("plex sans")))
    .or_else(|| unsafe { system_face("Segoe UI", FontStyleRegular) })?;
    let semibold = find(&|name| {
        let n = name.to_ascii_lowercase();
        n.contains("plex sans") && (n.contains("smbld") || n.contains("semi"))
    })
    .or_else(|| unsafe { system_face("Segoe UI", FontStyleBold) })?;
    let mono = find(&|name| name.to_ascii_lowercase().contains("plex mono"))
        .or_else(|| unsafe { system_face("Consolas", FontStyleRegular) })?;
    let heading_fallback = unsafe { system_face("Segoe UI", FontStyleBold) }
        .or_else(|| unsafe { system_face("Arial", FontStyleBold) })?;
    let cjk = unsafe { system_face("Microsoft YaHei UI", FontStyleRegular) }
        .or_else(|| unsafe { system_face("Microsoft YaHei", FontStyleRegular) })
        .or_else(|| unsafe { system_face("SimSun", FontStyleRegular) })
        .unwrap_or(sans);
    let cjk_bold = unsafe { system_face("Microsoft YaHei UI", FontStyleBold) }
        .or_else(|| unsafe { system_face("Microsoft YaHei", FontStyleBold) })
        .or_else(|| unsafe { system_face("SimHei", FontStyleRegular) })
        .unwrap_or(cjk);
    let aura_dark = unsafe { build_aura(true) };
    let aura_light = unsafe { build_aura(false) };
    Some(Fonts {
        _collection: collection,
        logo,
        sans,
        semibold,
        mono,
        heading_fallback,
        cjk,
        cjk_bold,
        aura_dark,
        aura_light,
        _token: token,
    })
}

fn fonts() -> Option<&'static Fonts> {
    // SAFETY: init_fonts keeps the GDI+ token, collection and families alive for the process.
    unsafe { FONTS.get_or_init(|| init_fonts()).as_ref() }
}

/// Whether the offline preview harness can draw (GDI+ started and fonts loaded).
pub fn ready() -> bool {
    fonts().is_some()
}

#[derive(Clone, Copy)]
enum Kind {
    Logo,
    Heading,
    Sans,
    SansBold,
    Mono,
    /// Log path: mono on Latin/Cyrillic, CJK sans on CJK locales.
    Log,
}

impl Kind {
    fn face(self, f: &Fonts, script: Script) -> Face {
        match self {
            Kind::Logo => f.logo,
            Kind::Heading => match script {
                Script::Cjk => f.cjk_bold,
                Script::Cyrillic => f.heading_fallback,
                Script::Latin => f.logo,
            },
            Kind::Sans => if script == Script::Cjk { f.cjk } else { f.sans },
            Kind::SansBold => if script == Script::Cjk { f.cjk_bold } else { f.semibold },
            Kind::Mono => f.mono,
            Kind::Log => if script == Script::Cjk { f.cjk } else { f.mono },
        }
    }
}

#[derive(Clone, Copy)]
enum HAlign {
    Left,
    Center,
    Right,
}

unsafe fn make_font(f: &Fonts, kind: Kind, script: Script, size: f32, scale: f32) -> Option<*mut GpFont> {
    let face = kind.face(f, script);
    let mut font: *mut GpFont = std::ptr::null_mut();
    // SAFETY: `face.family` lives for the process; GDI+ allocates the font.
    let status = unsafe { GdipCreateFont(face.family, (size * scale).max(1.0), face.style, UnitPixel, &mut font) };
    (status == Ok && !font.is_null()).then_some(font)
}

unsafe fn make_format(align: HAlign, wrap: bool, trim: i32) -> Option<*mut GpStringFormat> {
    let mut format: *mut GpStringFormat = std::ptr::null_mut();
    let mut flags = 0i32;
    if !wrap {
        flags |= StringFormatFlagsNoWrap;
    }
    // SAFETY: plain GDI+ string format.
    if unsafe { GdipCreateStringFormat(flags, 0, &mut format) } != Ok || format.is_null() {
        return None;
    }
    // SAFETY: `format` is live; all setters return status only.
    unsafe {
        GdipSetStringFormatAlign(format, match align {
            HAlign::Left => StringAlignmentNear,
            HAlign::Center => StringAlignmentCenter,
            HAlign::Right => StringAlignmentFar,
        });
        GdipSetStringFormatLineAlign(format, StringAlignmentNear);
        GdipSetStringFormatTrimming(format, trim);
        GdipSetStringFormatHotkeyPrefix(format, 0);
    }
    Some(format)
}

unsafe fn measure_width(f: &Fonts, g: *mut GpGraphics, text: &str, kind: Kind, script: Script, size: f32, scale: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let Some(font) = (unsafe { make_font(f, kind, script, size, scale) }) else { return 0.0 };
    let Some(format) = (unsafe { make_format(HAlign::Left, false, StringTrimmingNone) }) else {
        unsafe { GdipDeleteFont(font) };
        return 0.0;
    };
    let w = wide(text);
    let layout = RectF { X: 0.0, Y: 0.0, Width: 100_000.0 * scale, Height: 1000.0 * scale };
    let mut bbox = RectF::default();
    let (mut fitted, mut lines) = (0i32, 0i32);
    // SAFETY: all pointers are live for the call.
    let status = unsafe {
        GdipMeasureString(g, w.as_ptr(), (w.len() - 1) as i32, font, &layout, format, &mut bbox, &mut fitted, &mut lines)
    };
    unsafe {
        GdipDeleteStringFormat(format);
        GdipDeleteFont(font);
    }
    if status == Ok { bbox.Width / scale } else { 0.0 }
}

/// Draw a single line of text, vertically centred on `rect`, honouring horizontal alignment,
/// optional trimming and a fixed colour. Returns the logical width GDI+ measured.
unsafe fn draw_line(
    f: &Fonts,
    g: *mut GpGraphics,
    text: &str,
    kind: Kind,
    script: Script,
    size: f32,
    colour: Rgb,
    alpha: f32,
    rect: [f32; 4],
    align: HAlign,
    trim: i32,
    scale: f32,
) -> f32 {
    if text.is_empty() || rect[2] <= 0.0 || rect[3] <= 0.0 {
        return 0.0;
    }
    let Some(font) = (unsafe { make_font(f, kind, script, size, scale) }) else { return 0.0 };
    let Some(format) = (unsafe { make_format(align, false, trim) }) else {
        unsafe { GdipDeleteFont(font) };
        return 0.0;
    };
    let w = wide(text);
    let len = (w.len() - 1) as i32;
    let probe = RectF { X: 0.0, Y: 0.0, Width: (rect[2] * scale).max(1.0), Height: 2000.0 * scale };
    let mut bbox = RectF::default();
    let (mut fitted, mut lines) = (0i32, 0i32);
    // SAFETY: live pointers for the measurement.
    unsafe {
        GdipMeasureString(g, w.as_ptr(), len, font, &probe, format, &mut bbox, &mut fitted, &mut lines);
    }
    let top = (rect[1] + rect[3] * 0.5) * scale - (bbox.Y + bbox.Height * 0.5);
    let layout = RectF {
        X: rect[0] * scale,
        Y: top,
        Width: (rect[2] * scale).max(1.0),
        Height: (bbox.Height + 8.0 * scale).max(1.0),
    };
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    // SAFETY: live graphics, font, format and string; brush deleted below.
    unsafe {
        if GdipCreateSolidFill(argb(colour, alpha), &mut brush) == Ok && !brush.is_null() {
            GdipDrawString(g, w.as_ptr(), len, font, &layout, format, brush as *const GpBrush);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
        GdipDeleteStringFormat(format);
        GdipDeleteFont(font);
    }
    bbox.Width / scale
}

/// Draw wrapped text in `rect` (top aligned, ellipsis at the last line if needed).
unsafe fn draw_wrapped(
    f: &Fonts,
    g: *mut GpGraphics,
    text: &str,
    kind: Kind,
    script: Script,
    size: f32,
    colour: Rgb,
    alpha: f32,
    rect: [f32; 4],
    align: HAlign,
    scale: f32,
) {
    if text.is_empty() || rect[2] <= 0.0 || rect[3] <= 0.0 {
        return;
    }
    let Some(font) = (unsafe { make_font(f, kind, script, size, scale) }) else { return };
    let Some(format) = (unsafe { make_format(align, true, StringTrimmingEllipsisWord) }) else {
        unsafe { GdipDeleteFont(font) };
        return;
    };
    let w = wide(text);
    let layout = RectF {
        X: rect[0] * scale,
        Y: rect[1] * scale,
        Width: rect[2] * scale,
        Height: rect[3] * scale,
    };
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    // SAFETY: live graphics, font, format and string; brush deleted below.
    unsafe {
        if GdipCreateSolidFill(argb(colour, alpha), &mut brush) == Ok && !brush.is_null() {
            GdipDrawString(g, w.as_ptr(), (w.len() - 1) as i32, font, &layout, format, brush as *const GpBrush);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
        GdipDeleteStringFormat(format);
        GdipDeleteFont(font);
    }
}

unsafe fn rounded_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> *mut GpPath {
    let mut path: *mut GpPath = std::ptr::null_mut();
    // SAFETY: plain GDI+ path.
    if unsafe { GdipCreatePath(FillModeWinding, &mut path) } != Ok || path.is_null() {
        return std::ptr::null_mut();
    }
    let r = radius.max(0.0).min(w.abs() * 0.5).min(h.abs() * 0.5);
    // SAFETY: `path` is live.
    unsafe {
        if r <= 0.05 {
            GdipAddPathRectangle(path, x, y, w, h);
        } else {
            let d = r * 2.0;
            GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        }
        GdipClosePathFigure(path);
    }
    path
}

unsafe fn fill_round_rect(g: *mut GpGraphics, x: f32, y: f32, w: f32, h: f32, radius: f32, colour: Rgb, alpha: f32) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    // SAFETY: live graphics; path and brush made and freed here.
    unsafe {
        let path = rounded_path(x, y, w, h, radius);
        if path.is_null() {
            return;
        }
        let mut brush: *mut GpSolidFill = std::ptr::null_mut();
        if GdipCreateSolidFill(argb(colour, alpha), &mut brush) == Ok && !brush.is_null() {
            GdipFillPath(g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
        GdipDeletePath(path);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn stroke_round_rect(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    colour: Rgb,
    alpha: f32,
    width: f32,
) {
    // SAFETY: live graphics; path and pen made and freed here.
    unsafe {
        let path = rounded_path(x, y, w, h, radius);
        if path.is_null() {
            return;
        }
        let mut pen: *mut GpPen = std::ptr::null_mut();
        if GdipCreatePen1(argb(colour, alpha), width.max(1.0), UnitPixel, &mut pen) == Ok && !pen.is_null() {
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
        GdipDeletePath(path);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn fill_round_gradient(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    from: Rgb,
    to: Rgb,
    vertical: bool,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    // SAFETY: live graphics; path and gradient brush made and freed here.
    unsafe {
        let path = rounded_path(x, y, w, h, radius);
        if path.is_null() {
            return;
        }
        let (p1, p2) = if vertical {
            (PointF { X: x, Y: y }, PointF { X: x, Y: y + h })
        } else {
            (PointF { X: x, Y: y + h * 0.5 }, PointF { X: x + w, Y: y + h * 0.5 })
        };
        let mut brush: *mut GpLineGradient = std::ptr::null_mut();
        if GdipCreateLineBrush(&p1, &p2, opaque(from), opaque(to), WrapModeTile, &mut brush) == Ok && !brush.is_null() {
            GdipSetLineGammaCorrection(brush, 1);
            GdipFillPath(g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
        GdipDeletePath(path);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn fill_round_gradient_alpha(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    from: Rgb,
    from_a: f32,
    to: Rgb,
    to_a: f32,
    vertical: bool,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    // SAFETY: live graphics; path and gradient brush made and freed here.
    unsafe {
        let path = rounded_path(x, y, w, h, radius);
        if path.is_null() {
            return;
        }
        let (p1, p2) = if vertical {
            (PointF { X: x, Y: y }, PointF { X: x, Y: y + h })
        } else {
            (PointF { X: x, Y: y + h * 0.5 }, PointF { X: x + w, Y: y + h * 0.5 })
        };
        let mut brush: *mut GpLineGradient = std::ptr::null_mut();
        if GdipCreateLineBrush(&p1, &p2, argb(from, from_a), argb(to, to_a), WrapModeTile, &mut brush) == Ok && !brush.is_null() {
            GdipFillPath(g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
        GdipDeletePath(path);
    }
}

unsafe fn draw_aura(g: *mut GpGraphics, f: &Fonts, theme: &Theme, scale: f32) {
    let aura = if theme.dark { f.aura_dark.as_ref() } else { f.aura_light.as_ref() };
    let Some(aura) = aura else { return };
    // SAFETY: the cached bitmap lives for the process; GDI+ copies the pixels in the call.
    unsafe {
        GdipDrawImageRect(
            g,
            aura.bitmap as *mut GpImage,
            (AURA_CENTER[0] - AURA_RADII[0]) * scale,
            (AURA_CENTER[1] - AURA_RADII[1]) * scale,
            AURA_RADII[0] * 2.0 * scale,
            AURA_RADII[1] * 2.0 * scale,
        );
    }
}

unsafe fn draw_lockup(g: *mut GpGraphics, theme: &Theme, scale: f32) {
    let data = if theme.dark { LOCKUP_DARK } else { LOCKUP_LIGHT };
    // SAFETY: static premultiplied BGRA pixels; bitmap points at them and is disposed after the
    // draw, inside this call.
    unsafe {
        let mut bitmap: *mut GpBitmap = std::ptr::null_mut();
        if GdipCreateBitmapFromScan0(
            LOCKUP_W,
            LOCKUP_H,
            LOCKUP_W * 4,
            PIXEL_FORMAT_32BPP_PARGB,
            data.as_ptr(),
            &mut bitmap,
        ) != Ok
            || bitmap.is_null()
        {
            return;
        }
        GdipDrawImageRect(
            g,
            bitmap as *mut GpImage,
            LOCKUP_RECT[0] * scale,
            LOCKUP_RECT[1] * scale,
            LOCKUP_RECT[2] * scale,
            LOCKUP_RECT[3] * scale,
        );
        GdipDisposeImage(bitmap as *mut GpImage);
    }
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    play: Option<[f32; 4]>,
    quit: [f32; 4],
    check_box: [f32; 4],
    check_row: [f32; 4],
    kept: [f32; 4],
    log: [f32; 4],
}

unsafe fn layout(f: &Fonts, g: *mut GpGraphics, scene: &Scene, scale: f32) -> Layout {
    let btn_px = 15.0f32;
    let pad = 24.0f32;
    let gap = 12.0f32;
    let quit_label = if scene.quit.is_empty() { "Quit" } else { &scene.quit };
    let quit_w = (unsafe { measure_width(f, g, quit_label, Kind::SansBold, scene.script, btn_px, scale) } + pad * 2.0).max(96.0);
    let quit = [INNER_RIGHT - quit_w, CONTROL_TOP, quit_w, BUTTON_HEIGHT];
    let play = scene.play.as_ref().map(|label| {
        let w = (unsafe { measure_width(f, g, label, Kind::SansBold, scene.script, btn_px, scale) } + pad * 2.0).max(136.0);
        [quit[0] - gap - w, CONTROL_TOP, w, BUTTON_HEIGHT]
    });
    let controls_right = play.map_or(quit[0], |p| p[0]);
    let box_size = CHECK_SIZE;
    let box_y = CONTROL_TOP + (BUTTON_HEIGHT - box_size) * 0.5;
    let check_box = [INNER_LEFT, box_y, box_size, box_size];
    let check_row = [INNER_LEFT, CONTROL_TOP, (controls_right - gap - INNER_LEFT).max(0.0), BUTTON_HEIGHT];
    let kept = if scene.check.is_some() {
        [INNER_LEFT, 474.0, (controls_right - gap - INNER_LEFT).max(200.0), 22.0]
    } else {
        [INNER_LEFT, CONTROL_TOP + 2.0, (controls_right - 16.0 - INNER_LEFT).max(200.0), 40.0]
    };
    let log = [INNER_LEFT, 513.0, INNER_RIGHT - INNER_LEFT, 16.0];
    Layout { play, quit, check_box, check_row, kept, log }
}

/// Hit-test logical client coordinates (0..960, 0..540). Returns the control under the point.
pub fn hit_test(scene: &Scene, x: f32, y: f32) -> Part {
    let Some(f) = fonts() else { return Part::None };
    // Measure through a screen DC; only used on pointer events, never in the draw path.
    unsafe {
        use windows_sys::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
        let hdc = GetDC(std::ptr::null_mut());
        let mut g: *mut GpGraphics = std::ptr::null_mut();
        if hdc.is_null() || GdipCreateFromHDC(hdc, &mut g) != Ok || g.is_null() {
            if !hdc.is_null() {
                ReleaseDC(std::ptr::null_mut(), hdc);
            }
            return Part::None;
        }
        let lay = layout(f, g, scene, 1.0);
        GdipDeleteGraphics(g);
        ReleaseDC(std::ptr::null_mut(), hdc);
        let inside = |r: [f32; 4]| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3];
        if lay.play.is_some_and(inside) {
            Part::Play
        } else if inside(lay.quit) {
            Part::Quit
        } else if scene.check.is_some() && inside(lay.check_row) {
            Part::Check
        } else {
            Part::None
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_check(g: *mut GpGraphics, f: &Fonts, theme: &Theme, scene: &Scene, lay: &Layout, scale: f32) {
    let box_r = [lay.check_box[0] * scale, lay.check_box[1] * scale, lay.check_box[2] * scale, lay.check_box[3] * scale];
    let hot = scene.hover == Part::Check || scene.focus == Part::Check;
    let radius = 6.0 * scale;
    // SAFETY: live graphics; helpers own their GDI+ objects.
    unsafe {
        if scene.checked {
            fill_round_gradient(
                g,
                box_r[0],
                box_r[1],
                box_r[2],
                box_r[3],
                radius,
                theme.accent_hover,
                theme.accent,
                true,
            );
            if !theme.dark {
                stroke_round_rect(g, box_r[0], box_r[1], box_r[2], box_r[3], radius, theme.accent_line, 1.0, 1.0 * scale);
            }
            // Tick in the accent's ink.
            let mut pen: *mut GpPen = std::ptr::null_mut();
            if GdipCreatePen1(opaque(theme.accent_ink), 2.2 * scale, UnitPixel, &mut pen) == Ok && !pen.is_null() {
                GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, 0);
                GdipSetPenLineJoin(pen, LineJoinRound);
                let x = box_r[0];
                let y = box_r[1];
                let w = box_r[2];
                let h = box_r[3];
                GdipDrawLine(g, pen, x + w * 0.24, y + h * 0.52, x + w * 0.43, y + h * 0.70);
                GdipDrawLine(g, pen, x + w * 0.43, y + h * 0.70, x + w * 0.77, y + h * 0.31);
                GdipDeletePen(pen);
            }
        } else {
            fill_round_rect(g, box_r[0], box_r[1], box_r[2], box_r[3], radius, theme.field, 1.0);
            let border = if hot { theme.accent_hover } else { theme.muted };
            stroke_round_rect(g, box_r[0], box_r[1], box_r[2], box_r[3], radius, border, if hot { 1.0 } else { 0.85 }, 1.4 * scale);
        }
        // Focus ring: 2 px at 3 px offset (tokens.shape.focusRing).
        if scene.focus == Part::Check {
            let off = 3.0 * scale;
            stroke_round_rect(
                g,
                box_r[0] - off,
                box_r[1] - off,
                box_r[2] + off * 2.0,
                box_r[3] + off * 2.0,
                radius + off,
                theme.accent_line,
                1.0,
                2.0 * scale,
            );
        }
        if let Some(label) = &scene.check {
            let rect = [lay.check_row[0] + CHECK_SIZE + 12.0, lay.check_row[1], lay.check_row[2] - CHECK_SIZE - 12.0, lay.check_row[3]];
            draw_line(
                f,
                g,
                label,
                Kind::Sans,
                scene.script,
                14.0,
                theme.ink,
                if scene.checked || hot { 1.0 } else { 0.92 },
                rect,
                HAlign::Left,
                StringTrimmingEllipsisCharacter,
                scale,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_button(
    g: *mut GpGraphics,
    f: &Fonts,
    theme: &Theme,
    scene: &Scene,
    rect: [f32; 4],
    label: &str,
    primary: bool,
    part: Part,
    scale: f32,
) {
    let x = rect[0] * scale;
    let y = rect[1] * scale;
    let w = rect[2] * scale;
    let h = rect[3] * scale;
    let r = BUTTON_RADIUS * scale;
    let hot = scene.hover == part;
    let focused = scene.focus == part;
    // SAFETY: live graphics; helpers own their GDI+ objects.
    unsafe {
        if primary {
            let (top, bottom) = if hot && theme.dark {
                (theme.brass, theme.accent_hover)
            } else {
                (theme.accent_hover, theme.accent)
            };
            fill_round_gradient(g, x, y, w, h, r, top, bottom, true);
            if !theme.dark {
                stroke_round_rect(g, x, y, w, h, r, theme.accent_line, 1.0, 1.0 * scale);
            }
            draw_line(
                f,
                g,
                label,
                Kind::SansBold,
                scene.script,
                15.0,
                theme.accent_ink,
                1.0,
                rect,
                HAlign::Center,
                StringTrimmingEllipsisCharacter,
                scale,
            );
        } else {
            let fill_alpha = if hot { 1.0 } else { 0.55 };
            fill_round_rect(g, x, y, w, h, r, theme.raised, fill_alpha);
            let border = if hot { theme.accent_hover } else { theme.muted };
            stroke_round_rect(g, x, y, w, h, r, border, if hot { 0.9 } else { 0.45 }, 1.0 * scale);
            draw_line(
                f,
                g,
                label,
                Kind::SansBold,
                scene.script,
                15.0,
                theme.ink,
                0.95,
                rect,
                HAlign::Center,
                StringTrimmingEllipsisCharacter,
                scale,
            );
        }
        if focused {
            let off = 3.0 * scale;
            stroke_round_rect(g, x - off, y - off, w + off * 2.0, h + off * 2.0, r + off, theme.accent_line, 1.0, 2.0 * scale);
        }
    }
}

/// Draw the whole preparation window into `g` at `scale` (pixels per logical 96-dpi pixel).
/// The caller clears/sizes the target and owns `g`. `draw` clears the surface to the theme base.
///
/// # Safety
/// `g` must be a valid GDI+ graphics context for a surface at least `ceil(960*scale)` ×
/// `ceil(540*scale)` pixels, used on one thread.
pub unsafe fn draw(g: *mut GpGraphics, scale: f32, scene: &Scene, theme: &Theme) {
    if g.is_null() || !scale.is_finite() || scale <= 0.0 {
        return;
    }
    let Some(f) = fonts() else { return };
    // SAFETY: caller guarantees a valid graphics context and target size.
    unsafe {
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetTextRenderingHint(g, TextRenderingHintAntiAlias);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
        GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
        GdipSetCompositingQuality(g, CompositingQualityHighQuality);
        GdipSetCompositingMode(g, CompositingModeSourceOver);
        GdipSetPageUnit(g, UnitPixel);

        GdipGraphicsClear(g, opaque(theme.base));
        draw_aura(g, f, theme, scale);
        draw_lockup(g, theme, scale);

        // Heading: Archivo Expanded ExtraBold (40 px; shrinks only if a longer localized title
        // would not fit the 872-unit column). Cyrillic/CJK use the system fallback.
        let mut heading_px = 40.0f32;
        while heading_px > 28.0 {
            let w = measure_width(f, g, &scene.heading, Kind::Heading, scene.script, heading_px, scale);
            if w <= HEADING_RECT[2] {
                break;
            }
            heading_px -= 1.0;
        }
        draw_line(
            f,
            g,
            &scene.heading,
            Kind::Heading,
            scene.script,
            heading_px,
            theme.ink,
            1.0,
            HEADING_RECT,
            HAlign::Left,
            StringTrimmingEllipsisCharacter,
            scale,
        );
        draw_wrapped(
            f,
            g,
            &scene.hint,
            Kind::Sans,
            scene.script,
            16.0,
            theme.muted,
            1.0,
            HINT_RECT,
            HAlign::Left,
            scale,
        );

        // One panel: `#1A0E26`, r3 = 28 px, hairline edge.
        let card = [
            CARD_RECT[0] * scale,
            CARD_RECT[1] * scale,
            CARD_RECT[2] * scale,
            CARD_RECT[3] * scale,
        ];
        fill_round_rect(g, card[0], card[1], card[2], card[3], 28.0 * scale, theme.card, 1.0);
        stroke_round_rect(
            g,
            card[0],
            card[1],
            card[2],
            card[3],
            28.0 * scale,
            theme.ink,
            if theme.dark { 0.10 } else { 0.10 },
            1.0 * scale,
        );

        // Big percentage (30 px Plex Mono Medium, flame) and step line.
        draw_line(
            f,
            g,
            &scene.percent,
            Kind::Mono,
            scene.script,
            30.0,
            theme.accent_line,
            1.0,
            [INNER_LEFT, 302.0, 122.0, 58.0],
            HAlign::Left,
            StringTrimmingEllipsisCharacter,
            scale,
        );
        draw_line(
            f,
            g,
            &scene.step,
            Kind::SansBold,
            scene.script,
            15.5,
            if scene.finished { theme.teal } else { theme.ink },
            1.0,
            [184.0, 306.0, INNER_RIGHT - 184.0, 26.0],
            HAlign::Left,
            StringTrimmingEllipsisCharacter,
            scale,
        );
        draw_line(
            f,
            g,
            &scene.detail,
            Kind::Sans,
            scene.script,
            15.0,
            theme.ink,
            0.96,
            [184.0, 334.0, 432.0, 26.0],
            HAlign::Left,
            StringTrimmingEllipsisCharacter,
            scale,
        );
        draw_line(
            f,
            g,
            &scene.eta,
            Kind::Sans,
            scene.script,
            15.0,
            theme.muted,
            1.0,
            [624.0, 334.0, INNER_RIGHT - 624.0, 26.0],
            HAlign::Right,
            StringTrimmingEllipsisCharacter,
            scale,
        );

        // Progress bar: 6 px, bar radius 3, track raised, fill copper → flame across the track.
        let bar_x = INNER_LEFT;
        let bar_y = BAR_TOP;
        let bar_w = INNER_RIGHT - INNER_LEFT;
        let bar_h = BAR_HEIGHT;
        fill_round_rect(g, bar_x * scale, bar_y * scale, bar_w * scale, bar_h * scale, 3.0 * scale, theme.raised, 1.0);
        let fraction = if scene.finished { 1.0 } else { scene.fraction.clamp(0.0, 1.0) };
        if fraction > 0.0 {
            let fill_w = (bar_w * fraction).max(bar_h);
            let path = rounded_path(bar_x * scale, bar_y * scale, fill_w * scale, bar_h * scale, 3.0 * scale);
            if !path.is_null() {
                let p1 = PointF { X: bar_x * scale, Y: (bar_y + bar_h * 0.5) * scale };
                let p2 = PointF { X: (bar_x + bar_w) * scale, Y: (bar_y + bar_h * 0.5) * scale };
                let mut brush: *mut GpLineGradient = std::ptr::null_mut();
                if GdipCreateLineBrush(&p1, &p2, opaque(theme.copper), opaque(theme.accent_line), WrapModeTile, &mut brush) == Ok
                    && !brush.is_null()
                {
                    GdipSetLineGammaCorrection(brush, 1);
                    GdipFillPath(g, brush as *mut GpBrush, path);
                    GdipDeleteBrush(brush as *mut GpBrush);
                }
                GdipDeletePath(path);
            }
        }

        // Activity note in soft brass; nothing is said when empty.
        draw_line(
            f,
            g,
            &scene.activity,
            Kind::Sans,
            scene.script,
            13.0,
            theme.brass,
            1.0,
            [INNER_LEFT, 389.0, INNER_RIGHT - INNER_LEFT, 20.0],
            HAlign::Left,
            StringTrimmingEllipsisCharacter,
            scale,
        );

        let lay = layout(f, g, scene, scale);
        if scene.check.is_some() {
            draw_check(g, f, theme, scene, &lay, scale);
        }
        if !scene.kept.is_empty() {
            let colour = if scene.check.is_some() { theme.faint } else { theme.muted };
            draw_wrapped(
                f,
                g,
                &scene.kept,
                Kind::Sans,
                scene.script,
                if scene.check.is_some() { 12.5 } else { 13.0 },
                colour,
                1.0,
                lay.kept,
                HAlign::Left,
                scale,
            );
        }
        if let (Some(play_rect), Some(play_label)) = (lay.play, scene.play.as_deref()) {
            draw_button(g, f, theme, scene, play_rect, play_label, true, Part::Play, scale);
        }
        draw_button(g, f, theme, scene, lay.quit, &scene.quit, false, Part::Quit, scale);

        // Log path below the panel, discreet but at AA contrast.
        draw_line(
            f,
            g,
            &scene.log,
            Kind::Log,
            scene.script,
            11.5,
            theme.faint,
            1.0,
            lay.log,
            HAlign::Left,
            StringTrimmingEllipsisPath,
            scale,
        );
    }
}

/// Smallest fixture helper: create an ARGB GDI+ bitmap of `(width, height)`, draw the scene at
/// `scale`, and return the bitmap. Used by the isolated preview harness only.
///
/// # Safety
/// Returned bitmap is owned by the caller and must be disposed with `GdipDisposeImage`.
pub unsafe fn render_bitmap(scale: f32, scene: &Scene, theme: &Theme) -> Option<*mut GpBitmap> {
    let w = (WIDTH * scale).round() as i32;
    let h = (HEIGHT * scale).round() as i32;
    let mut bitmap: *mut GpBitmap = std::ptr::null_mut();
    // SAFETY: GDI+ bitmap allocation; `scan0` null lets GDI+ own the pixels.
    if unsafe { GdipCreateBitmapFromScan0(w, h, 0, PIXEL_FORMAT_32BPP_ARGB, std::ptr::null(), &mut bitmap) } != Ok
        || bitmap.is_null()
    {
        return None;
    }
    let mut graphics: *mut GpGraphics = std::ptr::null_mut();
    // SAFETY: `bitmap` is live.
    if unsafe { GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut graphics) } != Ok || graphics.is_null() {
        unsafe { GdipDisposeImage(bitmap as *mut GpImage) };
        return None;
    }
    unsafe { draw(graphics, scale, scene, theme) };
    // SAFETY: the graphics context is no longer needed for saving the bitmap.
    unsafe { GdipDeleteGraphics(graphics) };
    Some(bitmap)
}

/// Save a GDI+ bitmap to a PNG file.
///
/// # Safety
/// `bitmap` must be a live GDI+ bitmap.
pub unsafe fn save_png(bitmap: *mut GpBitmap, path: &std::path::Path) -> bool {
    let wide_path = wide(&path.to_string_lossy());
    // PNG encoder CLSID `{557cf406-1a04-11d3-9a73-0000f81ef32e}` (GdipSaveImageToFile
    // wants the encoder CLSID, not the `ImageFormatPNG` format GUID).
    let png_encoder = windows_sys::core::GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
    // SAFETY: `png_encoder` is the registered PNG encoder CLSID.
    let status = unsafe { GdipSaveImageToFile(bitmap as *mut GpImage, wide_path.as_ptr(), &png_encoder, std::ptr::null()) };
    if status != Ok && std::env::var_os("INDICA_PREP_DEBUG").is_some() {
        eprintln!("GdipSaveImageToFile({}) -> {status}", path.display());
    }
    status == Ok
}

// ---------------------------------------------------------------------------
// First-run options screen (same window, Indica Purple Haze design)
// ---------------------------------------------------------------------------

/// The controls of the first-run options screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum OptionsPart {
    #[default]
    None,
    Preset(usize),
    Raw,
    Shortcut,
    Play,
    Quit,
}

/// One preset tile on the first-run options screen.
#[derive(Clone, Debug, Default)]
pub struct PresetTile {
    pub name: String,
    pub line: String,
}

/// Everything the first-run options screen draws for one frame.
#[derive(Clone, Debug, Default)]
pub struct OptionsScene {
    pub heading: String,
    pub hint: String,
    pub presets_label: String,
    pub derived: String,
    pub presets: Vec<PresetTile>,
    pub selected: Option<usize>,
    pub raw: String,
    pub raw_line: String,
    pub raw_checked: bool,
    pub raw_enabled: bool,
    pub raw_note: Option<String>,
    pub shortcut: String,
    pub shortcut_line: String,
    pub shortcut_checked: bool,
    pub unsupported: String,
    pub play: String,
    pub play_line: String,
    pub quit: String,
    pub hover: OptionsPart,
    pub focus: OptionsPart,
    pub script: Script,
}

pub const OPTIONS_PANEL: [f32; 4] = [32.0, 204.0, 896.0, 306.0];
const OPTIONS_HEADING: [f32; 4] = [44.0, 124.0, 872.0, 42.0];
const OPTIONS_HINT: [f32; 4] = [64.0, 170.0, 832.0, 32.0];
const OPTIONS_INNER_LEFT: f32 = 64.0;
const OPTIONS_INNER_RIGHT: f32 = 896.0;
const OPTIONS_TILE_TOP: f32 = 240.0;
const OPTIONS_TILE_HEIGHT: f32 = 70.0;
const OPTIONS_TILE_GAP: f32 = 10.0;
const OPTIONS_RAW_TOP: f32 = 316.0;
const OPTIONS_SHORTCUT_TOP: f32 = 370.0;
const OPTIONS_UNSUPPORTED_TOP: f32 = 408.0;
const OPTIONS_BUTTON_TOP: f32 = 454.0;
const OPTIONS_BUTTON_HEIGHT: f32 = 42.0;
const OPTIONS_CHECK: f32 = 20.0;

struct OptionsLayout {
    tiles: Vec<[f32; 4]>,
    raw_box: [f32; 4],
    raw_row: [f32; 4],
    shortcut_box: [f32; 4],
    shortcut_row: [f32; 4],
    play: [f32; 4],
    quit: [f32; 4],
}

fn options_layout(f: &Fonts, g: *mut GpGraphics, scene: &OptionsScene, scale: f32) -> OptionsLayout {
    let inner = OPTIONS_INNER_RIGHT - OPTIONS_INNER_LEFT;
    let count = scene.presets.len().max(1);
    let gap = OPTIONS_TILE_GAP;
    let tile_w = (inner - gap * (count.saturating_sub(1)) as f32) / count as f32;
    let tiles = (0..count)
        .map(|i| [OPTIONS_INNER_LEFT + i as f32 * (tile_w + gap), OPTIONS_TILE_TOP, tile_w, OPTIONS_TILE_HEIGHT])
        .collect();
    let raw_box = [OPTIONS_INNER_LEFT, OPTIONS_RAW_TOP + 2.0, OPTIONS_CHECK, OPTIONS_CHECK];
    let raw_row = [OPTIONS_INNER_LEFT, OPTIONS_RAW_TOP, inner, 26.0];
    let shortcut_box = [OPTIONS_INNER_LEFT, OPTIONS_SHORTCUT_TOP + 2.0, OPTIONS_CHECK, OPTIONS_CHECK];
    let shortcut_row = [OPTIONS_INNER_LEFT, OPTIONS_SHORTCUT_TOP, inner, 26.0];
    let quit_label = if scene.quit.is_empty() { "Quit" } else { &scene.quit };
    let quit_w = (unsafe { measure_width(f, g, quit_label, Kind::SansBold, scene.script, 15.0, scale) } + 48.0).max(96.0);
    let quit = [OPTIONS_INNER_RIGHT - quit_w, OPTIONS_BUTTON_TOP, quit_w, OPTIONS_BUTTON_HEIGHT];
    let play_label = if scene.play.is_empty() { "Play" } else { &scene.play };
    let play_w = (unsafe { measure_width(f, g, play_label, Kind::SansBold, scene.script, 15.0, scale) } + 48.0).max(136.0);
    let play = [quit[0] - 12.0 - play_w, OPTIONS_BUTTON_TOP, play_w, OPTIONS_BUTTON_HEIGHT];
    OptionsLayout { tiles, raw_box, raw_row, shortcut_box, shortcut_row, play, quit }
}

/// Hit-test logical client coordinates (0..960, 0..540) on the first-run screen.
pub fn options_hit_test(scene: &OptionsScene, x: f32, y: f32) -> OptionsPart {
    let Some(f) = fonts() else { return OptionsPart::None };
    unsafe {
        use windows_sys::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
        let hdc = GetDC(std::ptr::null_mut());
        let mut g: *mut GpGraphics = std::ptr::null_mut();
        if hdc.is_null() || GdipCreateFromHDC(hdc, &mut g) != Ok || g.is_null() {
            if !hdc.is_null() {
                ReleaseDC(std::ptr::null_mut(), hdc);
            }
            return OptionsPart::None;
        }
        let lay = options_layout(f, g, scene, 1.0);
        GdipDeleteGraphics(g);
        ReleaseDC(std::ptr::null_mut(), hdc);
        let inside = |r: [f32; 4]| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3];
        for (i, tile) in lay.tiles.iter().enumerate() {
            if inside(*tile) {
                return OptionsPart::Preset(i);
            }
        }
        if inside(lay.raw_row) {
            return OptionsPart::Raw;
        }
        if inside(lay.shortcut_row) {
            return OptionsPart::Shortcut;
        }
        if inside(lay.play) {
            return OptionsPart::Play;
        }
        if inside(lay.quit) {
            return OptionsPart::Quit;
        }
        OptionsPart::None
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_options_button(
    g: *mut GpGraphics,
    f: &Fonts,
    theme: &Theme,
    scene: &OptionsScene,
    rect: [f32; 4],
    label: &str,
    primary: bool,
    hover: bool,
    focused: bool,
    scale: f32,
) {
    let x = rect[0] * scale;
    let y = rect[1] * scale;
    let w = rect[2] * scale;
    let h = rect[3] * scale;
    let r = BUTTON_RADIUS * scale;
    // SAFETY: live graphics; helpers own their GDI+ objects.
    unsafe {
        if primary {
            let (top, bottom) = if hover && theme.dark { (theme.brass, theme.accent_hover) } else { (theme.accent_hover, theme.accent) };
            fill_round_gradient(g, x, y, w, h, r, top, bottom, true);
            if !theme.dark {
                stroke_round_rect(g, x, y, w, h, r, theme.accent_line, 1.0, 1.0 * scale);
            }
            draw_line(f, g, label, Kind::SansBold, scene.script, 15.0, theme.accent_ink, 1.0, rect, HAlign::Center, StringTrimmingEllipsisCharacter, scale);
        } else {
            fill_round_rect(g, x, y, w, h, r, theme.raised, if hover { 1.0 } else { 0.55 });
            let border = if hover { theme.accent_hover } else { theme.muted };
            stroke_round_rect(g, x, y, w, h, r, border, if hover { 0.9 } else { 0.45 }, 1.0 * scale);
            draw_line(f, g, label, Kind::SansBold, scene.script, 15.0, theme.ink, 0.95, rect, HAlign::Center, StringTrimmingEllipsisCharacter, scale);
        }
        if focused {
            let off = 3.0 * scale;
            stroke_round_rect(g, x - off, y - off, w + off * 2.0, h + off * 2.0, r + off, theme.accent_line, 1.0, 2.0 * scale);
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_options_check(
    g: *mut GpGraphics,
    f: &Fonts,
    theme: &Theme,
    scene: &OptionsScene,
    box_rect: [f32; 4],
    row_rect: [f32; 4],
    title: &str,
    line: &str,
    checked: bool,
    enabled: bool,
    hot: bool,
    focused: bool,
    scale: f32,
) {
    let box_r = [box_rect[0] * scale, box_rect[1] * scale, box_rect[2] * scale, box_rect[3] * scale];
    let radius = 6.0 * scale;
    let alpha = if enabled { 1.0 } else { 0.5 };
    // SAFETY: live graphics; helpers own their GDI+ objects.
    unsafe {
        if checked {
            let (a, b) = if enabled { (theme.accent_hover, theme.accent) } else { (theme.muted, theme.faint) };
            fill_round_gradient(g, box_r[0], box_r[1], box_r[2], box_r[3], radius, a, b, true);
            if !theme.dark {
                stroke_round_rect(g, box_r[0], box_r[1], box_r[2], box_r[3], radius, theme.accent_line, alpha, 1.0 * scale);
            }
            let mut pen: *mut GpPen = std::ptr::null_mut();
            if GdipCreatePen1(argb(theme.accent_ink, alpha), 2.2 * scale, UnitPixel, &mut pen) == Ok && !pen.is_null() {
                GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, 0);
                GdipSetPenLineJoin(pen, LineJoinRound);
                let (x, y, w, h) = (box_r[0], box_r[1], box_r[2], box_r[3]);
                GdipDrawLine(g, pen, x + w * 0.24, y + h * 0.52, x + w * 0.43, y + h * 0.70);
                GdipDrawLine(g, pen, x + w * 0.43, y + h * 0.70, x + w * 0.77, y + h * 0.31);
                GdipDeletePen(pen);
            }
        } else {
            fill_round_rect(g, box_r[0], box_r[1], box_r[2], box_r[3], radius, theme.field, alpha);
            let border = if hot { theme.accent_hover } else { theme.muted };
            stroke_round_rect(g, box_r[0], box_r[1], box_r[2], box_r[3], radius, border, if hot { 1.0 } else { alpha * 0.85 }, 1.4 * scale);
        }
        if focused {
            let off = 3.0 * scale;
            stroke_round_rect(g, box_r[0] - off, box_r[1] - off, box_r[2] + off * 2.0, box_r[3] + off * 2.0, radius + off, theme.accent_line, 1.0, 2.0 * scale);
        }
        let tx = row_rect[0] + OPTIONS_CHECK + 10.0;
        let tw = row_rect[2] - OPTIONS_CHECK - 10.0;
        let title_rect = [tx, row_rect[1] - 2.0, tw, 21.0];
        draw_line(
            f,
            g,
            title,
            Kind::SansBold,
            scene.script,
            14.5,
            theme.ink,
            if enabled { 1.0 } else { 0.62 },
            title_rect,
            HAlign::Left,
            StringTrimmingEllipsisCharacter,
            scale,
        );
        draw_line(
            f,
            g,
            line,
            Kind::Sans,
            scene.script,
            11.5,
            theme.muted,
            if enabled { 1.0 } else { 0.6 },
            [tx, row_rect[1] + 18.0, tw, 16.0],
            HAlign::Left,
            StringTrimmingEllipsisCharacter,
            scale,
        );
    }
}

/// Draw the first-run options screen into `g` at `scale` (same window and tokens
/// as the preparation window).
///
/// # Safety
/// `g` must be a valid GDI+ graphics context for a surface at least `ceil(960*scale)` x
/// `ceil(540*scale)` pixels, used on one thread.
pub unsafe fn draw_options(g: *mut GpGraphics, scale: f32, scene: &OptionsScene, theme: &Theme) {
    if g.is_null() || !scale.is_finite() || scale <= 0.0 {
        return;
    }
    let Some(f) = fonts() else { return };
    // SAFETY: caller guarantees a valid graphics context and target size.
    unsafe {
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetTextRenderingHint(g, TextRenderingHintAntiAlias);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
        GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
        GdipSetCompositingQuality(g, CompositingQualityHighQuality);
        GdipSetCompositingMode(g, CompositingModeSourceOver);
        GdipSetPageUnit(g, UnitPixel);

        GdipGraphicsClear(g, opaque(theme.base));
        draw_aura(g, f, theme, scale);
        draw_lockup(g, theme, scale);

        let mut heading_px = 31.0f32;
        while heading_px > 22.0 {
            let w = measure_width(f, g, &scene.heading, Kind::Heading, scene.script, heading_px, scale);
            if w <= OPTIONS_HEADING[2] {
                break;
            }
            heading_px -= 1.0;
        }
        draw_line(
            f,
            g,
            &scene.heading,
            Kind::Heading,
            scene.script,
            heading_px,
            theme.ink,
            1.0,
            OPTIONS_HEADING,
            HAlign::Left,
            StringTrimmingEllipsisCharacter,
            scale,
        );
        draw_wrapped(f, g, &scene.hint, Kind::Sans, scene.script, 13.5, theme.muted, 1.0, OPTIONS_HINT, HAlign::Left, scale);

        let card = [OPTIONS_PANEL[0] * scale, OPTIONS_PANEL[1] * scale, OPTIONS_PANEL[2] * scale, OPTIONS_PANEL[3] * scale];
        fill_round_rect(g, card[0], card[1], card[2], card[3], 28.0 * scale, theme.card, 1.0);
        stroke_round_rect(g, card[0], card[1], card[2], card[3], 28.0 * scale, theme.ink, 0.10, 1.0 * scale);

        // Heading row inside the panel: section label and derived state.
        draw_line(
            f,
            g,
            &scene.presets_label,
            Kind::SansBold,
            scene.script,
            11.5,
            theme.muted,
            1.0,
            [OPTIONS_INNER_LEFT, 214.0, 320.0, 18.0],
            HAlign::Left,
            StringTrimmingEllipsisCharacter,
            scale,
        );
        draw_line(
            f,
            g,
            &scene.derived,
            Kind::Sans,
            scene.script,
            11.5,
            theme.brass,
            1.0,
            [360.0, 214.0, OPTIONS_INNER_RIGHT - 360.0, 18.0],
            HAlign::Right,
            StringTrimmingEllipsisCharacter,
            scale,
        );

        let lay = options_layout(f, g, scene, scale);
        for (i, tile) in scene.presets.iter().enumerate() {
            let Some(rect) = lay.tiles.get(i) else { continue };
            let selected = scene.selected == Some(i);
            let hot = scene.hover == OptionsPart::Preset(i);
            let focused = scene.focus == OptionsPart::Preset(i);
            let x = rect[0] * scale;
            let y = rect[1] * scale;
            let w = rect[2] * scale;
            let h = rect[3] * scale;
            let r = 12.0 * scale;
            fill_round_rect(g, x, y, w, h, r, if selected { theme.raised } else { theme.field }, if selected { 1.0 } else { 0.85 });
            if selected {
                fill_round_gradient_alpha(g, x, y, w, h, r, theme.accent, 0.22, theme.accent, 0.10, true);
                stroke_round_rect(g, x, y, w, h, r, theme.accent_line, 1.0, 2.0 * scale);
            } else {
                stroke_round_rect(g, x, y, w, h, r, if hot { theme.accent_hover } else { theme.muted }, if hot { 0.95 } else { 0.55 }, 1.2 * scale);
            }
            if focused {
                let off = 3.0 * scale;
                stroke_round_rect(g, x - off, y - off, w + off * 2.0, h + off * 2.0, r + off, theme.accent_line, 1.0, 2.0 * scale);
            }
            draw_line(
                f,
                g,
                &tile.name,
                Kind::SansBold,
                scene.script,
                14.5,
                theme.ink,
                1.0,
                [rect[0] + 12.0, rect[1] + 7.0, rect[2] - 24.0, 21.0],
                HAlign::Left,
                StringTrimmingEllipsisCharacter,
                scale,
            );
            draw_wrapped(
                f,
                g,
                &tile.line,
                Kind::Sans,
                scene.script,
                10.2,
                if selected { theme.ink } else { theme.muted },
                if selected { 0.92 } else { 1.0 },
                [rect[0] + 12.0, rect[1] + 27.0, rect[2] - 24.0, 40.0],
                HAlign::Left,
                scale,
            );
        }

        draw_options_check(
            g,
            f,
            theme,
            scene,
            lay.raw_box,
            lay.raw_row,
            &scene.raw,
            &scene.raw_line,
            scene.raw_checked,
            scene.raw_enabled,
            scene.hover == OptionsPart::Raw,
            scene.focus == OptionsPart::Raw,
            scale,
        );
        if let Some(note) = scene.raw_note.as_deref() {
            draw_line(
                f,
                g,
                note,
                Kind::Sans,
                scene.script,
                11.0,
                theme.amber,
                1.0,
                [560.0, 316.0, OPTIONS_INNER_RIGHT - 560.0, 18.0],
                HAlign::Right,
                StringTrimmingEllipsisCharacter,
                scale,
            );
        }
        draw_options_check(
            g,
            f,
            theme,
            scene,
            lay.shortcut_box,
            lay.shortcut_row,
            &scene.shortcut,
            &scene.shortcut_line,
            scene.shortcut_checked,
            true,
            scene.hover == OptionsPart::Shortcut,
            scene.focus == OptionsPart::Shortcut,
            scale,
        );
        if !scene.unsupported.is_empty() {
            draw_wrapped(
                f,
                g,
                &scene.unsupported,
                Kind::Sans,
                scene.script,
                10.5,
                theme.faint,
                1.0,
                [OPTIONS_INNER_LEFT, OPTIONS_UNSUPPORTED_TOP, OPTIONS_INNER_RIGHT - OPTIONS_INNER_LEFT, 32.0],
                HAlign::Left,
                scale,
            );
        }
        if !scene.play_line.is_empty() {
            draw_wrapped(
                f,
                g,
                &scene.play_line,
                Kind::Sans,
                scene.script,
                11.5,
                theme.muted,
                1.0,
                [OPTIONS_INNER_LEFT, OPTIONS_BUTTON_TOP + 2.0, (lay.play[0] - OPTIONS_INNER_LEFT - 14.0).max(80.0), 38.0],
                HAlign::Left,
                scale,
            );
        }
        draw_options_button(
            g,
            f,
            theme,
            scene,
            lay.play,
            &scene.play,
            true,
            scene.hover == OptionsPart::Play,
            scene.focus == OptionsPart::Play,
            scale,
        );
        draw_options_button(
            g,
            f,
            theme,
            scene,
            lay.quit,
            &scene.quit,
            false,
            scene.hover == OptionsPart::Quit,
            scene.focus == OptionsPart::Quit,
            scale,
        );
    }
}

/// Render the first-run options screen to a GDI+ bitmap (offline preview harness).
///
/// # Safety
/// Returned bitmap is owned by the caller and must be disposed with `GdipDisposeImage`.
#[cfg(test)]
pub unsafe fn dispose_bitmap(bitmap: *mut GpBitmap) {
    // SAFETY: caller hands over a live GDI+ bitmap once.
    unsafe { GdipDisposeImage(bitmap as *mut GpImage) };
}

#[cfg(test)]
pub unsafe fn render_options_bitmap(scale: f32, scene: &OptionsScene, theme: &Theme) -> Option<*mut GpBitmap> {
    // GDI+ must be started before a GDI+ bitmap is allocated (the fonts initialiser starts it).
    let _ = fonts();
    let w = (WIDTH * scale).round() as i32;
    let h = (HEIGHT * scale).round() as i32;
    let mut bitmap: *mut GpBitmap = std::ptr::null_mut();
    // SAFETY: GDI+ bitmap allocation; null scan0 lets GDI+ own the pixels.
    if unsafe { GdipCreateBitmapFromScan0(w, h, 0, PIXEL_FORMAT_32BPP_ARGB, std::ptr::null(), &mut bitmap) } != Ok || bitmap.is_null() {
        return None;
    }
    let mut graphics: *mut GpGraphics = std::ptr::null_mut();
    if unsafe { GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut graphics) } != Ok || graphics.is_null() {
        unsafe { GdipDisposeImage(bitmap as *mut GpImage) };
        return None;
    }
    unsafe { draw_options(graphics, scale, scene, theme) };
    unsafe { GdipDeleteGraphics(graphics) };
    Some(bitmap)
}

// ---------------------------------------------------------------------------
// Queued save request / launch status screen (same window and tokens)
// ---------------------------------------------------------------------------

/// The controls of the queued save request screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PendingPart {
    #[default]
    None,
    Primary,
    Secondary,
    Quit,
}

/// Tone of the pending/outcome status line.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PendingTone {
    #[default]
    Neutral,
    Success,
    Warning,
}

/// Everything the queued save request screen draws for one frame.
#[derive(Clone, Debug, Default)]
pub struct PendingScene {
    pub heading: String,
    pub hint: String,
    pub status: String,
    pub tone: PendingTone,
    pub lines: Vec<String>,
    pub note: String,
    pub primary: Option<String>,
    pub secondary: Option<String>,
    pub quit: Option<String>,
    pub hover: PendingPart,
    pub focus: PendingPart,
    pub log: String,
    pub script: Script,
}

pub const PENDING_PANEL: [f32; 4] = [32.0, 216.0, 896.0, 294.0];
const PENDING_HEADING: [f32; 4] = [44.0, 130.0, 872.0, 46.0];
const PENDING_HINT: [f32; 4] = [64.0, 178.0, 832.0, 36.0];
const PENDING_INNER_RIGHT: f32 = 896.0;
const PENDING_STATUS: [f32; 4] = [64.0, 234.0, 832.0, 24.0];
const PENDING_LINES: [f32; 4] = [64.0, 264.0, 832.0, 120.0];
const PENDING_NOTE: [f32; 4] = [64.0, 388.0, 832.0, 42.0];
const PENDING_BUTTON_TOP: f32 = 442.0;
const PENDING_BUTTON_HEIGHT: f32 = 44.0;
const PENDING_LOG: [f32; 4] = [64.0, 513.0, 832.0, 16.0];

struct PendingLayout {
    primary: Option<[f32; 4]>,
    secondary: Option<[f32; 4]>,
    quit: Option<[f32; 4]>,
}

fn pending_layout(f: &Fonts, g: *mut GpGraphics, scene: &PendingScene, scale: f32) -> PendingLayout {
    let mut right = PENDING_INNER_RIGHT;
    let place = |label: &Option<String>, min_width: f32, right: &mut f32| -> Option<[f32; 4]> {
        let label = label.as_deref()?;
        let w = (unsafe { measure_width(f, g, label, Kind::SansBold, scene.script, 15.0, scale) } + 48.0).max(min_width);
        let rect = [*right - w, PENDING_BUTTON_TOP, w, PENDING_BUTTON_HEIGHT];
        *right -= w + 12.0;
        Some(rect)
    };
    let quit = place(&scene.quit, 96.0, &mut right);
    let secondary = place(&scene.secondary, 96.0, &mut right);
    let primary = place(&scene.primary, 136.0, &mut right);
    PendingLayout { primary, secondary, quit }
}

/// Hit-test logical client coordinates (0..960, 0..540) on the queued save request screen.
pub fn pending_hit_test(scene: &PendingScene, x: f32, y: f32) -> PendingPart {
    let Some(f) = fonts() else { return PendingPart::None };
    unsafe {
        use windows_sys::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
        let hdc = GetDC(std::ptr::null_mut());
        let mut g: *mut GpGraphics = std::ptr::null_mut();
        if hdc.is_null() || GdipCreateFromHDC(hdc, &mut g) != Ok || g.is_null() {
            if !hdc.is_null() {
                ReleaseDC(std::ptr::null_mut(), hdc);
            }
            return PendingPart::None;
        }
        let lay = pending_layout(f, g, scene, 1.0);
        GdipDeleteGraphics(g);
        ReleaseDC(std::ptr::null_mut(), hdc);
        let inside = |r: [f32; 4]| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3];
        if lay.primary.is_some_and(inside) {
            PendingPart::Primary
        } else if lay.secondary.is_some_and(inside) {
            PendingPart::Secondary
        } else if lay.quit.is_some_and(inside) {
            PendingPart::Quit
        } else {
            PendingPart::None
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_pending_button(
    g: *mut GpGraphics,
    f: &Fonts,
    theme: &Theme,
    script: Script,
    rect: [f32; 4],
    label: &str,
    primary: bool,
    hover: bool,
    focused: bool,
    scale: f32,
) {
    let x = rect[0] * scale;
    let y = rect[1] * scale;
    let w = rect[2] * scale;
    let h = rect[3] * scale;
    let r = BUTTON_RADIUS * scale;
    // SAFETY: live graphics; helpers own their GDI+ objects.
    unsafe {
        if primary {
            let (top, bottom) = if hover && theme.dark { (theme.brass, theme.accent_hover) } else { (theme.accent_hover, theme.accent) };
            fill_round_gradient(g, x, y, w, h, r, top, bottom, true);
            if !theme.dark {
                stroke_round_rect(g, x, y, w, h, r, theme.accent_line, 1.0, 1.0 * scale);
            }
            draw_line(f, g, label, Kind::SansBold, script, 15.0, theme.accent_ink, 1.0, rect, HAlign::Center, StringTrimmingEllipsisCharacter, scale);
        } else {
            fill_round_rect(g, x, y, w, h, r, theme.raised, if hover { 1.0 } else { 0.55 });
            let border = if hover { theme.accent_hover } else { theme.muted };
            stroke_round_rect(g, x, y, w, h, r, border, if hover { 0.9 } else { 0.45 }, 1.0 * scale);
            draw_line(f, g, label, Kind::SansBold, script, 15.0, theme.ink, 0.95, rect, HAlign::Center, StringTrimmingEllipsisCharacter, scale);
        }
        if focused {
            let off = 3.0 * scale;
            stroke_round_rect(g, x - off, y - off, w + off * 2.0, h + off * 2.0, r + off, theme.accent_line, 1.0, 2.0 * scale);
        }
    }
}

/// Draw the queued save request / launch status screen into `g` at `scale`.
///
/// # Safety
/// `g` must be a valid GDI+ graphics context for a surface at least `ceil(960*scale)` x
/// `ceil(540*scale)` pixels, used on one thread.
pub unsafe fn draw_pending(g: *mut GpGraphics, scale: f32, scene: &PendingScene, theme: &Theme) {
    if g.is_null() || !scale.is_finite() || scale <= 0.0 {
        return;
    }
    let Some(f) = fonts() else { return };
    // SAFETY: caller guarantees a valid graphics context and target size.
    unsafe {
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetTextRenderingHint(g, TextRenderingHintAntiAlias);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
        GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
        GdipSetCompositingQuality(g, CompositingQualityHighQuality);
        GdipSetCompositingMode(g, CompositingModeSourceOver);
        GdipSetPageUnit(g, UnitPixel);

        GdipGraphicsClear(g, opaque(theme.base));
        draw_aura(g, f, theme, scale);
        draw_lockup(g, theme, scale);

        let mut heading_px = 31.0f32;
        while heading_px > 22.0 {
            let w = measure_width(f, g, &scene.heading, Kind::Heading, scene.script, heading_px, scale);
            if w <= PENDING_HEADING[2] {
                break;
            }
            heading_px -= 1.0;
        }
        draw_line(
            f,
            g,
            &scene.heading,
            Kind::Heading,
            scene.script,
            heading_px,
            theme.ink,
            1.0,
            PENDING_HEADING,
            HAlign::Left,
            StringTrimmingEllipsisCharacter,
            scale,
        );
        draw_wrapped(f, g, &scene.hint, Kind::Sans, scene.script, 13.5, theme.muted, 1.0, PENDING_HINT, HAlign::Left, scale);

        let card = [PENDING_PANEL[0] * scale, PENDING_PANEL[1] * scale, PENDING_PANEL[2] * scale, PENDING_PANEL[3] * scale];
        fill_round_rect(g, card[0], card[1], card[2], card[3], 28.0 * scale, theme.card, 1.0);
        stroke_round_rect(g, card[0], card[1], card[2], card[3], 28.0 * scale, theme.ink, 0.10, 1.0 * scale);

        let tone_colour = match scene.tone {
            PendingTone::Neutral => theme.brass,
            PendingTone::Success => theme.teal,
            PendingTone::Warning => theme.amber,
        };
        draw_line(
            f,
            g,
            &scene.status,
            Kind::SansBold,
            scene.script,
            15.5,
            tone_colour,
            1.0,
            PENDING_STATUS,
            HAlign::Left,
            StringTrimmingEllipsisCharacter,
            scale,
        );
        let body = scene.lines.join("\n");
        draw_wrapped(f, g, &body, Kind::Sans, scene.script, 12.5, theme.ink, 0.95, PENDING_LINES, HAlign::Left, scale);
        if !scene.note.is_empty() {
            draw_wrapped(f, g, &scene.note, Kind::Sans, scene.script, 11.5, theme.muted, 1.0, PENDING_NOTE, HAlign::Left, scale);
        }

        let lay = pending_layout(f, g, scene, scale);
        if let (Some(rect), Some(label)) = (lay.primary, scene.primary.as_deref()) {
            draw_pending_button(g, f, theme, scene.script, rect, label, true, scene.hover == PendingPart::Primary, scene.focus == PendingPart::Primary, scale);
        }
        if let (Some(rect), Some(label)) = (lay.secondary, scene.secondary.as_deref()) {
            draw_pending_button(g, f, theme, scene.script, rect, label, false, scene.hover == PendingPart::Secondary, scene.focus == PendingPart::Secondary, scale);
        }
        if let (Some(rect), Some(label)) = (lay.quit, scene.quit.as_deref()) {
            draw_pending_button(g, f, theme, scene.script, rect, label, false, scene.hover == PendingPart::Quit, scene.focus == PendingPart::Quit, scale);
        }
        draw_line(
            f,
            g,
            &scene.log,
            Kind::Log,
            scene.script,
            11.5,
            theme.faint,
            1.0,
            PENDING_LOG,
            HAlign::Left,
            StringTrimmingEllipsisPath,
            scale,
        );
    }
}

#[cfg(test)]
pub unsafe fn render_pending_bitmap(scale: f32, scene: &PendingScene, theme: &Theme) -> Option<*mut GpBitmap> {
    let _ = fonts();
    let w = (WIDTH * scale).round() as i32;
    let h = (HEIGHT * scale).round() as i32;
    let mut bitmap: *mut GpBitmap = std::ptr::null_mut();
    if unsafe { GdipCreateBitmapFromScan0(w, h, 0, PIXEL_FORMAT_32BPP_ARGB, std::ptr::null(), &mut bitmap) } != Ok || bitmap.is_null() {
        return None;
    }
    let mut graphics: *mut GpGraphics = std::ptr::null_mut();
    if unsafe { GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut graphics) } != Ok || graphics.is_null() {
        unsafe { GdipDisposeImage(bitmap as *mut GpImage) };
        return None;
    }
    unsafe { draw_pending(graphics, scale, scene, theme) };
    unsafe { GdipDeleteGraphics(graphics) };
    Some(bitmap)
}
