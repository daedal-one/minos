//! Minimal 16-color Daedal ANSI terminal renderer, raw-mode TTY guard, and signal lock.

use std::io::{self, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::RawFd;

/// 16-color ANSI palette indices matching `console.colors` in `nixos/profiles/installer.nix`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Default,
    Void,   // 0  #0B0E14
    Rose,   // 1  #F87171
    Green,  // 2  #34D399
    Amber,  // 3  #FBBF24
    Indigo, // 4  #5E71EC
    Violet, // 5  #A78BFA
    Cyan,   // 6  #3AB1F3
    Slate,  // 7  #E2E8F0
    Muted,  // 8  #64748B
    Sky,    // 14 #38BDF8
    White,  // 15 #F8FAFC
}

impl Color {
    fn fg_code(self) -> u8 {
        match self {
            Color::Default => 39,
            Color::Void => 30,
            Color::Rose => 31,
            Color::Green => 32,
            Color::Amber => 33,
            Color::Indigo => 34,
            Color::Violet => 35,
            Color::Cyan => 36,
            Color::Slate => 37,
            Color::Muted => 90,
            Color::Sky => 96,
            Color::White => 97,
        }
    }

    fn bg_code(self) -> u8 {
        match self {
            Color::Default => 49,
            Color::Void => 40,
            Color::Rose => 41,
            Color::Green => 42,
            Color::Amber => 43,
            Color::Indigo => 44,
            Color::Violet => 45,
            Color::Cyan => 46,
            Color::Slate => 47,
            Color::Muted => 100,
            Color::Sky => 106,
            Color::White => 107,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: Color::Slate,
            bg: Color::Void,
            bold: false,
        }
    }
}

pub struct TuiGrid {
    pub cols: usize,
    pub rows: usize,
    cells: Vec<Cell>,
}

