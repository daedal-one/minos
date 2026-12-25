//! Pure-Rust Version 4-L QR Code encoder (33x33, Byte mode, up to 78 bytes)
//! rendered as Unicode half-block lines (`▀`, `▄`, `█`, ` `) for Linux `tty1`.

const SIZE: usize = 33;
const DATA_CW: usize = 80;
const EC_CW: usize = 20;

fn build_gf_tables() -> ([u8; 512], [u8; 256]) {
    let mut exp = [0u8; 512];
    let mut log = [0u8; 256];
    let mut x: u16 = 1;
    for i in 0..255 {
        exp[i] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if x & 0x100 != 0 {
            x ^= 0x11d;
        }
    }
    for i in 255..512 {
        exp[i] = exp[i - 255];
    }
    (exp, log)
}

fn gf_mul(a: u8, b: u8, exp: &[u8; 512], log: &[u8; 256]) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    exp[log[a as usize] as usize + log[b as usize] as usize]
}

fn rs_encode(data: &[u8; DATA_CW]) -> [u8; EC_CW] {
    let (exp, log) = build_gf_tables();
    let mut poly = vec![1u8];
    for i in 0..EC_CW {
        let mut next = vec![0u8; poly.len() + 1];
        for j in 0..poly.len() {
            next[j] ^= poly[j];
            next[j + 1] ^= gf_mul(poly[j], exp[i], &exp, &log);
        }
        poly = next;
    }

    let mut rem = [0u8; EC_CW];
    for &b in data {
        let factor = b ^ rem[0];
        for j in 0..(EC_CW - 1) {
            rem[j] = rem[j + 1];
        }
        rem[EC_CW - 1] = 0;
        for j in 0..EC_CW {
            rem[j] ^= gf_mul(poly[j + 1], factor, &exp, &log);
        }
    }
    rem
}

/// Encode up to 78 UTF-8 bytes into a 33x33 Version 4-L QR matrix (`true` = dark).
pub fn encode_v4_l(text: &str) -> Result<[[bool; SIZE]; SIZE], String> {
    let bytes = text.as_bytes();
    if bytes.len() > 78 {
        return Err(format!(
            "QR payload too long for Version 4-L ({} > 78 bytes)",
            bytes.len()
        ));
    }

    let mut bits: Vec<u8> = Vec::with_capacity(DATA_CW * 8);
    let push_bits = |bits: &mut Vec<u8>, val: u32, n: usize| {
        for i in (0..n).rev() {
            bits.push(((val >> i) & 1) as u8);
        }
    };
    push_bits(&mut bits, 0b0100, 4); // Byte mode
    push_bits(&mut bits, bytes.len() as u32, 8);
    for &b in bytes {
        push_bits(&mut bits, b as u32, 8);
    }
    let term = 4.min(DATA_CW * 8 - bits.len());
    push_bits(&mut bits, 0, term);
    while bits.len() % 8 != 0 {
        bits.push(0);
    }

    let mut data = [0u8; DATA_CW];
    for i in 0..(bits.len() / 8) {
        let mut v = 0u8;
        for b in 0..8 {
            v = (v << 1) | bits[i * 8 + b];
        }
        data[i] = v;
    }
    for (p, slot) in data[(bits.len() / 8)..].iter_mut().enumerate() {
        *slot = if p % 2 == 0 { 0xec } else { 0x11 };
    }

    let ec = rs_encode(&data);
    let mut cw = [0u8; DATA_CW + EC_CW];
    cw[..DATA_CW].copy_from_slice(&data);
    cw[DATA_CW..].copy_from_slice(&ec);

    let mut m = [[false; SIZE]; SIZE];
    let mut is_func = [[false; SIZE]; SIZE];

    fn set_func(
        m: &mut [[bool; SIZE]; SIZE],
        is_func: &mut [[bool; SIZE]; SIZE],
        r: isize,
        c: isize,
        val: bool,
    ) {
        if r >= 0 && c >= 0 && (r as usize) < SIZE && (c as usize) < SIZE {
            m[r as usize][c as usize] = val;
            is_func[r as usize][c as usize] = true;
        }
    }

    // Finder patterns + separators
    for &(tr, tc) in &[(0isize, 0isize), (0, (SIZE - 7) as isize), ((SIZE - 7) as isize, 0)] {
        for dr in -1..=7 {
            for dc in -1..=7 {
                let in_outer = (0..=6).contains(&dr) && (0..=6).contains(&dc);
                let on_border = dr == 0 || dr == 6 || dc == 0 || dc == 6;
                let in_core = (2..=4).contains(&dr) && (2..=4).contains(&dc);
                set_func(&mut m, &mut is_func, tr + dr, tc + dc, in_outer && (on_border || in_core));
            }
        }
    }

    // Alignment pattern for Version 4 at (26, 26)
    for dr in -2isize..=2 {
        for dc in -2isize..=2 {
            set_func(&mut m, &mut is_func, 26 + dr, 26 + dc, dr.abs().max(dc.abs()) != 1);
        }
    }

    // Timing patterns
    for i in 8..(SIZE - 8) {
        set_func(&mut m, &mut is_func, 6, i as isize, i % 2 == 0);
        set_func(&mut m, &mut is_func, i as isize, 6, i % 2 == 0);
    }

    // Reserve format info + dark module
    for i in 0..=8 {
        if i != 6 {
            set_func(&mut m, &mut is_func, 8, i as isize, false);
            set_func(&mut m, &mut is_func, i as isize, 8, false);
        }
    }
    for i in (SIZE - 8)..SIZE {
        set_func(&mut m, &mut is_func, 8, i as isize, false);
        set_func(&mut m, &mut is_func, i as isize, 8, false);
    }
    set_func(&mut m, &mut is_func, (SIZE - 8) as isize, 8, true);

    // Data + EC bits + 7 remainder bits
    let mut all_bits = Vec::with_capacity((DATA_CW + EC_CW) * 8 + 7);
    for c in cw {
        for b in (0..8).rev() {
            all_bits.push(((c >> b) & 1) == 1);
        }
    }
    all_bits.resize(all_bits.len() + 7, false);

    // Zigzag placement with Mask 0: (r + c) % 2 == 0
    let mut bi = 0usize;
    let mut upward = true;
    let mut right = (SIZE - 1) as isize;
    while right >= 1 {
        if right == 6 {
            right = 5;
        }
        for step in 0..SIZE {
            let r = if upward { SIZE - 1 - step } else { step };
            for dx in 0..2 {
                let c = (right - dx) as usize;
                if !is_func[r][c] {
                    let bit = all_bits.get(bi).copied().unwrap_or(false);
                    bi += 1;
                    m[r][c] = if (r + c) % 2 == 0 { !bit } else { bit };
                }
            }
        }
        upward = !upward;
        right -= 2;
    }

    // Format info for EC Level L (01) + Mask 0 (000) -> 0x77C4
    let fmt: u16 = 0x77c4;
    for i in 0..=5 {
        set_func(&mut m, &mut is_func, 8, i as isize, ((fmt >> (14 - i)) & 1) == 1);
    }
    set_func(&mut m, &mut is_func, 8, 7, ((fmt >> 8) & 1) == 1);
    set_func(&mut m, &mut is_func, 8, 8, ((fmt >> 7) & 1) == 1);
    set_func(&mut m, &mut is_func, 7, 8, ((fmt >> 6) & 1) == 1);
    for i in 9..15 {
        set_func(&mut m, &mut is_func, (14 - i) as isize, 8, ((fmt >> (14 - i)) & 1) == 1);
    }
    for i in 0..8 {
        set_func(&mut m, &mut is_func, 8, (SIZE - 1 - i) as isize, ((fmt >> i) & 1) == 1);
    }
    for i in 0..7 {
        set_func(&mut m, &mut is_func, (SIZE - 7 + i) as isize, 8, ((fmt >> (14 - i)) & 1) == 1);
    }

    Ok(m)
}

