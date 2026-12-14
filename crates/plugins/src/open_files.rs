//! How many files the app may have open at once. Plugins run in the app's process and share its
//! limit, and a bridged plugin's helper processes inherit it. The usual soft limit (1024 on Linux
//! and FreeBSD, 256 on macOS) is too low for a big sample library: past it a plugin's `open()`
//! fails, and a plugin that does not expect that can take the app down. [`raise`] lifts the soft
//! limit to the hard one as the app starts, before any plugin loads. Windows has no such limit.

use std::io;

/// Raises the soft open-files limit as far as the system allows. Returns the limit before and
/// after when it was raised, `None` when it already was as high as it can go or the system has
/// no such limit.
pub fn raise() -> io::Result<Option<(u64, u64)>> {
    #[cfg(unix)]
    {
        raise_with(sys::get, sys::cap(), sys::set)
    }
    #[cfg(not(unix))]
    {
        Ok(None)
    }
}

/// [`raise`] with how the limits are read and written handed in, and the most the system lets one
/// process open (`cap`, macOS, which refuses a soft limit above it). The limit after is read back:
/// a system may grant less than was asked (FreeBSD clamps to `kern.maxfilesperproc` and says
/// nothing). When that read fails the limit may or may not have changed, and the error says so.
#[cfg(any(unix, test))]
fn raise_with(get: impl Fn() -> io::Result<(u64, u64)>, cap: Option<u64>, set: impl FnOnce(u64, u64) -> io::Result<()>) -> io::Result<Option<(u64, u64)>> {
    let (soft, hard) = get()?;
    match target(soft, hard, cap) {
        Some(raised) => {
            set(raised, hard)?;
            let (applied, _) = get().map_err(|e| io::Error::new(e.kind(), format!("asked for {raised}, but the limit could not be read back: {e}")))?;
            Ok((applied > soft).then_some((soft, applied)))
        }
        None => Ok(None),
    }
}

/// The soft limit to ask for: the hard limit, no higher than `cap`. `None` when that is no higher
/// than the soft limit already is (a limit is never lowered).
#[cfg(any(unix, test))]
fn target(soft: u64, hard: u64, cap: Option<u64>) -> Option<u64> {
    let wanted = cap.map_or(hard, |cap| hard.min(cap));
    (wanted > soft).then_some(wanted)
}

#[cfg(unix)]
mod sys {
    use std::io;

    // `rlim_t` is unsigned on Linux and macOS and signed on FreeBSD; neither limit is negative.
    #[allow(clippy::unnecessary_cast, clippy::cast_sign_loss)]
    fn wide(value: libc::rlim_t) -> u64 {
        value as u64
    }

    #[allow(clippy::unnecessary_cast, clippy::cast_possible_wrap)]
    fn narrow(value: u64) -> libc::rlim_t {
        value as libc::rlim_t
    }

    pub fn get() -> io::Result<(u64, u64)> {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: `limit` is a valid `rlimit` the call writes into.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((wide(limit.rlim_cur), wide(limit.rlim_max)))
    }

