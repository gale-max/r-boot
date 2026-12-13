//! ext4-view provides a no_std reader, backed by this partition only.
use super::*;
use alloc::boxed::Box;
use ext4_view::{Ext4, Ext4Read};
#[derive(Debug)]
struct Io(&'static str);
impl core::fmt::Display for Io {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.write_str(self.0)
    }
}
impl core::error::Error for Io {}
impl Ext4Read for Volume {
    fn read(
        &mut self,
        start: u64,
        dst: &mut [u8],
    ) -> core::result::Result<(), Box<dyn core::error::Error + Send + Sync>> {
        self.read_at(start, dst).map_err(|e| Box::new(Io(e)) as _)
    }
}
fn err(e: ext4_view::Ext4Error) -> &'static str {
    say!("ext4: {}", e);
    "ext4 access"
}
pub fn mount(v: Volume) -> Result<Ext4> {
    Ext4::load(Box::new(v)).map_err(err)
}
impl FileSystem for Ext4 {
    fn list(&mut self, path: &str) -> Result<()> {
        for entry in self.read_dir(path).map_err(err)? {
            let e = entry.map_err(err)?;
            let meta = e.metadata().map_err(err)?;
            say!(
                "{} {:10} {}",
                if meta.is_dir() { "d" } else { "-" },
                meta.len(),
                e.file_name().display()
            );
        }
        Ok(())
    }
    fn len(&mut self, path: &str) -> Result<usize> {
        let meta = self.metadata(path).map_err(err)?;
        if meta.is_dir() {
            return Err("directory");
        }
        Ok(meta.len() as usize)
    }
    fn read(&mut self, path: &str, mut out: &mut [u8]) -> Result<()> {
        let mut file = self.open(path).map_err(err)?;
        while !out.is_empty() {
            let n = file.read_bytes(out).map_err(err)?;
            if n == 0 {
                return Err("short ext4 file");
            }
            out = &mut out[n..]
        }
        Ok(())
    }
}