/// Render a payload as 18 Unicode half-block lines (35 chars wide, including 1-module quiet zone).
/// Designed to be drawn with Black (`Void`) foreground on Bright White (`White`) background.
pub fn render_half_blocks(text: &str) -> Result<Vec<String>, String> {
    let m = encode_v4_l(text)?;
    let pad = 1isize;
    let total = SIZE as isize + pad * 2;
    let is_dark = |r: isize, c: isize| -> bool {
        let mr = r - pad;
        let mc = c - pad;
        if mr >= 0 && mc >= 0 && (mr as usize) < SIZE && (mc as usize) < SIZE {
            m[mr as usize][mc as usize]
        } else {
            false
        }
    };

    let mut lines = Vec::with_capacity((total as usize).div_ceil(2));
    let mut r = 0isize;
    while r < total {
        let mut line = String::with_capacity(total as usize * 3);
        for c in 0..total {
            let top = is_dark(r, c);
            let bot = if r + 1 < total { is_dark(r + 1, c) } else { false };
            line.push(match (top, bot) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        lines.push(line);
        r += 2;
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_71_char_recovery_key_with_valid_finders_and_dimensions() {
        let key = "k7m2p9x4-q3n8v5w1-r6t4y2z9-b8c5d3f7-h2j9k4m6-p1q7r3s8-v4w2x9y5-z6a3b8c1";
        assert_eq!(key.len(), 71);
        let m = encode_v4_l(key).unwrap();
        // Top-left 7x7 finder corners and 3x3 center
        assert!(m[0][0] && m[0][6] && m[6][0] && m[6][6]);
        assert!(m[3][3]);
        assert!(!m[1][1]);
        // Dark module at (25, 8)
        assert!(m[25][8]);

        let lines = render_half_blocks(key).unwrap();
        assert_eq!(lines.len(), 18);
        assert!(lines.iter().all(|l| l.chars().count() == 35));
    }

    #[test]
    fn rejects_payload_over_v4_l_capacity() {
        let long = "x".repeat(79);
        assert!(encode_v4_l(&long).is_err());
    }
}
