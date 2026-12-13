//! Command catalogue, serial line editing and the monitor's bounded script runner.
use crate::{hw::*, say, Res};
use alloc::vec::Vec;
use core::str::from_utf8;
struct Command {
    kind: Kind,
    names: &'static str,
    usage: &'static str,
    subs: &'static str,
}
macro_rules! register{
    ($($id:ident,$names:literal,$usage:literal,$subs:literal;)+)=>{
        #[derive(Clone,Copy,PartialEq)]
        pub enum Kind{$($id,)+}
        static COMMANDS:&[Command]=&[$(Command{kind:Kind::$id,names:$names,usage:$usage,subs:$subs},)+];
    }
}
register! {
    Help,"help ?","[command]","";
    Bool,"true false","","";
    Test,"test [","expression","";
    Secure,"secureboot","status | update/append PK/KEK/db/dbx addr size","status update append";
    History,"history","[clear]","clear";
    Run,"run","variable ...","";
    Source,"source","addr [hex-length]","";
    Echo,"echo","[text]","";
    Setenv,"setenv","key [value]","";
    Printenv,"printenv","[key]","";
    Saveenv,"saveenv","","";
    Boot,"boot bootmenu","[index|show [seconds]]","show";
    Pxe,"pxe","get [server:path]|boot [label]|list","get boot list";
    Bootflow,"bootflow","scan [-lb] [device] | list | select index | info | boot","scan list select info boot";
    Bootdev,"bootdev","list","list";
    Bootmeth,"bootmeth","list","list";
    Efi,"bootefi","addr [size [initrd:size]]","";
    Booti,"booti","[Image [initrd:size|- [dtb]]]","";
    Bootm,"bootm","addr size [dtb]","";
    Disk,"diskboot","interface dev:part [Image [initrd|-]]","nvme scsi mmc vblk usb";
    Part,"part","list|uuid|start|size|name interface device[:part] [key]","list uuid start size name";
    Load,"load fatload ext4load","interface dev:part addr path","nvme scsi mmc vblk usb";
    Write,"save fatwrite ext4write","interface dev:part addr path size","nvme scsi mmc vblk usb";
    File,"fstype ls size fatls ext4ls","interface dev:part [path]","nvme scsi mmc vblk usb";
    Fdt,"fdt","addr|header|list|print|get|mknode|set|rm|apply|export|reset","addr header list print get mknode set rm apply export reset";
    System,"system","status|install addr len|boot|rollback version|cancel","status install boot rollback cancel";
    Ab,"ab","status|install addr len|confirm|rollback|reset","status install confirm rollback reset";
    Recovery,"recovery","","";
    Dm,"dm","tree|uclass|drivers|probe ID|remove ID|rescan","tree uclass drivers probe remove rescan";
    Pci,"pci","","";
    Mmu,"mmu","[translate addr]","translate";
    Cache,"cache","[flush addr len]","flush";
    Lmb,"lmb","list|reserve|alloc|free","list reserve alloc free";
    Memtest,"memtest","","";
    Meminfo,"meminfo","","";
    Dump,"md md.b","addr [bytes]","";
    Crc,"crc32","addr bytes","";
    Mtd,"mtd","list|erase|read|write|part|pread|pwrite|pupdate|perase","list erase read write part pread pwrite pupdate perase";
 Spi,"sf nand","sandbox|attach|detach|probe|info|read|write|update|erase|bad|markbad","sandbox attach detach probe info read write update erase bad markbad";
    Flinfo,"flinfo","","";
    Erase,"erase","offset","";
    Usb,"usb","start|reset|rescan|tree|storage|info|read|write","start reset rescan tree storage info read write";
    Io,"blk nvme scsi mmc vblk","info|read|write addr lba [count]","info read write";
    Flash,"flash","read|write addr offset bytes","read write";
    I2c,"i2c","read chip off len addr","read";
    Phy,"phy","","";
    Mdio,"mdio mii","read|write phy reg [value]","read write";
    Dhcp,"dhcp","","";
    Network,"http tftp","addr url|[ip:]file","";
    Reset,"reset","[list]","list";
    Diagnostics,"ddr","info|training","info training";
    DiagnosticsResources,"clk regulator gpio pinctrl power syscon","list","list";
    Trace,"boottrace","show|early","show early";
}
fn enabled(n: &str) -> bool {
    (n != "bootefi" || cfg!(CONFIG_EFI_LOADER)) && (n != "usb" || cfg!(CONFIG_USB_STORAGE))
}
fn lookup(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| {
        c.names
            .split_ascii_whitespace()
            .any(|n| n == name && enabled(n))
    })
}
pub fn kind(name: &str) -> Result<Kind, &'static str> {
    lookup(name).map(|c| c.kind).ok_or("unknown command")
}
pub fn help(name: Option<&str>) -> Res {
    let mut found = false;
    for c in COMMANDS {
        for n in c.names.split_ascii_whitespace() {
            if enabled(n) && name.is_none_or(|s| s == n) {
                say!("{} {}", n, c.usage);
                found = true
            }
        }
    }
    if !found {
        return Err("unknown command");
    }
    Ok(())
}
const COUNT: usize = {
    let s = env!("HISTORY_SIZE").as_bytes();
    if s.len() == 1 {
        (s[0] - 48) as usize
    } else {
        ((s[0] - 48) * 10 + s[1] - 48) as usize
    }
};
const WIDTH: usize = 512;
#[derive(Clone, Copy)]
pub struct Line {
    cursor: usize,
    buf: [u8; WIDTH],
    len: usize,
}
const EMPTY: Line = Line {
    cursor: 0,
    buf: [0; WIDTH],
    len: 0,
};
impl Line {
    pub fn text(&self) -> &str {
        from_utf8(&self.buf[..self.len]).unwrap()
    }
    fn go(&mut self, pos: usize) {
        while self.cursor > pos {
            put(8);
            self.cursor -= 1
        }
        while self.cursor < pos.min(self.len) {
            put(self.buf[self.cursor]);
            self.cursor += 1
        }
    }
    fn push(&mut self, b: u8) {
        if self.len == WIDTH {
            return;
        }
        let i = self.cursor;
        self.buf.copy_within(i..self.len, i + 1);
        self.buf[i] = b;
        self.len += 1;
        self.go(self.len);
        self.go(i + 1)
    }
    fn delete(&mut self) {
        if self.cursor == self.len {
            return;
        }
        let i = self.cursor;
        self.buf.copy_within(i + 1..self.len, i);
        self.len -= 1;
        self.go(self.len);
        put(32);
        put(8);
        self.go(i)
    }
    fn back(&mut self) {
        if self.cursor != 0 {
            self.go(self.cursor - 1);
            self.delete()
        }
    }
    fn replace(&mut self, to: Line) {
        self.go(self.len);
        while self.len > 0 {
            self.back()
        }
        *self = to;
        self.cursor = 0;
        self.go(self.len)
    }
    fn complete(&mut self) {
        self.go(self.len);
        let text = self.text();
        let (options, prefix): (Vec<&str>, &str) = if let Some((name, tail)) = text.split_once(' ')
        {
            if tail.contains(' ') {
                return;
            }
            let Some(c) = lookup(name.split(':').next().unwrap()) else {
                return;
            };
            (
                c.subs
                    .split_ascii_whitespace()
                    .filter(|x| enabled(x) && x.starts_with(tail))
                    .collect(),
                tail,
            )
        } else {
            (
                COMMANDS
                    .iter()
                    .flat_map(|c| c.names.split_ascii_whitespace())
                    .filter(|x| enabled(x) && x.starts_with(text))
                    .collect(),
                text,
            )
        };
        let Some(first) = options.first() else {
            put(7);
            return;
        };
        let mut n = prefix.len();
        let start = n;
        while n < first.len()
            && options
                .iter()
                .all(|s| s.as_bytes().get(n) == first.as_bytes().get(n))
        {
            n += 1
        }
        if options.len() > 1 && n == start {
            say!();
            say!("{}", options.join("  "));
            for b in b"=> ".iter().chain(text.as_bytes()) {
                put(*b)
            }
        }
        for &c in &first.as_bytes()[start..n] {
            self.push(c)
        }
        if options.len() == 1 {
            self.push(32)
        }
    }
}
pub struct History {
    lines: [Line; COUNT],
    count: usize,
    skip_lf: bool,
}
impl History {
    pub fn new() -> Self {
        Self {
            lines: [EMPTY; COUNT],
            count: 0,
            skip_lf: false,
        }
    }
    pub fn show(&mut self, action: Option<&str>) -> Res {
        match action {
            Some("clear") => {
                self.lines.fill(EMPTY);
                self.count = 0
            }
            None => {
                for i in 0..self.count {
                    say!("{} {}", i + 1, self.lines[i].text())
                }
            }
            _ => return Err("history [clear]"),
        }
        Ok(())
    }
    pub fn prompt(&mut self) -> Result<Line, &'static str> {
        for &c in b"=> " {
            put(c)
        }
        let (mut line, mut draft) = (EMPTY, EMPTY);
        let mut pos = self.count;
        let mut esc = 0;
        let mut full = false;
        loop {
            while !rx_ready() {}
            let c = receive();
            let skip = core::mem::take(&mut self.skip_lf);
            if c == 10 && skip {
                continue;
            }
            if c == 3 {
                say!("^C");
                return Ok(EMPTY);
            }
            if esc != 0 && !matches!(c, 10 | 13) {
                match (esc, c) {
                    (1, b'[' | b'O') => {
                        esc = 2;
                        continue;
                    }
                    (2, b'D') if cfg!(CONFIG_CMDLINE_EDITING) => {
                        line.go(line.cursor.saturating_sub(1))
                    }
                    (2, b'C') if cfg!(CONFIG_CMDLINE_EDITING) => line.go(line.cursor + 1),
                    (2, b'H') if cfg!(CONFIG_CMDLINE_EDITING) => line.go(0),
                    (2, b'F') if cfg!(CONFIG_CMDLINE_EDITING) => line.go(line.len),
                    (2, n @ (b'1' | b'3' | b'4' | b'7' | b'8')) if cfg!(CONFIG_CMDLINE_EDITING) => {
                        esc = n;
                        continue;
                    }
                    (b'3', b'~') => line.delete(),
                    (b'1' | b'7', b'~') => line.go(0),
                    (b'4' | b'8', b'~') => line.go(line.len),
                    (2, b'A') if pos > 0 => {
                        if pos == self.count {
                            draft = line
                        }
                        pos -= 1;
                        line.replace(self.lines[pos]);
                    }
                    (2, b'B') if pos < self.count => {
                        pos += 1;
                        line.replace(if pos == self.count {
                            draft
                        } else {
                            self.lines[pos]
                        })
                    }
                    _ => {}
                }
                esc = 0;
                continue;
            }
            match c {
                27 => esc = 1,
                1 if cfg!(CONFIG_CMDLINE_EDITING) => line.go(0),
                5 if cfg!(CONFIG_CMDLINE_EDITING) => line.go(line.len),
                2 if cfg!(CONFIG_CMDLINE_EDITING) => line.go(line.cursor.saturating_sub(1)),
                6 if cfg!(CONFIG_CMDLINE_EDITING) => line.go(line.cursor + 1),
                4 if cfg!(CONFIG_CMDLINE_EDITING) => line.delete(),
                11 if cfg!(CONFIG_CMDLINE_EDITING) => {
                    while line.cursor < line.len {
                        line.delete()
                    }
                }
                23 if cfg!(CONFIG_CMDLINE_EDITING) => {
                    while line.cursor != 0 && line.buf[line.cursor - 1] == 32 {
                        line.back()
                    }
                    while line.cursor != 0 && line.buf[line.cursor - 1] != 32 {
                        line.back()
                    }
                }
                9 => line.complete(),
                8 | 127 => line.back(),
                21 => {
                    line.replace(EMPTY);
                    full = false
                }
                10 | 13 => {
                    self.skip_lf = c == 13;
                    say!();
                    break;
                }
                32..=126 if line.len == WIDTH => full = true,
                32..=126 => line.push(c),
                _ => {}
            }
        }
        if full {
            return Err("command too long");
        }
        if !line.text().trim().is_empty()
            && (self.count == 0 || self.lines[self.count - 1].text() != line.text())
        {
            if self.count == COUNT {
                self.lines.rotate_left(1);
                self.count -= 1
            }
            self.lines[self.count] = line;
            self.count += 1
        }
        Ok(line)
    }
}
