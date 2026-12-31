//! Taps from a touchscreen (or a pen on it), read straight from `/dev/input/event*`.
//!
//! The Linux console hands programs nothing but keys, so the installer reads the device itself and
//! turns a contact into a position on the screen, from 0.0 to 1.0 in each direction.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const BTN_TOUCH: u16 = 0x14a;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
/// The surface is the screen itself, unlike a touchpad's.
const INPUT_PROP_DIRECT: usize = 1;

/// `struct input_event` on 64-bit Linux: 16 bytes of time, type, code, value.
const EVENT_LEN: usize = 24;
const RESCAN: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Contact {
    Down(f64, f64),
    Move(f64, f64),
    Up,
    /// The contact was lost, not lifted: nothing may come of it.
    Cancel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Axis {
    min: i32,
    max: i32,
}

impl Axis {
    fn scale(self, v: i32) -> f64 {
        let range = f64::from(self.max) - f64::from(self.min);
        ((f64::from(v) - f64::from(self.min)) / range).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Default)]
struct Slot {
    x: i32,
    y: i32,
    touching: bool,
}

/// Follows the first finger of one device; further fingers are ignored until it is lifted.
struct Decoder {
    multitouch: bool,
    x: Axis,
    y: Axis,
    slots: Vec<Slot>,
    slot: usize,
    /// The slot being followed, and where it was last reported.
    followed: Option<(usize, i32, i32)>,
    /// After lost events, wait until nothing touches the screen.
    ignore_until_clear: bool,
    dropped: bool,
}

impl Decoder {
    fn new(multitouch: bool, slots: usize, x: Axis, y: Axis) -> Self {
        Self {
            multitouch,
            x,
            y,
            slots: vec![Slot::default(); slots.max(1)],
            slot: 0,
            followed: None,
            ignore_until_clear: false,
            dropped: false,
        }
    }

    fn feed(&mut self, kind: u16, code: u16, value: i32, out: &mut Vec<Contact>) {
        match (kind, code) {
            (EV_SYN, SYN_DROPPED) => {
                // The kernel's queue overflowed: the state is unknown until the next full report.
                self.dropped = true;
                if self.followed.take().is_some() {
                    out.push(Contact::Cancel);
                }
                for s in &mut self.slots {
                    s.touching = false;
                }
            }
            (EV_SYN, SYN_REPORT) if self.dropped => self.dropped = false,
            (EV_SYN, SYN_REPORT) => self.report(out),
            _ if self.dropped => {}
            (EV_ABS, ABS_MT_SLOT) if self.multitouch => self.slot = value.max(0) as usize,
            (EV_ABS, _) => {
                let i = if self.multitouch { self.slot } else { 0 };
                let Some(s) = self.slots.get_mut(i) else { return };
                match (self.multitouch, code) {
                    (true, ABS_MT_POSITION_X) | (false, ABS_X) => s.x = value,
                    (true, ABS_MT_POSITION_Y) | (false, ABS_Y) => s.y = value,
                    (true, ABS_MT_TRACKING_ID) => s.touching = value >= 0,
                    _ => {}
                }
            }
            (EV_KEY, BTN_TOUCH) if !self.multitouch => self.slots[0].touching = value != 0,
            _ => {}
        }
    }

    fn report(&mut self, out: &mut Vec<Contact>) {
        if let Some((i, x, y)) = self.followed {
            let s = self.slots[i];
            if !s.touching {
                self.followed = None;
                // Another finger still down must not become a new tap.
                self.ignore_until_clear = true;
                out.push(Contact::Up);
            } else if (s.x, s.y) != (x, y) {
                self.followed = Some((i, s.x, s.y));
                out.push(Contact::Move(self.x.scale(s.x), self.y.scale(s.y)));
            }
        }
        let first = self.slots.iter().position(|s| s.touching);
        if first.is_none() {
            self.ignore_until_clear = false;
        }
        if self.followed.is_none()
            && !self.ignore_until_clear
            && let Some(i) = first
        {
            let s = self.slots[i];
            self.followed = Some((i, s.x, s.y));
            out.push(Contact::Down(self.x.scale(s.x), self.y.scale(s.y)));
        }
    }
}

/// From the panel's own direction to the console's, for `/sys/class/graphics/fbcon/rotate`.
fn rotated(x: f64, y: f64, rotate: u8) -> (f64, f64) {
    match rotate {
        1 => (y, 1.0 - x),
        2 => (1.0 - x, 1.0 - y),
        3 => (1.0 - y, x),
        _ => (x, y),
    }
}

struct Device {
    path: PathBuf,
    file: File,
    decoder: Decoder,
}

/// `_IOR('E', nr, len)`
fn read_ioctl(file: &File, nr: u8, buf: &mut [u8]) -> bool {
    let request: u32 = (2 << 30) | ((buf.len() as u32) << 16) | (u32::from(b'E') << 8) | u32::from(nr);
    unsafe { libc::ioctl(file.as_raw_fd(), request as _, buf.as_mut_ptr()) >= 0 }
}

fn has_bit(bits: &[u8], n: usize) -> bool {
    bits.get(n / 8).is_some_and(|b| b & (1 << (n % 8)) != 0)
}

fn axis(file: &File, code: u16) -> Option<Axis> {
    // struct input_absinfo: value, minimum, maximum, fuzz, flat, resolution
    let mut raw = [0u8; 24];
    if !read_ioctl(file, 0x40 + code as u8, &mut raw) {
        return None;
    }
    let int = |at: usize| i32::from_ne_bytes(raw[at..at + 4].try_into().unwrap());
    let a = Axis { min: int(4), max: int(8) };
    (a.max > a.min).then_some(a)
}

impl Device {
    fn open(path: PathBuf) -> Option<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .ok()?;
        let mut props = [0u8; 8];
        if !read_ioctl(&file, 0x09, &mut props) || !has_bit(&props, INPUT_PROP_DIRECT) {
            return None;
        }
        let mut abs = [0u8; 8];
        let mut keys = [0u8; 96];
        read_ioctl(&file, 0x20 + EV_ABS as u8, &mut abs);
        read_ioctl(&file, 0x20 + EV_KEY as u8, &mut keys);
        let has = |code: u16| has_bit(&abs, code as usize);

        let decoder = if [ABS_MT_SLOT, ABS_MT_TRACKING_ID, ABS_MT_POSITION_X, ABS_MT_POSITION_Y]
            .into_iter()
            .all(has)
        {
            // Slots run from 0 to `max`; a screen with a single one reports an empty range.
            let slots = axis(&file, ABS_MT_SLOT).map_or(1, |a| a.max as usize + 1);
            Decoder::new(
                true,
                slots.min(64),
                axis(&file, ABS_MT_POSITION_X)?,
                axis(&file, ABS_MT_POSITION_Y)?,
            )
        } else if has(ABS_X) && has(ABS_Y) && has_bit(&keys, BTN_TOUCH as usize) {
            Decoder::new(false, 1, axis(&file, ABS_X)?, axis(&file, ABS_Y)?)
        } else {
            return None;
        };
        Some(Self { path, file, decoder })
    }

    /// Reads everything waiting. False once the device is gone.
    fn drain(&mut self, out: &mut Vec<Contact>) -> bool {
        let mut buf = [0u8; EVENT_LEN * 64];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) => return false,
                Ok(n) => {
                    for e in buf[..n].chunks_exact(EVENT_LEN) {
                        self.decoder.feed(
                            u16::from_ne_bytes([e[16], e[17]]),
                            u16::from_ne_bytes([e[18], e[19]]),
                            i32::from_ne_bytes([e[20], e[21], e[22], e[23]]),
                            out,
                        );
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
    }
}

/// The touchscreens of the console this program runs on.
pub struct Touch {
    /// `ttyN`; none when the program runs elsewhere (SSH, serial), where the screen shows something else.
    console: Option<String>,
    devices: Vec<Device>,
    not_touch: HashSet<PathBuf>,
    last_scan: Option<Instant>,
}

impl Touch {
    pub fn new() -> Self {
        let console = fs::read_link("/proc/self/fd/0")
            .ok()
            .and_then(|p| Some(p.strip_prefix("/dev").ok()?.to_str()?.to_string()))
            .filter(|t| {
                t.strip_prefix("tty")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            });
        Self {
            console,
            devices: Vec::new(),
            not_touch: HashSet::new(),
            last_scan: None,
        }
    }

    pub fn present(&self) -> bool {
        !self.devices.is_empty()
    }

    pub fn fds(&self) -> Vec<RawFd> {
        self.devices.iter().map(|d| d.file.as_raw_fd()).collect()
    }

    /// Looks for touchscreens every two seconds: their drivers may load after the installer starts.
    pub fn scan(&mut self) {
        if self.console.is_none() || self.last_scan.is_some_and(|t| t.elapsed() < RESCAN) {
            return;
        }
        self.last_scan = Some(Instant::now());
        let Ok(dir) = fs::read_dir("/dev/input") else { return };
        let present: HashSet<PathBuf> = dir
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
            .map(|e| e.path())
            .collect();
        self.not_touch.retain(|p| present.contains(p));
        for path in present {
            if self.not_touch.contains(&path) || self.devices.iter().any(|d| d.path == path) {
                continue;
            }
            match Device::open(path.clone()) {
                Some(d) => self.devices.push(d),
                None => {
                    self.not_touch.insert(path);
                }
            }
        }
    }

    /// The contacts since the last call, in the console's direction.
    pub fn read(&mut self) -> Vec<Contact> {
        let mut out = Vec::new();
        self.devices.retain_mut(|d| {
            let alive = d.drain(&mut out);
            if !alive && d.decoder.followed.is_some() {
                out.push(Contact::Cancel);
            }
            alive
        });
        if out.is_empty() {
            return out;
        }
        // Another console is on the screen (Alt+F2): what is touched there is not ours.
        let shown = fs::read_to_string("/sys/class/tty/tty0/active").unwrap_or_default();
        if self.console.as_deref() != Some(shown.trim()) {
            return vec![Contact::Cancel];
        }
        let rotate = fs::read_to_string("/sys/class/graphics/fbcon/rotate")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        for c in &mut out {
            if let Contact::Down(x, y) | Contact::Move(x, y) = c {
                (*x, *y) = rotated(*x, *y, rotate);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const X: Axis = Axis { min: 0, max: 2000 };
    const Y: Axis = Axis { min: 0, max: 1000 };

    fn run(d: &mut Decoder, events: &[(u16, u16, i32)]) -> Vec<Contact> {
        let mut out = Vec::new();
        for &(t, c, v) in events {
            d.feed(t, c, v, &mut out);
        }
        out
    }

    const SYN: (u16, u16, i32) = (EV_SYN, SYN_REPORT, 0);

    #[test]
    fn a_finger_goes_down_moves_and_lifts() {
        let mut d = Decoder::new(true, 10, X, Y);
        let got = run(&mut d, &[
            (EV_ABS, ABS_MT_TRACKING_ID, 7),
            (EV_ABS, ABS_MT_POSITION_X, 1000),
            (EV_ABS, ABS_MT_POSITION_Y, 250),
            SYN,
            (EV_ABS, ABS_MT_POSITION_X, 1500),
            SYN,
            (EV_ABS, ABS_MT_TRACKING_ID, -1),
            SYN,
        ]);
        assert_eq!(got, [Contact::Down(0.5, 0.25), Contact::Move(0.75, 0.25), Contact::Up]);
    }

    #[test]
    fn a_second_tap_in_the_same_place_keeps_its_position() {
        // The kernel does not repeat a value that has not changed.
        let mut d = Decoder::new(true, 10, X, Y);
        run(&mut d, &[
            (EV_ABS, ABS_MT_TRACKING_ID, 1),
            (EV_ABS, ABS_MT_POSITION_X, 1000),
            (EV_ABS, ABS_MT_POSITION_Y, 500),
            SYN,
            (EV_ABS, ABS_MT_TRACKING_ID, -1),
            SYN,
        ]);
        let got = run(&mut d, &[(EV_ABS, ABS_MT_TRACKING_ID, 2), SYN]);
        assert_eq!(got, [Contact::Down(0.5, 0.5)]);
    }

    #[test]
    fn other_fingers_are_ignored_until_the_screen_is_clear() {
        let mut d = Decoder::new(true, 10, X, Y);
        run(&mut d, &[(EV_ABS, ABS_MT_TRACKING_ID, 1), SYN]);
        let second = run(&mut d, &[
            (EV_ABS, ABS_MT_SLOT, 1),
            (EV_ABS, ABS_MT_TRACKING_ID, 2),
            (EV_ABS, ABS_MT_POSITION_X, 900),
            SYN,
        ]);
        assert_eq!(second, []);
        let first_up = run(&mut d, &[
            (EV_ABS, ABS_MT_SLOT, 0),
            (EV_ABS, ABS_MT_TRACKING_ID, -1),
            SYN,
            (EV_ABS, ABS_MT_SLOT, 1),
            (EV_ABS, ABS_MT_POSITION_X, 950),
            SYN,
        ]);
        assert_eq!(first_up, [Contact::Up]);
        assert_eq!(run(&mut d, &[(EV_ABS, ABS_MT_TRACKING_ID, -1), SYN]), []);
        assert_eq!(run(&mut d, &[(EV_ABS, ABS_MT_TRACKING_ID, 3), SYN]).len(), 1);
    }

    #[test]
    fn a_pen_or_single_touch_screen_works() {
        let mut d = Decoder::new(false, 1, X, Y);
        // A pen reports where it hovers; only contact counts.
        assert_eq!(run(&mut d, &[(EV_ABS, ABS_X, 500), (EV_ABS, ABS_Y, 500), SYN]), []);
        assert_eq!(run(&mut d, &[(EV_KEY, BTN_TOUCH, 1), SYN]), [Contact::Down(0.25, 0.5)]);
        assert_eq!(run(&mut d, &[(EV_KEY, BTN_TOUCH, 0), SYN]), [Contact::Up]);
    }

    #[test]
    fn lost_events_cancel_the_contact() {
        let mut d = Decoder::new(true, 10, X, Y);
        run(&mut d, &[(EV_ABS, ABS_MT_TRACKING_ID, 1), SYN]);
        let got = run(&mut d, &[(EV_SYN, SYN_DROPPED, 0), (EV_ABS, ABS_MT_POSITION_X, 3), SYN, SYN]);
        assert_eq!(got, [Contact::Cancel]);
    }

    #[test]
    fn follows_the_consoles_rotation() {
        // The panel's top right corner, for a console turned clockwise, is where the text starts.
        assert_eq!(rotated(1.0, 0.0, 1), (0.0, 0.0));
        assert_eq!(rotated(1.0, 1.0, 2), (0.0, 0.0));
        assert_eq!(rotated(0.0, 1.0, 3), (0.0, 0.0));
        assert_eq!(rotated(0.2, 0.7, 0), (0.2, 0.7));
    }
}
