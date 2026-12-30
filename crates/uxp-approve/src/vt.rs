//! Switches to the approval terminal and keeps the kernel from leaving it.
//!
//! `logind` lets any program in the user's login session switch terminals. Every way of doing it
//! ends in the kernel, so locking there covers them all. Runs as root around the screen's unit.

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

const VT_ACTIVATE: libc::c_ulong = 0x5606;
const VT_LOCKSWITCH: libc::c_ulong = 0x560B;
const VT_UNLOCKSWITCH: libc::c_ulong = 0x560C;
const PREVIOUS: &str = "/run/uxp-approve-previous-vt";
const ATTEMPTS: u32 = 200;

fn console(request: libc::c_ulong, arg: libc::c_ulong) -> io::Result<()> {
    let tty = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty0")?;
    // SAFETY: these requests take a number, not a pointer.
    match unsafe { libc::ioctl(tty.as_raw_fd(), request as _, arg) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn active() -> io::Result<u32> {
    let name = fs::read_to_string("/sys/class/tty/tty0/active")?;
    name.trim()
        .strip_prefix("tty")
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| io::Error::other("no active terminal"))
}

/// Shows terminal `target` and locks switching. A request that slips in before the lock is undone
/// by trying again. Fails if it cannot get there, and then no screen may open.
pub fn enter(target: u32) -> io::Result<()> {
    let before = active()?;
    if before != target {
        fs::write(PREVIOUS, before.to_string())?;
    }
    for _ in 0..ATTEMPTS {
        console(VT_ACTIVATE, target.into())?;
        let end = Instant::now() + Duration::from_millis(500);
        while active()? != target && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
        console(VT_LOCKSWITCH, 0)?;
        // A switch already under way finishes despite the lock.
        std::thread::sleep(Duration::from_millis(50));
        if active()? == target {
            return Ok(());
        }
        console(VT_UNLOCKSWITCH, 0)?;
    }
    Err(io::Error::other("could not reach the approval terminal"))
}

/// Unlocks switching and returns to where the user was. Waits until that is on the screen, because
/// the computer may go to sleep next.
pub fn leave() -> io::Result<()> {
    console(VT_UNLOCKSWITCH, 0)?;
    let previous: u32 = fs::read_to_string(PREVIOUS)
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(1);
    console(VT_ACTIVATE, previous.into())?;
    let end = Instant::now() + Duration::from_secs(2);
    while active()? != previous && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}
