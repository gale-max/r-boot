//! SCSI direct access: READ CAPACITY(10), READ(10) and WRITE(10).
use super::{block::Disk, virtio_scsi};
use crate::{hw::r, Res};
pub fn open(b: usize) -> Result<Disk, &'static str> {
    let mut d = virtio_scsi::open(b, sector)?;
    execute(&mut d, 0x25, 0, false, 8)?;
    let last = r(d.data()).swap_bytes();
    let len = r(d.data() + 4).swap_bytes();
    if len != 512 || last == u32::MAX {
        return Err("SCSI capacity or block size");
    }
    d.blocks = Some(last as u64 + 1);
    Ok(d)
}
fn sector(d: &mut Disk, lba: u32, write: bool) -> Res {
    execute(d, if write { 0x2a } else { 0x28 }, lba, write, 512)
}
fn execute(d: &mut Disk, opcode: u8, lba: u32, write: bool, len: u32) -> Res {
    let mut cdb = [0; 10];
    cdb[0] = opcode;
    cdb[2..6].copy_from_slice(&lba.to_be_bytes());
    cdb[8] = u8::from(opcode != 0x25);
    virtio_scsi::submit(d, &cdb, write, len)
}