impl TuiGrid {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            cells: vec![Cell::default(); cols * rows],
        }
    }

    pub fn put(&mut self, r: usize, c: usize, text: &str, fg: Color, bg: Option<Color>, bold: bool) {
        if r >= self.rows {
            return;
        }
        for (i, ch) in text.chars().enumerate() {
            let cc = c + i;
            if cc >= self.cols {
                break;
            }
            let cell = &mut self.cells[r * self.cols + cc];
            cell.ch = ch;
            cell.fg = fg;
            if let Some(b) = bg {
                cell.bg = b;
            }
            cell.bold = bold;
        }
    }

    pub fn center(&mut self, r: usize, text: &str, fg: Color, bg: Option<Color>, bold: bool) {
        let len = text.chars().count();
        let c = self.cols.saturating_sub(len) / 2;
        self.put(r, c, text, fg, bg, bold);
    }

    pub fn center_in(
        &mut self,
        r: usize,
        x0: usize,
        w: usize,
        text: &str,
        fg: Color,
        bg: Option<Color>,
        bold: bool,
    ) {
        let len = text.chars().count();
        let c = x0 + w.saturating_sub(len) / 2;
        self.put(r, c, text, fg, bg, bold);
    }

    pub fn fill(&mut self, r: usize, c: usize, w: usize, h: usize, bg: Color, fg: Color) {
        for y in r..(r + h).min(self.rows) {
            for x in c..(c + w).min(self.cols) {
                let cell = &mut self.cells[y * self.cols + x];
                cell.ch = ' ';
                cell.fg = fg;
                cell.bg = bg;
                cell.bold = false;
            }
        }
    }

    pub fn hline(&mut self, r: usize, c: usize, w: usize, ch: char, fg: Color, bg: Option<Color>) {
        let s: String = std::iter::repeat_n(ch, w).collect();
        self.put(r, c, &s, fg, bg, false);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_box(
        &mut self,
        r: usize,
        c: usize,
        w: usize,
        h: usize,
        fg: Color,
        title: &str,
        title_fg: Color,
        double: bool,
        bg: Option<Color>,
    ) {
        if w < 2 || h < 2 {
            return;
        }
        let (tl, tr, bl, br, hz, vt) = if double {
            ('╔', '╗', '╚', '╝', '═', '║')
        } else {
            ('┌', '┐', '└', '┘', '─', '│')
        };
        if let Some(b) = bg {
            self.fill(r, c, w, h, b, Color::Slate);
        }
        let top: String = std::iter::once(tl)
            .chain(std::iter::repeat_n(hz, w - 2))
            .chain(std::iter::once(tr))
            .collect();
        let bot: String = std::iter::once(bl)
            .chain(std::iter::repeat_n(hz, w - 2))
            .chain(std::iter::once(br))
            .collect();
        self.put(r, c, &top, fg, bg, false);
        for y in (r + 1)..(r + h - 1) {
            let mut s = [0u8; 4];
            let vt_s = vt.encode_utf8(&mut s);
            self.put(y, c, vt_s, fg, bg, false);
            self.put(y, c + w - 1, vt_s, fg, bg, false);
        }
        self.put(r + h - 1, c, &bot, fg, bg, false);
        if !title.is_empty() && w > 6 {
            let max_title = w.saturating_sub(6);
            let clipped: String = title.chars().take(max_title).collect();
            self.put(r, c + 2, &format!(" {clipped} "), title_fg, bg, true);
        }
    }

    pub fn button(&mut self, r: usize, c: usize, label: &str, active: bool, accent: Color) -> usize {
        let text = format!("[ {label} ]");
        if active {
            self.put(r, c, &text, Color::Void, Some(accent), true);
        } else {
            self.put(r, c, &text, Color::Slate, Some(Color::Void), false);
        }
        text.chars().count()
    }

    /// Serialize the full frame to an ANSI escape sequence string (single write, flicker-free).
    pub fn render_ansi(&self) -> String {
        let mut out = String::with_capacity(self.cols * self.rows * 4);
        out.push_str("\x1b[H"); // Cursor home
        let mut cur_fg = Color::Default;
        let mut cur_bg = Color::Default;
        let mut cur_bold = false;
        out.push_str("\x1b[0m");

        for r in 0..self.rows {
            for c in 0..self.cols {
                let mut cell = self.cells[r * self.cols + c];
                // The console shows bold as a brighter colour, and bold black is grey.
                cell.bold &= cell.fg != Color::Void;
                if cell.fg != cur_fg || cell.bg != cur_bg || cell.bold != cur_bold {
                    // Always from a reset: on the Linux console the bright colours (90 to 97) also
                    // turn on bold, which the next colour would keep.
                    out.push_str(if cell.bold { "\x1b[0;1;" } else { "\x1b[0;" });
                    out.push_str(&cell.fg.fg_code().to_string());
                    out.push(';');
                    out.push_str(&cell.bg.bg_code().to_string());
                    out.push('m');
                    cur_fg = cell.fg;
                    cur_bg = cell.bg;
                    cur_bold = cell.bold;
                }
                out.push(cell.ch);
            }
            if r + 1 < self.rows {
                out.push_str("\r\n");
            }
        }
        out.push_str("\x1b[0m");
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Backspace,
    Tab,
    Esc,
    CtrlC,
    CtrlZ,
    CtrlBackslash,
    Char(char),
}

pub fn is_interactive_tty() -> bool {
    unsafe {
        libc::isatty(libc::STDIN_FILENO) == 1 && libc::isatty(libc::STDOUT_FILENO) == 1
    }
}

pub fn terminal_size() -> (usize, usize) {
    unsafe {
        let mut ws = MaybeUninit::<libc::winsize>::zeroed();
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, ws.as_mut_ptr()) == 0 {
            let ws = ws.assume_init();
            let cols = (ws.ws_col as usize).max(80);
            let rows = (ws.ws_row as usize).max(24);
            return (cols, rows);
        }
    }
    (100, 34)
}

/// RAII raw-mode + alternate screen guard. Always restores TTY cleanly on drop.
pub struct TermGuard {
    orig: libc::termios,
}

