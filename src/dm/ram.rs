//! RAM uclass rules shared by OCRAM discovery and the full driver model.
use super::early::{Kind, Model};
use crate::fdt::{Node, Region};

pub(super) fn matches(n: Node) -> bool {
    n.text("device_type") == Some("memory")
}

pub(super) fn root_bank(n: Node) -> Result<Region, &'static str> {
    if n.depth != 1 {
        return Err("early ram topology");
    }
    n.reg(0)
}

impl Model<'_> {
    pub fn ram(&self) -> Result<Region, &'static str> {
        let mut bank = None;
        self.ordered(|kind, node| {
            if kind == Kind::Ram && bank.replace(root_bank(node)?).is_some() {
                return Err("early ram topology");
            }
            Ok(())
        })?;
        bank.ok_or("early ram missing")
    }
}
