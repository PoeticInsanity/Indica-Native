//! `Indica.exe` started with nothing after its name (a double click or
//! Steam): the game. The title's `game_scarlett_master.exe` is looked for
//! beside the program (else in `DARNER_GAME_DIR`), and the start is
//! `indica run <it> --execute`: the console model the F1 menu chose, the DLSS
//! files in `dlss\`, as `run` takes them anyway. No launcher file is needed.
//!
//! A GUI-subsystem launch has no console: failures are written to
//! `<root>\logs\start-error.log`, shown in an actionable message box titled
//! `Indica Native`, and never wait on stdin. An intentional terminal launch
//! attaches to the parent's console (never allocating a new one) and prints
//! the same diagnostics there.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use darner_core::i18n::{format as tr_format, text as tr};

/// The title's executable.
const GAME: &str = "game_scarlett_master.exe";

/// The command line a bare start runs: `run <game> --execute`, or the text that says where
/// the game was looked for.
pub(crate) fn play_args(program: &OsString) -> Result<Vec<OsString>, String> {
    darner_core::i18n::initialize(None);
    let (beside, named) = places();
    match find_game(beside.as_deref(), named.as_deref()) {
        Some(game) => Ok(vec![program.clone(), "run".into(), game.into_os_string(), "--execute".into()]),
        None => {
            let folder = beside.map_or_else(String::new, |b| b.display().to_string());
            Err(tr_format("start.no_game", &[&GAME, &folder]))
        }
    }
}

/// The program's own folder, and the one `DARNER_GAME_DIR` names.
fn places() -> (Option<PathBuf>, Option<PathBuf>) {
    let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    (beside, std::env::var_os("DARNER_GAME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from))
}

/// The title's executable, where a bare start looks for it.
pub(crate) fn game() -> Option<PathBuf> {
    let (beside, named) = places();
    find_game(beside.as_deref(), named.as_deref())
}

/// The title's executable beside the program, else in the folder `DARNER_GAME_DIR` names.
fn find_game(beside: Option<&Path>, named: Option<&Path>) -> Option<PathBuf> {
    [beside, named].into_iter().flatten().map(|dir| dir.join(GAME)).find(|game| game.is_file())
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    pub const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    pub const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    pub const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    pub const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const OPEN_EXISTING: u32 = 3;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetConsoleWindow() -> *mut c_void;
        pub fn AttachConsole(process_id: u32) -> i32;
        pub fn GetStdHandle(std_handle: u32) -> *mut c_void;
        pub fn SetStdHandle(std_handle: u32, handle: *mut c_void) -> i32;
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *mut c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }

    fn usable(handle: *mut c_void) -> bool {
        !handle.is_null() && handle != INVALID_HANDLE_VALUE
    }

    fn open_console(name: &str, access: u32) -> *mut c_void {
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: a NUL-terminated name that lives through the call.
        unsafe { CreateFileW(wide.as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null_mut(), OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, std::ptr::null_mut()) }
    }

    /// After attaching to the parent's console: give stdout/stderr/stdin a
    /// console handle only where the process has none. Redirected handles are
    /// preserved untouched.
    pub fn fill_missing_standard_handles() {
        // SAFETY: plain handle queries and replacements for inherited handles.
        unsafe {
            if !usable(GetStdHandle(STD_OUTPUT_HANDLE)) {
                let h = open_console("CONOUT$", GENERIC_READ | GENERIC_WRITE);
                if usable(h) {
                    SetStdHandle(STD_OUTPUT_HANDLE, h);
                }
            }
            if !usable(GetStdHandle(STD_ERROR_HANDLE)) {
                let h = open_console("CONOUT$", GENERIC_READ | GENERIC_WRITE);
                if usable(h) {
                    SetStdHandle(STD_ERROR_HANDLE, h);
                }
            }
            if !usable(GetStdHandle(STD_INPUT_HANDLE)) {
                let h = open_console("CONIN$", GENERIC_READ | GENERIC_WRITE);
                if usable(h) {
                    SetStdHandle(STD_INPUT_HANDLE, h);
                }
            }
        }
    }
}

/// At startup of a non-helper process: if the process already has a console
/// keep it; else attach to the parent's console only when one exists.
/// Never calls `AllocConsole`.
pub(crate) fn prepare_console() {
    #[cfg(windows)]
    {
        // SAFETY: plain startup console queries; no threads yet.
        unsafe {
            if !win::GetConsoleWindow().is_null() {
                return;
            }
            if win::AttachConsole(win::ATTACH_PARENT_PROCESS) != 0 {
                win::fill_missing_standard_handles();
            }
        }
    }
}

/// Whether this process has a console window (after [`prepare_console`]).
pub(crate) fn has_console() -> bool {
    #[cfg(windows)]
    {
        // SAFETY: plain query.
        unsafe { !win::GetConsoleWindow().is_null() }
    }
    #[cfg(not(windows))]
    {
        use std::io::IsTerminal;
        std::io::stdout().is_terminal() || std::io::stderr().is_terminal()
    }
}

/// Whether this process is alone in its console: started by a double click,
/// not from a shell, which keeps its window. (Used by tests and legacy
/// diagnostics; production GUI launches have no console at all.)
pub(crate) fn console_is_ours() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::GetConsoleProcessList;
        let mut ids = [0u32; 4];
        // SAFETY: the list has the room it says.
        let count = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
        count == 1
    }
    #[cfg(not(windows))]
    false
}

fn write_diagnostic(text: &str) {
    let Ok(roots) = darner_core::paths::Roots::resolve() else { return };
    let logs = roots.logs_dir();
    if std::fs::create_dir_all(&logs).is_err() {
        return;
    }
    let path = logs.join("start-error.log");
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(file, "[{stamp}] {text}");
    }
}

fn show_dialog(caption: &str, text: &str) {
    #[cfg(windows)]
    {
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (text, caption) = (wide(text), wide(caption));
        const MB_OK: u32 = 0;
        const MB_ICONERROR: u32 = 0x10;
        const MB_SETFOREGROUND: u32 = 0x10000;
        const MB_TOPMOST: u32 = 0x40000;
        // SAFETY: both strings end with NUL and live through the call.
        unsafe {
            win::MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST);
        }
    }
    #[cfg(not(windows))]
    let _ = (caption, text);
}

/// Reports an actionable startup error: file diagnostic always; terminal
/// output when intentionally attached; otherwise a Windows dialog titled
/// Indica Native. Never waits on stdin and never allocates a console.
pub(crate) fn say_error(text: &str) {
    write_diagnostic(text);
    if has_console() {
        eprintln!("{text}");
    } else {
        show_dialog("Indica Native", text);
    }
}

/// Backwards-compatible name used by `main` and tests. Normal desktop/Steam
/// launches show a dialog instead of holding a console open.
pub(crate) fn say_and_hold(text: &str) {
    say_error(text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_game_is_found_beside_the_program_first_then_in_the_named_folder() {
        let root = std::env::temp_dir().join(format!("darner-bare-start-{}", std::process::id()));
        let (beside, named) = (root.join("beside"), root.join("named"));
        std::fs::create_dir_all(&beside).unwrap();
        std::fs::create_dir_all(&named).unwrap();
        assert_eq!(find_game(Some(&beside), Some(&named)), None);
        std::fs::write(named.join(GAME), b"").unwrap();
        assert_eq!(find_game(Some(&beside), Some(&named)), Some(named.join(GAME)));
        std::fs::write(beside.join(GAME), b"").unwrap();
        assert_eq!(find_game(Some(&beside), Some(&named)), Some(beside.join(GAME)));
        assert_eq!(find_game(None, None), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