impl TermGuard {
    pub fn enter() -> io::Result<Self> {
        let mut orig = MaybeUninit::<libc::termios>::zeroed();
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, orig.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let orig = unsafe { orig.assume_init() };
        let mut raw = orig;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG | libc::IEXTEN);
        raw.c_iflag &= !(libc::IXON | libc::ICRNL);
        raw.c_cc[libc::VMIN] = 0;
        raw.c_cc[libc::VTIME] = 1; // 100ms read timeout for responsive TUI loop

        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }

        let mut stdout = io::stdout();
        // Enter alternate screen, hide cursor, clear screen
        let _ = stdout.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H");
        let _ = stdout.flush();
        Ok(Self { orig })
    }

    pub fn draw(&self, grid: &TuiGrid) {
        let frame = grid.render_ansi();
        let mut stdout = io::stdout();
        let _ = stdout.write_all(frame.as_bytes());
        let _ = stdout.flush();
    }

    /// Waits up to 100 ms for a key or for one of `others`. True if there is a key to read.
    pub fn wait_input(&self, others: &[RawFd]) -> bool {
        let mut fds: Vec<libc::pollfd> = std::iter::once(&libc::STDIN_FILENO)
            .chain(others)
            .map(|&fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 })
            .collect();
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 100) };
        ready > 0 && fds[0].revents != 0
    }

    /// Poll for a single keypress (blocks up to ~100ms per VTIME).
    pub fn read_key(&self) -> Option<Key> {
        let mut buf = [0u8; 8];
        let n = io::stdin().read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        match buf[0] {
            0x03 => Some(Key::CtrlC),
            0x1a => Some(Key::CtrlZ),
            0x1c => Some(Key::CtrlBackslash),
            b'\r' | b'\n' => Some(Key::Enter),
            0x7f | 0x08 => Some(Key::Backspace),
            b'\t' => Some(Key::Tab),
            0x1b => {
                if n >= 3 && buf[1] == b'[' {
                    match buf[2] {
                        b'A' => Some(Key::Up),
                        b'B' => Some(Key::Down),
                        b'C' => Some(Key::Right),
                        b'D' => Some(Key::Left),
                        _ => Some(Key::Esc),
                    }
                } else {
                    Some(Key::Esc)
                }
            }
            b if b.is_ascii_graphic() || b == b' ' => Some(Key::Char(b as char)),
            _ => None,
        }
    }

    pub fn flush_input(&self) {
        unsafe {
            libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH);
        }
    }
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = stdout.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
        let _ = stdout.flush();
        unsafe {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &self.orig);
        }
    }
}

/// Set `SIG_IGN` on INT/QUIT/TSTP/HUP (inherited by all child processes across `exec`),
/// or restore `SIG_DFL` once the critical install section completes.
pub fn set_signals_locked(locked: bool) {
    let handler = if locked { libc::SIG_IGN } else { libc::SIG_DFL };
    for sig in [libc::SIGINT, libc::SIGQUIT, libc::SIGTSTP, libc::SIGHUP] {
        unsafe {
            libc::signal(sig, handler);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_renders_clean_ansi_with_dimensions() {
        let mut g = TuiGrid::new(40, 6);
        g.center(0, "MinOS", Color::Cyan, None, true);
        g.hline(1, 0, 40, '─', Color::Muted, None);
        g.draw_box(2, 2, 36, 4, Color::Indigo, "Test", Color::White, false, None);
        let ansi = g.render_ansi();
        assert!(ansi.starts_with("\x1b[H"));
        assert!(ansi.contains("MinOS"));
        assert!(ansi.contains("Test"));
        assert!(ansi.ends_with("\x1b[0m"));
    }

    #[test]
    fn black_text_is_never_bold() {
        let mut g = TuiGrid::new(10, 1);
        g.button(0, 0, "OK", true, Color::Cyan);
        assert!(g.render_ansi().contains("\x1b[0;30;46m[ OK ]"));
    }
}
