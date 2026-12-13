//! SPL to RBoot record, little endian u64 fields, v1 (RAM) v2 (SD), v3 (media + TF-A). Read before MMU enable.
pub const ADDRESS: usize = 0x946000;
pub const WORDS: usize = 19;
const MEDIA: u64 = u64::from_le_bytes(*b"RBSPL003");
const SD: u64 = u64::from_le_bytes(*b"RBSPL002");
const MAGIC: u64 = u64::from_le_bytes(*b"RBSPL001");
#[derive(Clone, Copy, Default)]
pub struct Report {
    pub base: u64,
    pub size: u64,
    pub scratch: u64,
    pub tested: u64,
    pub mts: u64,
    pub attempts: u64,
    pub devices: u64,
    pub crc: u64,
    pub ticks: [u64; 5],
    pub hz: u64,
    pub medium: u8,
    pub via_atf: bool,
    pub slot: u64,
    pub version: u64,
    pub media_done: u64,
}
fn checksum(words: &[u64]) -> u64 {
    let mut crc = !0u32;
    for word in words {
        for byte in word.to_le_bytes() {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
            }
        }
    }
    (!crc) as u64
}
impl Report {
    pub fn encode(self) -> [u64; WORDS] {
        let mut w = [
            MAGIC,
            self.base,
            self.size,
            self.scratch,
            self.tested,
            self.mts,
            self.attempts,
            self.devices,
            self.crc,
            self.hz,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        w[10..15].copy_from_slice(&self.ticks);
        if self.slot == 0 {
            w[15] = checksum(&w[..15]);
        } else {
            w[0] = if self.medium == 0 && !self.via_atf {
                SD
            } else {
                MEDIA
            };
            w[15] = self.slot | (u64::from(self.medium) << 8) | (u64::from(self.via_atf) << 16);
            w[16] = self.version;
            w[17] = self.media_done;
            w[18] = checksum(&w[..18]);
        }
        w
    }
    pub fn decode(w: [u64; WORDS]) -> Option<Self> {
        let sd = w[0] == SD || w[0] == MEDIA;
        let slot = w[15] & 255;
        let medium = if sd { (w[15] >> 8) as u8 } else { 0 };
        if (sd
            && (medium > 3
                || !(1..=2).contains(&slot)
                || !(1..=u32::MAX as u64).contains(&w[16])
                || !(w[12]..=w[13]).contains(&w[17])))
            || (!sd && w[0] != MAGIC)
            || w[2] == 0
            || w[3] < w[1]
            || w[4] == 0
            || w[3].checked_add(w[4])? > w[1].checked_add(w[2])?
            || w[9] == 0
            || w[9] > u32::MAX as u64
            || w[10..15].windows(2).any(|p| p[1] < p[0])
            || (w[5] == 0) != (w[6] == 0)
        {
            return None;
        }
        let report = Self {
            medium,
            via_atf: sd && w[15] & (1 << 16) != 0,
            slot: if sd { slot } else { 0 },
            version: if sd { w[16] } else { 0 },
            media_done: if sd { w[17] } else { 0 },
            base: w[1],
            size: w[2],
            scratch: w[3],
            tested: w[4],
            mts: w[5],
            attempts: w[6],
            devices: w[7],
            crc: w[8],
            hz: w[9],
            ticks: w[10..15].try_into().ok()?,
        };
        let len = if sd { WORDS } else { 16 };
        (report.encode()[..len] == w[..len]).then_some(report)
    }
}
