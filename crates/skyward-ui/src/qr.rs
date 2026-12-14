//! QR codes for short text, such as the `adb connect` line a computer or
//! another phone reads off the screen: bytes, the lowest error correction,
//! versions 1 to 5, whose data all goes in one block.

/// Data and error correction codewords of versions 1 to 5 at level L.
const VERSIONS: [(usize, usize); 5] = [(19, 7), (34, 10), (55, 15), (80, 20), (108, 26)];

/// A QR code's modules, dark or light, row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct Qr {
    pub size: usize,
    dark: Vec<bool>,
}

impl Qr {
    /// The code for `text`, where it is short enough for version 5.
    pub fn encode(text: &str) -> Option<Qr> {
        let bytes = text.as_bytes();
        let (version, (data_len, ec_len)) = VERSIONS.iter().enumerate().find(|(_, (data, _))| 4 + 8 + bytes.len() * 8 <= data * 8)?;
        let version = version + 1;
        let data = codewords(bytes, *data_len);
        let mut all = data.clone();
        all.extend(remainder(&data, *ec_len));
        let size = 17 + 4 * version;
        let mut best: Option<(u32, Qr)> = None;
        for mask in 0..8 {
            let mut qr = Qr { size, dark: vec![false; size * size] };
            let reserved = qr.patterns(version);
            qr.place(&all, &reserved, mask);
            qr.format(mask);
            let penalty = qr.penalty();
            if best.as_ref().is_none_or(|(p, _)| penalty < *p) {
                best = Some((penalty, qr));
            }
        }
        best.map(|(_, qr)| qr)
    }

    pub fn dark(&self, x: usize, y: usize) -> bool {
        self.dark[y * self.size + x]
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        self.dark[y * self.size + x] = dark;
    }

    /// Draw the finder, timing and alignment patterns, and give which
    /// modules they and the format information take.
    fn patterns(&mut self, version: usize) -> Vec<bool> {
        let n = self.size;
        let mut reserved = vec![false; n * n];
        let mut put = |qr: &mut Qr, x: usize, y: usize, dark: bool| {
            qr.set(x, y, dark);
            reserved[y * n + x] = true;
        };
        for (cx, cy) in [(3, 3), (n - 4, 3), (3, n - 4)] {
            for dy in -4i32..=4 {
                for dx in -4i32..=4 {
                    let (x, y) = (cx as i32 + dx, cy as i32 + dy);
                    if x < 0 || y < 0 || x >= n as i32 || y >= n as i32 {
                        continue;
                    }
                    let ring = dx.abs().max(dy.abs());
                    put(self, x as usize, y as usize, ring != 2 && ring != 4);
                }
            }
        }
        for i in 8..n - 8 {
            put(self, i, 6, i % 2 == 0);
            put(self, 6, i, i % 2 == 0);
        }
        if version >= 2 {
            let c = n - 7;
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    let ring = dx.abs().max(dy.abs());
                    put(self, (c as i32 + dx) as usize, (c as i32 + dy) as usize, ring != 1);
                }
            }
        }
        // The dark module, and the room the format information takes.
        put(self, 8, n - 8, true);
        for i in 0..9 {
            reserved[8 * n + i] = true;
            reserved[i * n + 8] = true;
        }
        for i in 0..8 {
            reserved[8 * n + n - 1 - i] = true;
            reserved[(n - 1 - i) * n + 8] = true;
        }
        reserved
    }

    /// Lay the codewords' bits up and down the columns in pairs from the
    /// bottom right, under `mask`.
    fn place(&mut self, words: &[u8], reserved: &[bool], mask: u8) {
        let n = self.size;
        let bits: Vec<bool> = words.iter().flat_map(|w| (0..8).rev().map(move |b| w >> b & 1 == 1)).collect();
        let mut k = 0;
        let mut right = n as i32 - 1;
        let mut upward = true;
        while right > 0 {
            if right == 6 {
                right -= 1;
            }
            for step in 0..n {
                let y = if upward { n - 1 - step } else { step };
                for dx in 0..2 {
                    let x = (right - dx) as usize;
                    if reserved[y * n + x] {
                        continue;
                    }
                    let bit = bits.get(k).copied().unwrap_or(false);
                    k += 1;
                    self.set(x, y, bit ^ masked(mask, x, y));
                }
            }
            upward = !upward;
            right -= 2;
        }
    }

    /// Write the format information for level L and `mask`, twice.
    fn format(&mut self, mask: u8) {
        let n = self.size;
        let data = (0b01u32 << 3) | u32::from(mask);
        let mut rem = data << 10;
        for i in (10..15).rev() {
            if rem >> i & 1 == 1 {
                rem ^= 0x537 << (i - 10);
            }
        }
        let bits = ((data << 10) | rem) ^ 0x5412;
        let bit = |i: usize| bits >> i & 1 == 1;
        for i in 0..=5 {
            self.set(8, i, bit(i));
        }
        self.set(8, 7, bit(6));
        self.set(8, 8, bit(7));
        self.set(7, 8, bit(8));
        for i in 9..15 {
            self.set(14 - i, 8, bit(i));
        }
        for i in 0..8 {
            self.set(n - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.set(8, n - 15 + i, bit(i));
        }
    }

    /// How hard the code is to read, as the standard scores it.
    fn penalty(&self) -> u32 {
        let n = self.size;
        let mut score = 0;
        for horizontal in [true, false] {
            for a in 0..n {
                let at = |b: usize| if horizontal { self.dark(b, a) } else { self.dark(a, b) };
                let mut run = 1;
                for b in 1..n {
                    if at(b) == at(b - 1) {
                        run += 1;
                    } else {
                        if run >= 5 {
                            score += run - 2;
                        }
                        run = 1;
                    }
                }
                if run >= 5 {
                    score += run - 2;
                }
                let line: Vec<bool> = (0..n).map(at).collect();
                for w in line.windows(11) {
                    let finder = [true, false, true, true, true, false, true];
                    if (w[..7] == finder && w[7..].iter().all(|d| !d)) || (w[4..] == finder && w[..4].iter().all(|d| !d)) {
                        score += 40;
                    }
                }
            }
        }
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let d = self.dark(x, y);
                if self.dark(x + 1, y) == d && self.dark(x, y + 1) == d && self.dark(x + 1, y + 1) == d {
                    score += 3;
                }
            }
        }
        let dark = self.dark.iter().filter(|&&d| d).count();
        let percent = dark * 100 / (n * n);
        score + (percent.abs_diff(50) / 5) as u32 * 10
    }
}

