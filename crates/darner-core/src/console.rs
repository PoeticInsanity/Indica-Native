//! Console policy for direct launch (`Indica.exe`) and intentional terminal use.
//!
//! Production `Indica.exe` is a Windows GUI-subsystem program: double-clicking
//! it or starting it from Steam must show no console and no transient helper
//! window. When started deliberately from an existing terminal it attaches to
//! the parent's console (never allocating a new one) and preserves redirected
//! handles. With no terminal and no console, failures are shown with an
//! actionable dialog and written to file diagnostics.
//!
//! The decisions are pure functions so they can be tested offline; the
//! Windows attach/dialog calls live in the binaries.

use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};

static WAS_CONSOLE: AtomicBool = AtomicBool::new(false);

/// The output was a console window before it was sent through the play log's
/// pipe.
pub fn output_was_console() {
    WAS_CONSOLE.store(true, Ordering::Relaxed);
}

/// Whether the play log saw a console before replacing stdout/stderr.
pub fn was_console() -> bool {
    WAS_CONSOLE.load(Ordering::Relaxed)
}

/// Whether a question can be asked and answered: a console on both ends (the
/// output's, if the play log took it, as it was before). A launcher that reads
/// the output line by line would show a question without its line's end only
/// later, and the start would wait unseen for an answer.
pub fn can_ask() -> bool {
    can_ask_with(std::io::stdin().is_terminal(), std::io::stdout().is_terminal(), WAS_CONSOLE.load(Ordering::Relaxed))
}

/// Pure decision behind [`can_ask`]: intentional console stdin and stdout (or
/// the play log's recorded console) only.
pub fn can_ask_with(stdin_terminal: bool, stdout_terminal: bool, output_was_console: bool) -> bool {
    stdin_terminal && (stdout_terminal || output_was_console)
}

/// What a GUI-subsystem process should do about a console at startup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachAction {
    /// Already has a console (test harness or a console-subsystem build).
    KeepCurrent,
    /// Started from an existing terminal: attach to that parent's console.
    AttachParent,
    /// Desktop/Steam launch with no parent console: never allocate one.
    None,
}

/// The startup console plan and which inherited/redirected handles stay as
/// they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsolePlan {
    pub action: AttachAction,
    /// Keep an existing stdout handle (redirected to a file, pipe or terminal).
    pub keep_stdout: bool,
    /// Keep an existing stderr handle.
    pub keep_stderr: bool,
    /// Keep an existing stdin handle.
    pub keep_stdin: bool,
}

/// Decides whether to attach to the parent's console. NEVER allocates a new
/// console; an already-present console is kept; redirected handles are never
/// replaced.
pub fn plan_console(already_has_console: bool, parent_has_console: bool, stdout_present: bool, stderr_present: bool, stdin_present: bool) -> ConsolePlan {
    if already_has_console {
        return ConsolePlan {
            action: AttachAction::KeepCurrent,
            keep_stdout: stdout_present,
            keep_stderr: stderr_present,
            keep_stdin: stdin_present,
        };
    }
    let action = if parent_has_console { AttachAction::AttachParent } else { AttachAction::None };
    ConsolePlan { action, keep_stdout: stdout_present, keep_stderr: stderr_present, keep_stdin: stdin_present }
}

/// How an actionable error is presented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorUi {
    /// No console: show a Windows message box titled Indica Native, alongside
    /// the file/log diagnostic.
    ShowDialog,
    /// Intentional terminal attached: print to stderr and exit.
    Print,
    /// Process owns its console (test harness / old console build): print and
    /// wait for Enter before the window closes.
    PrintAndMaybeHold,
}

/// Chooses the error presentation. Desktop/Steam GUI launches never wait on
/// stdin and never allocate a console; they show a dialog.
pub fn error_presentation(has_console: bool, own_console: bool) -> ErrorUi {
    if !has_console {
        ErrorUi::ShowDialog
    } else if own_console {
        ErrorUi::PrintAndMaybeHold
    } else {
        ErrorUi::Print
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_launch_attaches_no_console_and_never_allocates_one() {
        let plan = plan_console(false, false, false, false, false);
        assert_eq!(plan.action, AttachAction::None);
        assert!(!plan.keep_stdout && !plan.keep_stderr && !plan.keep_stdin);
        assert_eq!(error_presentation(false, false), ErrorUi::ShowDialog);
    }

    #[test]
    fn intentional_terminal_attaches_to_the_existing_parent_console() {
        let plan = plan_console(false, true, false, false, false);
        assert_eq!(plan.action, AttachAction::AttachParent);
        assert_eq!(error_presentation(true, false), ErrorUi::Print);
    }

    #[test]
    fn an_existing_console_is_kept_for_the_test_harness() {
        let plan = plan_console(true, true, true, true, true);
        assert_eq!(plan.action, AttachAction::KeepCurrent);
        assert!(plan.keep_stdout && plan.keep_stderr && plan.keep_stdin);
        assert_eq!(error_presentation(true, true), ErrorUi::PrintAndMaybeHold);
    }

    #[test]
    fn redirected_handles_are_preserved() {
        for plan in [
            plan_console(false, true, true, true, false),
            plan_console(false, false, true, true, false),
            plan_console(true, false, true, true, false),
        ] {
            assert!(plan.keep_stdout && plan.keep_stderr);
        }
        let only_out = plan_console(false, false, true, false, false);
        assert!(only_out.keep_stdout && !only_out.keep_stderr);
    }

    #[test]
    fn questions_need_an_intentional_terminal_console() {
        assert!(can_ask_with(true, true, false));
        assert!(can_ask_with(true, false, true), "play log recorded a console");
        assert!(!can_ask_with(false, true, true));
        assert!(!can_ask_with(true, false, false), "stdout redirected to a launcher");
    }
}
