//! A QR code for the phone's login link, drawn by the page: version 4, error correction L, byte mode,
//! one block. 33 x 33 modules and up to 78 bytes; a link to an IPv4 address with a port is 68 at most.
//! ponytail: one version, one level; a longer text gets no code (the link still shows, to copy).

const SIZE: usize = 33;
const DATA: usize = 80;
const EC: usize = 20;
const MAX: usize = 78;

type Grid = [[bool; SIZE]; SIZE];

/// The code as an SVG path, one unit a module, for a `viewBox="-4 -4 41 41"` (its quiet zone); `None`
/// when the text is longer than the code holds.
pub fn path(text: &[u8]) -> Option<String> {
    let m = encode(text)?;
    let mut d = String::new();
    for (r, row) in m.iter().enumerate() {
        let mut c = 0;
        while c < SIZE {
            let run = row[c..].iter().take_while(|&&dark| dark).count();
            if run > 0 {
                d.push_str(&format!("M{c} {r}h{run}v1h-{run}z"));
            }
            c += run.max(1);
        }
    }
    Some(d)
}

/// The modules, row by row, dark as `true`.
fn encode(text: &[u8]) -> Option<Grid> {
    if text.len() > MAX {
        return None;
    }
    let mut bits: Vec<bool> = Vec::new();
    let mut push = |value: u32, n: u32| bits.extend((0..n).rev().map(|i| value >> i & 1 == 1));
    push(0b0100, 4);
    push(text.len() as u32, 8);
    text.iter().for_each(|&b| push(b.into(), 8));
    let end = (DATA * 8 - bits.len()).min(4);
    bits.extend(std::iter::repeat_n(false, end + (8 - (bits.len() + end) % 8) % 8));
    let mut words: Vec<u8> = bits.chunks(8).map(|byte| byte.iter().fold(0, |a, &b| a << 1 | u8::from(b))).collect();
    let pads = [0xEC, 0x11];
    for i in 0..DATA - words.len() {
        words.push(pads[i % 2]);
    }
    let ecc = reed_solomon(&words);
    words.extend(ecc);

    let (mut base, mut fixed) = ([[false; SIZE]; SIZE], [[false; SIZE]; SIZE]);
    let mut set = |r: usize, c: usize, dark: bool| {
        base[r][c] = dark;
        fixed[r][c] = true;
    };
    for (r0, c0) in [(0, 0), (0, SIZE - 7), (SIZE - 7, 0)] {
        for dr in -1i32..=7 {
            for dc in -1i32..=7 {
                let (r, c) = (r0 as i32 + dr, c0 as i32 + dc);
                if (0..SIZE as i32).contains(&r) && (0..SIZE as i32).contains(&c) {
                    let ring = (dr - 3).abs().max((dc - 3).abs());
                    set(r as usize, c as usize, ring != 2 && ring <= 3);
                }
            }
        }
    }
    for i in 8..SIZE - 8 {
        set(6, i, i % 2 == 0);
        set(i, 6, i % 2 == 0);
    }
    for dr in -2i32..=2 {
        for dc in -2i32..=2 {
            set((26 + dr) as usize, (26 + dc) as usize, dr.abs().max(dc.abs()) != 1);
        }
    }
    // The format's places, written for each mask below; the dark module beside them.
    for (r, c) in format_places() {
        set(r, c, false);
    }
    set(SIZE - 8, 8, true);

    // The data, two columns at a time from the bottom right, up then down, around column 6.
    let mut i = 0;
    let mut right = SIZE as i32 - 1;
    while right >= 1 {
        if right == 6 {
            right = 5;
        }
        for vert in 0..SIZE {
            for j in 0..2 {
                let c = (right - j) as usize;
                let up = (right + 1) & 2 == 0;
                let r = if up { SIZE - 1 - vert } else { vert };
                if !fixed[r][c] && i < words.len() * 8 {
                    base[r][c] = words[i / 8] >> (7 - i % 8) & 1 == 1;
                    i += 1;
                }
            }
        }
        right -= 2;
    }

    (0..8)
        .map(|mask| {
            let mut m = base;
            for (r, row) in m.iter_mut().enumerate() {
                for (c, cell) in row.iter_mut().enumerate() {
                    *cell ^= !fixed[r][c] && masked(mask, r, c);
                }
            }
            let format = format_bits(mask);
            for (k, (r, c)) in format_places().into_iter().enumerate() {
                m[r][c] = format >> (k % 15) & 1 == 1;
            }
            m
        })
        .min_by_key(penalty)
}