/// Whether `mask` turns the module at (`x`, `y`) over.
fn masked(mask: u8, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y).is_multiple_of(2),
        1 => y.is_multiple_of(2),
        2 => x.is_multiple_of(3),
        3 => (x + y).is_multiple_of(3),
        4 => (y / 2 + x / 3).is_multiple_of(2),
        5 => (x * y) % 2 + (x * y) % 3 == 0,
        6 => ((x * y) % 2 + (x * y) % 3).is_multiple_of(2),
        _ => ((x + y) % 2 + (x * y) % 3).is_multiple_of(2),
    }
}

/// `bytes` in byte mode, ended and padded to `len` codewords.
fn codewords(bytes: &[u8], len: usize) -> Vec<u8> {
    let mut bits: Vec<bool> = Vec::new();
    let mut push = |v: u32, n: usize| bits.extend((0..n).rev().map(|i| v >> i & 1 == 1));
    push(0b0100, 4);
    push(bytes.len() as u32, 8);
    for &b in bytes {
        push(b.into(), 8);
    }
    let room = len * 8;
    let end = (room - bits.len()).min(4);
    bits.extend(std::iter::repeat_n(false, end));
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let mut out: Vec<u8> = bits.chunks(8).map(|c| c.iter().fold(0u8, |a, &b| a << 1 | u8::from(b))).collect();
    for pad in [0xEC, 0x11].into_iter().cycle() {
        if out.len() >= len {
            break;
        }
        out.push(pad);
    }
    out
}

/// The Reed-Solomon error correction codewords for `data`, `n` of them.
fn remainder(data: &[u8], n: usize) -> Vec<u8> {
    let (exp, log) = tables();
    let mul = |a: u8, b: u8| if a == 0 || b == 0 { 0 } else { exp[(log[a as usize] as usize + log[b as usize] as usize) % 255] };
    // The generator: the product of (x - 2^i) for i below n.
    let mut poly = vec![1u8];
    for &root in &exp[..n] {
        let mut next = vec![0u8; poly.len() + 1];
        for (j, &g) in poly.iter().enumerate() {
            next[j] ^= g;
            next[j + 1] ^= mul(g, root);
        }
        poly = next;
    }
    let mut rem = vec![0u8; n];
    for &d in data {
        let factor = d ^ rem[0];
        rem.remove(0);
        rem.push(0);
        for (r, &g) in rem.iter_mut().zip(&poly[1..]) {
            *r ^= mul(g, factor);
        }
    }
    rem
}

/// Powers of 2 in GF(256) and their logarithms.
fn tables() -> ([u8; 256], [u8; 256]) {
    let (mut exp, mut log) = ([0u8; 256], [0u8; 256]);
    let mut v: u16 = 1;
    for (i, e) in exp.iter_mut().enumerate().take(255) {
        *e = v as u8;
        log[v as usize] = i as u8;
        v <<= 1;
        if v & 0x100 != 0 {
            v ^= 0x11D;
        }
    }
    exp[255] = exp[0];
    (exp, log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_error_correction_matches_the_standard_example() {
        // ISO/IEC 18004's "01234567" at version 1-M: its data codewords
        // and their ten error correction codewords.
        let data = [0x10, 0x20, 0x0C, 0x56, 0x61, 0x80, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11];
        assert_eq!(remainder(&data, 10), [0xA5, 0x24, 0xD4, 0xC1, 0xED, 0x36, 0xC7, 0x87, 0x2C, 0x55]);
    }

    #[test]
    fn an_adb_line_fits_and_too_long_a_text_does_not() {
        let qr = Qr::encode("adb connect 192.168.100.200:5555").unwrap();
        assert_eq!(qr.size, 25, "version 2");
        assert!(Qr::encode(&"x".repeat(200)).is_none());
    }

    /// Codes drawn where `SKYWARD_QR_PNG` names a folder, for a reader to
    /// check.
    #[test]
    fn codes_drawn_for_a_reader() {
        let Ok(dir) = std::env::var("SKYWARD_QR_PNG") else { return };
        for (k, text) in ["adb connect 192.168.1.224:5555", "adb connect 10.0.0.5:5555", "x", &"Skyward ".repeat(13)].iter().enumerate() {
            let qr = Qr::encode(text).unwrap();
            let scale = 8;
            let side = (qr.size + 8) * scale;
            let mut c = crate::canvas::Canvas::filled(side as u32, side as u32, crate::color::Rgba::rgb(255, 255, 255));
            for y in 0..qr.size {
                for x in 0..qr.size {
                    if qr.dark(x, y) {
                        c.fill_rect(((x + 4) * scale) as f32, ((y + 4) * scale) as f32, scale as f32, scale as f32, crate::color::Rgba::rgb(0, 0, 0));
                    }
                }
            }
            c.write_png(std::fs::File::create(format!("{dir}/qr{k}.png")).unwrap()).unwrap();
        }
    }
}
