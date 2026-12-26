//! The interface on a picture that is wider than 16:9.
//!
//! The engine can draw its interface into a picture as wide as the output ([`super::budget`] makes the room, the settings ask for it). Two things of it still
//! go by 16:9:
//!
//! - It lays the interface into the middle 16:9 of its picture, and what stands beside something in the world ends up too close to the middle: at 32:9
//!   at half the distance it should have. (It works out such places for the whole picture.) Now all of its picture is the interface's.
//! - Its full-screen films, the pictures of the loading screen among them, are made for 16:9 and fill what they are given: on a wide picture they are
//!   enlarged until their top and bottom are gone. Now they are shown whole in the middle, and nothing of them beside it.
//!
//! Both were found by the makers of VI-Ultrawide, and brought to this program by LooN.
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Acquire;

use darner_game::hooks::Function;

/// Where the engine passes over the narrowing if the interface's picture is no wider than 16:9: `jbe`, and where it goes stays.
const NARROWS: usize = 0x032B_E289;

/// Lays a film out in the place it was given.
const LAYS_OUT: Function = Function {
    rva: 0x013C_C090,
    entry: &[
        0x56, 0x57, 0x55, 0x53, // push rsi, rdi, rbp, rbx
        0x48, 0x81, 0xEC, 0xC8, 0, 0, 0, // sub rsp, 0C8h
    ],
    rip_relative: &[],
};
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// A film's place in the picture and the part of it that is drawn at all, each left, top, width and height; whether that part counts; and how the film
/// is fitted into its place.
const PLACE: usize = 0xB0;
const PART: usize = 0xC0;
const FLAGS: usize = 0xD0;
const FIT: usize = 0xF0;
/// Of the flags: only [`PART`] is drawn.
const IN_PART: u32 = 4;
/// Of the ways to fit: all of the film is seen; all of the place is filled.
const WHOLE: u32 = 1;
const FILLS: u32 = 3;

/// # Safety
/// The program of this build is mapped at `base` and nothing of it runs yet; the interface's picture is as wide as the output's.
pub(crate) unsafe fn install(base: usize) -> Result<(), String> {
    // SAFETY: by contract; the bytes are compared. The hook takes what the function takes, a film.
    unsafe {
        super::change(base, NARROWS, &[0x76, 0x2C], &[0xEB, 0x2C], "the interface's part of a wide picture")?;
        super::before(base, &LAYS_OUT, lays_out as *const () as usize, &ORIGINAL, "the films of a wide picture")?;
    }
    tracing::info!("the engine: its interface has all of the wide picture");
    Ok(())
}

/// Before [`LAYS_OUT`].
extern "system" fn lays_out(film: *mut u8) {
    // SAFETY: the engine's own film, which it is about to lay out on this thread, with its fields where the function itself has them; the original is
    // there before anything of the engine's runs.
    unsafe {
        let original: extern "system" fn(*mut u8) = std::mem::transmute(ORIGINAL.load(Acquire));
        fit(film, |film| original(film));
    }
}

/// `lay` is told to show a film whole that would fill a place wider than 16:9.
///
/// # Safety
/// `film` has the fields above, and nobody else writes them now.
unsafe fn fit(film: *mut u8, lay: impl Fn(*mut u8)) {
    // SAFETY: by contract.
    unsafe {
        let (how, flags) = (film.add(FIT).cast::<u32>(), film.add(FLAGS).cast::<u32>());
        let middle = if how.read() == FILLS { middle(film.add(PLACE).cast::<[i32; 4]>().read()) } else { None };
        let Some(middle) = middle else { return lay(film) };
        film.add(PART).cast::<[i32; 4]>().write(middle);
        flags.write(flags.read() | IN_PART);
        how.write(WHOLE);
        lay(film);
        how.write(FILLS);
    }
}

/// The 16:9 in the middle of a place, if that is wider. (1366x768 and its like are 16:9 but for a pixel.)
fn middle([left, top, width, height]: [i32; 4]) -> Option<[i32; 4]> {
    let narrow = i32::try_from(i64::from(height) * 16 / 9).ok()?;
    (height > 0 && i64::from(narrow) * 101 < i64::from(width) * 100).then(|| [left + (width - narrow) / 2, top, narrow, height])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_that_fills_a_wide_place_is_shown_whole_in_its_middle() {
        assert_eq!(middle([0, 0, 7680, 2160]), Some([1920, 0, 3840, 2160]));
        assert_eq!(middle([100, 20, 5160, 2160]), Some([760, 20, 3840, 2160]));
        for not in [[0, 0, 3840, 2160], [0, 0, 1366, 768], [0, 0, 2560, 1600], [0, 0, 0, 0], [0, 0, 1920, -1], [0, 0, i32::MAX, i32::MAX]] {
            assert_eq!(middle(not), None, "{not:?}");
        }
        // (place, how it is fitted) to (the part, the flags, how it is fitted while it is laid out)
        for (place, how, part, flags, during) in [
            ([0, 0, 7680, 2160], FILLS, [1920, 0, 3840, 2160], 9 | IN_PART, WHOLE),
            ([0, 0, 3840, 2160], FILLS, [0; 4], 9, FILLS),
            ([0, 0, 7680, 2160], 0, [0; 4], 9, 0),
            ([0, 0, 7680, 2160], 2, [0; 4], 9, 2),
        ] {
            let mut film = [0u32; 64];
            film[PLACE / 4..PLACE / 4 + 4].copy_from_slice(&place.map(|v: i32| v as u32));
            (film[FLAGS / 4], film[FIT / 4]) = (9, how);
            let before = film;
            let seen = std::cell::Cell::new(None);
            // SAFETY: a film of the test's own, large enough for every field.
            unsafe { fit(film.as_mut_ptr().cast(), |f| seen.set(Some(f.add(FIT).cast::<u32>().read()))) };
            assert_eq!(seen.get(), Some(during));
            assert_eq!(film[PART / 4..PART / 4 + 4], part.map(|v: i32| v as u32));
            assert_eq!((film[FLAGS / 4], film[FIT / 4]), (flags, how));
            for i in (0..film.len()).filter(|i| !(PART / 4..=FLAGS / 4).contains(i)) {
                assert_eq!(film[i], before[i], "{i}");
            }
        }
    }
}