/// Where the 15 format bits go, bit 0 first, then their copy.
fn format_places() -> Vec<(usize, usize)> {
    let mut first: Vec<(usize, usize)> = (0..6).map(|i| (i, 8)).collect();
    first.extend([(7, 8), (8, 8), (8, 7)]);
    first.extend((9..15).map(|i| (8, 14 - i)));
    let mut copy: Vec<(usize, usize)> = (0..8).map(|i| (8, SIZE - 1 - i)).collect();
    copy.extend((8..15).map(|i| (SIZE - 15 + i, 8)));
    first.extend(copy);
    first
}

/// Level L (01) and the mask, with their BCH code, XORed as the standard says.
fn format_bits(mask: usize) -> u32 {
    let data = (1 << 3 | mask) as u32;
    let mut rem = data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    (data << 10 | rem) ^ 0x5412
}

fn masked(mask: usize, r: usize, c: usize) -> bool {
    match mask {
        0 => (r + c).is_multiple_of(2),
        1 => r.is_multiple_of(2),
        2 => c.is_multiple_of(3),
        3 => (r + c).is_multiple_of(3),
        4 => (r / 2 + c / 3).is_multiple_of(2),
        5 => r * c % 2 + r * c % 3 == 0,
        6 => (r * c % 2 + r * c % 3).is_multiple_of(2),
        _ => ((r + c) % 2 + r * c % 3).is_multiple_of(2),
    }
}

/// The standard's score of what makes a code hard to read: long runs, 2 x 2 blocks, shapes that look
/// like a finder, and too much of one colour. The mask with the lowest wins.
fn penalty(m: &Grid) -> usize {
    let at = |r: usize, c: usize, across: bool| if across { m[r][c] } else { m[c][r] };
    let mut score = 0;
    let finder = [true, false, true, true, true, false, true, false, false, false, false];
    for across in [true, false] {
        for r in 0..SIZE {
            let mut run = 1;
            for c in 1..=SIZE {
                if c < SIZE && at(r, c, across) == at(r, c - 1, across) {
                    run += 1;
                } else {
                    score += if run >= 5 { run - 2 } else { 0 };
                    run = 1;
                }
            }
            for c in 0..=SIZE - finder.len() {
                let line: Vec<bool> = (c..c + finder.len()).map(|k| at(r, k, across)).collect();
                if line == finder || line.iter().rev().eq(finder.iter()) {
                    score += 40;
                }
            }
        }
    }
    for r in 0..SIZE - 1 {
        for c in 0..SIZE - 1 {
            if m[r][c] == m[r][c + 1] && m[r][c] == m[r + 1][c] && m[r][c] == m[r + 1][c + 1] {
                score += 3;
            }
        }
    }
    let dark = m.iter().flatten().filter(|&&d| d).count();
    score + (dark * 100 / (SIZE * SIZE)).abs_diff(50) / 5 * 10
}

/// The error correction words: the data's remainder by the generator of degree `EC`, in GF(256).
fn reed_solomon(data: &[u8]) -> Vec<u8> {
    let mul = |mut a: u8, mut b: u8| {
        let mut p = 0u8;
        while b != 0 {
            if b & 1 == 1 {
                p ^= a;
            }
            a = (a << 1) ^ if a & 0x80 != 0 { 0x1D } else { 0 };
            b >>= 1;
        }
        p
    };
    // The generator's coefficients, highest degree first and implied: (x - 1)(x - 2)...(x - 2^19).
    let mut generator = vec![0u8; EC - 1];
    generator.push(1);
    let mut root = 1u8;
    for _ in 0..EC {
        for j in 0..EC {
            generator[j] = mul(generator[j], root) ^ generator.get(j + 1).copied().unwrap_or(0);
        }
        root = mul(root, 2);
    }
    let mut rem = vec![0u8; EC];
    for &byte in data {
        let factor = byte ^ rem.remove(0);
        rem.push(0);
        for (r, g) in rem.iter_mut().zip(&generator) {
            *r ^= mul(*g, factor);
        }
    }
    rem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_link_becomes_a_code_a_reader_decodes() {
        let link = b"http://192.168.100.200:47800/?login=0123456789abcdef0123456789abcdef";
        let d = path(link).unwrap();
        assert!(d.starts_with("M0 0h7v1h-7z"), "the finder at the top left: {}", &d[..40]);
        // Decoded by OpenCV's reader when it was written; any change to the drawing shows here.
        assert_eq!(crate::sys::sha256(d.as_bytes()), "83fcab85189ef69d8f6b40f8ce6acc085a6c1782848348609f9a1fcd4159433f");
        assert!(path(&[b'a'; MAX + 1]).is_none(), "too long for version 4");
        assert!(path(&[b'a'; MAX]).is_some());
    }
}
