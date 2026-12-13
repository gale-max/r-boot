//! Bounded, allocation-free FDT v17 reader. Borrow strings directly from the boot blob.
type Result<T> = core::result::Result<T, &'static str>;
pub fn cell(b: &[u8], off: usize) -> Result<usize> {
    let v = b.get(off..off + 4).ok_or("FDT cell")?;
    Ok(u32::from_be_bytes([v[0], v[1], v[2], v[3]]) as usize)
}
pub fn number(b: &[u8], n: usize) -> Result<usize> {
    match n {
        1 => cell(b, 0),
        2 => Ok(cell(b, 0)? << 32 | cell(b, 4)?),
        _ => Err("FDT cell width"),
    }
}
fn string(b: &[u8]) -> Result<&str> {
    let end = b.iter().position(|x| *x == 0).ok_or("FDT string")?;
    core::str::from_utf8(&b[..end]).map_err(|_| "FDT UTF8")
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Region {
    pub base: usize,
    pub size: usize,
}
impl Region {
    pub fn contains(self, p: usize, n: usize) -> bool {
        p >= self.base && n <= self.size && p - self.base <= self.size - n
    }
}
#[derive(Clone, Copy)]
pub struct Node<'a> {
    pub name: &'a str,
    pub depth: usize,
    pub insert: usize,
    props: &'a [u8],
    strings: &'a [u8],
    pub ac: usize,
    pub sc: usize,
    pub enabled: bool,
}
impl<'a> Node<'a> {
    pub fn prop(&self, key: &str) -> Option<&'a [u8]> {
        let mut p = self.props;
        while !p.is_empty() {
            if cell(p, 0).ok()? == 4 {
                p = &p[4..];
                continue;
            }
            let n = cell(p, 4).ok()?;
            let off = cell(p, 8).ok()?;
            if string(self.strings.get(off..)?).ok()? == key {
                return p.get(12..12 + n);
            }
            p = p.get(12 + align(n)..)?;
        }
        None
    }
    pub fn text(&self, key: &str) -> Option<&'a str> {
        string(self.prop(key)?).ok()
    }
    pub fn width(&self, key: &str, default: usize) -> Result<usize> {
        match self.prop(key) {
            Some(b) => cell(b, 0),
            None => Ok(default),
        }
    }
    pub fn reg(&self, i: usize) -> Result<Region> {
        if !(1..=2).contains(&self.ac) || !(1..=2).contains(&self.sc) {
            return Err("reg cells");
        }
        let stride = 4 * (self.ac + self.sc);
        let b = self
            .prop("reg")
            .and_then(|b| b.get(stride * i..))
            .ok_or("reg missing")?;
        let base = number(b, self.ac)?;
        let size = number(b.get(4 * self.ac..).ok_or("reg size")?, self.sc)?;
        if size == 0 || base.checked_add(size).is_none() {
            return Err("reg extent");
        }
        Ok(Region { base, size })
    }
}
fn align(n: usize) -> usize {
    (n + 3) & !3
}
pub const DEPTH: usize = 24;
pub struct Tree<'a> {
    data: &'a [u8],
    strings: &'a [u8],
    start: usize,
}
impl<'a> Tree<'a> {
    pub fn parse(b: &'a [u8]) -> Result<Self> {
        if cell(b, 0)? != 0xd00dfeed || cell(b, 20)? < 17 || cell(b, 24)? > 17 {
            return Err("FDT header");
        }
        let b = b.get(..cell(b, 4)?).ok_or("FDT size")?;
        let start = cell(b, 8)?;
        let s = cell(b, 12)?;
        let end = start + cell(b, 36)?;
        if start < 40 || start % 4 != 0 || end > s {
            return Err("FDT layout");
        }
        Ok(Self {
            start,
            data: b.get(start..end).ok_or("FDT structure")?,
            strings: b.get(s..s + cell(b, 32)?).ok_or("FDT strings")?,
        })
    }
    pub fn walk(&self, mut visit: impl FnMut(Node<'a>) -> Result<()>) -> Result<()> {
        let mut stack = [(2, 1, true); DEPTH + 1];
        let mut depth = 0;
        let mut i = 0;
        let mut root = false;
        let b = self.data;
        loop {
            let token = cell(b, i)?;
            i += 4;
            match token {
                1 => {
                    if depth >= DEPTH || depth == 0 && root {
                        return Err("FDT nesting");
                    }
                    root = true;
                    let name = string(&b[i..])?;
                    i += align(name.len() + 1);
                    let start = i;
                    loop {
                        match cell(b, i)? {
                            3 => {
                                let n = cell(b, i + 4)?;
                                let off = cell(b, i + 8)?;
                                string(self.strings.get(off..).ok_or("FDT key")?)?;
                                i += 12 + align(n);
                            }
                            4 => i += 4,
                            _ => break,
                        }
                    }
                    let (ac, sc, parent) = stack[depth];
                    let mut node = Node {
                        name,
                        depth,
                        insert: self.start + start,
                        props: &b[start..i],
                        strings: self.strings,
                        ac,
                        sc,
                        enabled: parent,
                    };
                    node.enabled &= match node.prop("status") {
                        None => true,
                        Some(status) => matches!(string(status)?, "ok" | "okay"),
                    };
                    stack[depth + 1] = (
                        node.width("#address-cells", 2)?,
                        node.width("#size-cells", 1)?,
                        node.enabled,
                    );
                    visit(node)?;
                    depth += 1;
                }
                2 if depth > 0 => depth -= 1,
                4 => {}
                9 if depth == 0 && root => return Ok(()),
                _ => return Err("FDT token"),
            }
        }
    }
}
