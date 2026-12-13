//! No allocation or MMIO during discovery. Only explicitly tagged nodes participate.
use crate::fdt::{cell, Node, Region, Tree};
type Result<T> = core::result::Result<T, &'static str>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Ram,
    Serial,
    Clock,
    Reset,
    Gpio,
    Pinctrl,
    Regulator,
    Power,
    Syscon,
    Mmc,
    Spi,
    Other,
}
pub fn classify(n: Node) -> Kind {
    if n.text("device_type") == Some("memory") {
        return Kind::Ram;
    }
    for (key, kind) in [
        ("#clock-cells", Kind::Clock),
        ("#reset-cells", Kind::Reset),
        ("gpio-controller", Kind::Gpio),
        ("#power-domain-cells", Kind::Power),
        ("regulator-name", Kind::Regulator),
    ] {
        if n.prop(key).is_some() {
            return kind;
        }
    }
    for s in n.prop("compatible").unwrap_or_default().split(|&v| v == 0) {
        match s {
            b"fsl,imx8mp-ecspi" => return Kind::Spi,
            b"fsl,imx8mp-usdhc" => return Kind::Mmc,
            b"fixed-clock" => return Kind::Clock,
            b"syscon" => return Kind::Syscon,
            b"fsl,imx6q-uart" | b"arm,pl011" => return Kind::Serial,
            b"pinctrl-single" | b"fsl,imx8mp-iomuxc" => return Kind::Pinctrl,
            b"regulator-fixed" => return Kind::Regulator,
            _ => {}
        }
    }
    Kind::Other
}
const MAX: usize = 32;
pub struct Model<'a> {
    nodes: [Option<Node<'a>>; MAX],
    dependencies: [u32; MAX],
    len: usize,
}
impl<'a> Model<'a> {
    pub fn scan(tree: &Tree<'a>) -> Result<Self> {
        let mut m = Self {
            nodes: [None; MAX],
            dependencies: [0; MAX],
            len: 0,
        };
        let mut parents = [None; crate::fdt::DEPTH + 1];
        tree.walk(|n| {
            parents[n.depth + 1] = None;
            if !n.enabled || n.depth == 0 {
                return Ok(());
            }
            if !["bootph-all", "bootph-pre-ram"]
                .iter()
                .any(|k| n.prop(k).is_some())
            {
                return Ok(());
            }
            if m.len == MAX {
                return Err("early capacity");
            }
            if n.depth > 1 {
                let parent = parents[n.depth].ok_or("early parent")?;
                m.dependencies[m.len] |= 1u32 << parent;
            }
            if let Some(p) = n.prop("phandle") {
                let id = cell(p, 0)?;
                if p.len() != 4 || id == 0 || id == u32::MAX as usize || m.lookup(id).is_some() {
                    return Err("early phandle");
                }
            }
            parents[n.depth + 1] = Some(m.len);
            m.nodes[m.len] = Some(n);
            m.len += 1;
            Ok(())
        })?;
        for i in 0..m.len {
            let node = m.nodes[i].unwrap();
            for (key, width) in [
                ("clocks", "#clock-cells"),
                ("resets", "#reset-cells"),
                ("power-domains", "#power-domain-cells"),
                ("gpios", "#gpio-cells"),
                ("enable-gpios", "#gpio-cells"),
                ("pinctrl-0", ""),
                ("vdd-supply", ""),
                ("vin-supply", ""),
                ("syscon", ""),
            ] {
                let Some(mut data) = node.prop(key) else {
                    continue;
                };
                if data.is_empty() {
                    return Err("early empty reference");
                }
                while !data.is_empty() {
                    let j = m.lookup(cell(data, 0)?).ok_or("early provider")?;
                    let provider = m.nodes[j].unwrap();
                    let args = if width.is_empty() {
                        0
                    } else {
                        cell(provider.prop(width).ok_or("early provider cells")?, 0)?
                    };
                    if args > 8 {
                        return Err("early cells");
                    }
                    data = data.get((1 + args) * 4..).ok_or("early arguments")?;
                    m.dependencies[i] |= 1 << j;
                }
            }
        }
        m.ordered(|_, _| Ok(()))?;
        Ok(m)
    }
    fn lookup(&self, id: usize) -> Option<usize> {
        self.nodes[..self.len].iter().position(|n| {
            n.and_then(|n| n.prop("phandle"))
                .and_then(|p| cell(p, 0).ok())
                == Some(id)
        })
    }
    pub fn ordered(&self, mut visit: impl FnMut(Kind, Node<'a>) -> Result<()>) -> Result<usize> {
        let mut done = 0u32;
        for _ in 0..self.len {
            let i = (0..self.len)
                .find(|i| done & (1 << i) == 0 && self.dependencies[*i] & !done == 0)
                .ok_or("early dependency cycle")?;
            let n = self.nodes[i].unwrap();
            visit(classify(n), n)?;
            done |= 1 << i;
        }
        Ok(self.len)
    }
    pub fn ram(&self) -> Result<Region> {
        let mut bank = None;
        self.ordered(|k, n| {
            if k == Kind::Ram {
                if n.depth != 1 || bank.is_some() {
                    return Err("early ram topology");
                }
                bank = Some(n.reg(0)?);
            }
            Ok(())
        })?;
        bank.ok_or("early ram missing")
    }
}