    /// `soft` is never above `hard`, which came from [`get`], so both fit `rlim_t` again.
    pub fn set(soft: u64, hard: u64) -> io::Result<()> {
        let limit = libc::rlimit { rlim_cur: narrow(soft), rlim_max: narrow(hard) };
        // SAFETY: `limit` is a valid `rlimit` the call only reads.
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// macOS refuses a soft limit above the most files one process may open (and the hard limit
    /// is usually unlimited): `kern.maxfilesperproc`, or `OPEN_MAX` when that cannot be read.
    #[cfg(target_os = "macos")]
    pub fn cap() -> Option<u64> {
        const OPEN_MAX: u64 = 10240;
        let mut value: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        // SAFETY: the name is NUL-terminated, and `value` and `size` describe a buffer the call
        // writes at most `size` bytes into.
        let read = unsafe { libc::sysctlbyname(c"kern.maxfilesperproc".as_ptr(), (&raw mut value).cast(), &mut size, std::ptr::null_mut(), 0) };
        match u64::try_from(value) {
            Ok(most) if read == 0 && most > 0 => Some(most),
            _ => Some(OPEN_MAX),
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn cap() -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn soft_limit_goes_up_to_the_hard_limit() {
        assert_eq!(target(1024, 524_288, None), Some(524_288));
        assert_eq!(target(1024, u64::MAX, None), Some(u64::MAX));
    }

    #[test]
    fn the_cap_bounds_the_raise() {
        // macOS: 256 soft, unlimited hard, at most 61440 per process.
        assert_eq!(target(256, u64::MAX, Some(61_440)), Some(61_440));
        assert_eq!(target(256, 4096, Some(61_440)), Some(4096));
    }

    #[test]
    fn a_limit_is_never_lowered() {
        assert_eq!(target(4096, 4096, None), None);
        assert_eq!(target(65_536, u64::MAX, Some(10_240)), None);
        assert_eq!(target(10_240, u64::MAX, Some(10_240)), None);
    }

    #[test]
    fn raising_sets_the_new_soft_limit_and_keeps_the_hard_one() {
        let limits = Cell::new((1024, 4096));
        let asked = Cell::new(None);
        let raised = raise_with(
            || Ok(limits.get()),
            None,
            |soft, hard| {
                asked.set(Some((soft, hard)));
                limits.set((soft, hard));
                Ok(())
            },
        );
        assert_eq!(raised.ok(), Some(Some((1024, 4096))));
        assert_eq!(asked.get(), Some((4096, 4096)));
    }

    #[test]
    fn the_limit_the_system_applied_is_reported() {
        // FreeBSD: the request succeeds but both limits are clamped to kern.maxfilesperproc.
        let limits = Cell::new((1024, 1_000_000));
        let raised = raise_with(
            || Ok(limits.get()),
            None,
            |_, _| {
                limits.set((116_000, 116_000));
                Ok(())
            },
        );
        assert_eq!(raised.ok(), Some(Some((1024, 116_000))));
        // A system that accepts the request and changes nothing has not raised it.
        let unchanged = raise_with(|| Ok((1024, 4096)), None, |_, _| Ok(()));
        assert_eq!(unchanged.ok(), Some(None));
    }

    #[test]
    fn nothing_is_set_when_the_limit_is_already_high_enough() {
        let called = Cell::new(false);
        let raised = raise_with(
            || Ok((4096, 4096)),
            None,
            |_, _| {
                called.set(true);
                Ok(())
            },
        );
        assert_eq!(raised.ok(), Some(None));
        assert!(!called.get());
    }

    #[test]
    fn failures_are_reported_not_fatal() {
        let refused = raise_with(|| Ok((256, u64::MAX)), Some(10_240), |_, _| Err(io::Error::from(io::ErrorKind::InvalidInput)));
        assert!(refused.is_err());
        let unread = raise_with(|| Err(io::Error::from(io::ErrorKind::Other)), None, |_, _| Ok(()));
        assert!(unread.is_err());
        // The write went through but the read after it failed: no raise is claimed.
        let reads = Cell::new(0);
        let unconfirmed = raise_with(
            || {
                reads.set(reads.get() + 1);
                if reads.get() == 1 { Ok((1024, 1_000_000)) } else { Err(io::Error::from(io::ErrorKind::PermissionDenied)) }
            },
            None,
            |_, _| Ok(()),
        );
        let Err(e) = unconfirmed else { panic!("an unconfirmed raise was reported: {unconfirmed:?}") };
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("1000000"), "{e}");
    }

    /// Lowers the real soft limit and raises it again, in a child process of its own so that the
    /// other tests keep their limit.
    #[cfg(unix)]
    #[test]
    fn the_real_soft_limit_is_raised() {
        const CHILD: &str = "LOOPCRAFT_OPEN_FILES_CHILD";
        const LOW: u64 = 64;
        if std::env::var_os(CHILD).is_some() {
            let (_, hard) = sys::get().expect("read the limit");
            assert!(hard > LOW, "hard limit {hard} leaves no room to raise");
            sys::set(LOW, hard).expect("lower the soft limit");
            let raised = raise().expect("raise the limit");
            let (soft, after_hard) = sys::get().expect("read the limit again");
            assert_eq!(after_hard, hard, "the hard limit stays");
            assert!(soft > LOW, "soft limit still {soft}");
            assert_eq!(raised, Some((LOW, soft)));
            return;
        }
        let exe = std::env::current_exe().expect("test binary");
        let out = std::process::Command::new(exe)
            .args(["--exact", "open_files::tests::the_real_soft_limit_is_raised", "--test-threads=1"])
            .env(CHILD, "1")
            .output()
            .expect("run the child");
        let report = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        // The child must have run this very test, not filtered it out.
        assert!(out.status.success() && report.contains("1 passed"), "child failed: {report}");
    }
}
