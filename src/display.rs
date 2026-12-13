//! Fixed 800x600 boot picker. Glyphs are five columns, low bit first.
use alloc::{format, string::String};
pub struct Menu(pub usize);
const BLUE: u32 = 0xb1120;
const MINT: u32 = 0x58e5c2;
const WHITE: u32 = 0xeff6ff;
const FONT: [[u8; 5]; 42] = [
    [126, 9, 9, 9, 126],
    [127, 73, 73, 73, 54],
    [62, 65, 65, 65, 34],
    [127, 65, 65, 34, 28],
    [127, 73, 73, 73, 65],
    [127, 9, 9, 9, 1],
    [62, 65, 73, 73, 122],
    [127, 8, 8, 8, 127],
    [65, 65, 127, 65, 65],
    [32, 64, 65, 63, 1],
    [127, 8, 20, 34, 65],
    [127, 64, 64, 64, 64],
    [127, 2, 12, 2, 127],
    [127, 4, 8, 16, 127],
    [62, 65, 65, 65, 62],
    [127, 9, 9, 9, 6],
    [62, 65, 81, 33, 94],
    [127, 9, 25, 41, 70],
    [38, 73, 73, 73, 50],
    [1, 1, 127, 1, 1],
    [63, 64, 64, 64, 63],
    [31, 32, 64, 32, 31],
    [127, 32, 24, 32, 127],
    [99, 20, 8, 20, 99],
    [3, 4, 120, 4, 3],
    [97, 81, 73, 69, 67],
    [62, 81, 73, 69, 62],
    [0, 66, 127, 64, 0],
    [98, 81, 73, 73, 70],
    [34, 65, 73, 73, 54],
    [24, 20, 18, 127, 16],
    [39, 69, 69, 69, 57],
    [62, 73, 73, 73, 50],
    [1, 113, 9, 5, 3],
    [54, 73, 73, 73, 54],
    [38, 73, 73, 73, 62],
    [0, 0, 36, 0, 0],
    [64, 48, 8, 6, 1],
    [8, 8, 8, 8, 8],
    [0, 0, 64, 0, 0],
    [64, 64, 64, 64, 64],
    [2, 1, 81, 9, 6],
];
impl Menu {
    fn rect(&self, x: usize, y: usize, w: usize, h: usize, color: u32) {
        for row in y..y + h {
            unsafe {
                core::slice::from_raw_parts_mut((self.0 as *mut u32).add(row * 800 + x), w)
                    .fill(color)
            }
        }
    }
    fn text(&self, x: usize, y: usize, s: &str, k: usize, color: u32) {
        for (i, c) in s.chars().take((764 - x) / (6 * k)).enumerate() {
            if c == ' ' {
                continue;
            }
            let g = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789:/-._?"
                .find(c.to_ascii_uppercase())
                .unwrap_or(41);
            for (j, b) in FONT[g].iter().enumerate() {
                for row in 0..7 {
                    if b & (1 << row) != 0 {
                        self.rect(x + (i * 6 + j) * k, y + row * k, k, k, color)
                    }
                }
            }
        }
    }
    pub fn draw(&self, sel: usize, count: usize, label: impl Fn(usize) -> String) {
        self.rect(0, 0, 800, 600, BLUE);
        self.rect(44, 42, 8, 35, MINT);
        self.text(72, 42, "RBOOT", 5, WHITE);
        self.text(622, 54, "ARM64 / EFI", 2, MINT);
        self.text(44, 115, "SELECT BOOT ENTRY", 2, 0xa3b8d8);
        self.text(
            640,
            115,
            &format!("{:02} / {:02}", sel + 1, count),
            2,
            WHITE,
        );
        let first = sel.saturating_sub(2).min(count.saturating_sub(5));
        for i in first..count.min(first + 5) {
            let y = 156 + (i - first) * 70;
            let active = i == sel;
            self.rect(44, y, 712, 58, if active { MINT } else { 0x18273c });
            self.text(
                66,
                y + 22,
                &format!("{i:02}"),
                2,
                if active { BLUE } else { MINT },
            );
            self.text(122, y + 22, &label(i), 2, if active { BLUE } else { WHITE });
        }
        self.rect(44, 518, 712, 1, 0x304057);
        self.text(
            44,
            549,
            "UP/DOWN  SELECT     ENTER  BOOT     Q  CANCEL",
            2,
            0xa3b8d8,
        );
        crate::hw::sync();
    }
}
