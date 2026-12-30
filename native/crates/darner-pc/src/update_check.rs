//! Updates are off in Indica Native (N2). There is no startup update check,
//! no thread, no HTTP request and no update notice. The module is not
//! compiled (`lib.rs` no longer declares it).

/// Self-check for static guards: updates are permanently disabled for N2.
#[allow(dead_code)]
pub(crate) fn disabled() -> bool {
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn updates_are_off() {
        assert!(super::disabled());
    }
}
