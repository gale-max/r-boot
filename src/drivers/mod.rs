pub mod block;
pub mod cfi;
pub mod eth;
pub mod i2c;
pub mod mdio;
pub mod mmc;
pub mod mtd;
pub mod nvme;
pub mod pci;
pub mod phy;
pub mod scsi;
mod sdhci;
#[cfg(CONFIG_USB_STORAGE)]
pub mod usb;
pub mod virtio_blk;
mod virtio_scsi;
use crate::dm::{Class, Driver, Match, Ops};
use Class::*;
use Match::*;
// Protocol-specific operations are registered here, not in the command parser.
pub static RAM: Driver = Driver {
    name: "ram",
    class: Ram,
    id: Child,
    ops: Ops::Ram,
};
pub static MDIO: Driver = Driver {
    name: "e1000_mdio",
    class: Mdio,
    id: Child,
    ops: Ops::Mdio(mdio::Bus::e1000),
};
pub static PHY: Driver = Driver {
    name: "genphy",
    class: Phy,
    id: Child,
    ops: Ops::Phy,
};
pub static DRIVERS: &[Driver] = &[
    Driver {
        name: "simple_bus",
        class: Bus,
        id: Of("simple-bus"),
        ops: Ops::Bus,
    },
    #[cfg(imx8mp)]
    Driver {
        name: "imx_uart",
        class: Serial,
        id: Of("fsl,imx6q-uart"),
        ops: Ops::Serial,
    },
    Driver {
        name: "pl011",
        class: Serial,
        id: Of("arm,pl011"),
        ops: Ops::Serial,
    },
    Driver {
        name: "cfi",
        class: Mtd,
        id: Of("cfi-flash"),
        ops: Ops::Mtd(&cfi::OPS),
    },
    Driver {
        name: "pci_ecam",
        class: Pci,
        id: Of("pci-host-ecam-generic"),
        ops: Ops::Ecam,
    },
    Driver {
        name: "virtio_mmio",
        class: Transport,
        id: Of("virtio,mmio"),
        ops: Ops::Virtio,
    },
    Driver {
        name: "vblk",
        class: Block,
        id: VirtioId(2),
        ops: Ops::Block(virtio_blk::open),
    },
    Driver {
        name: "i6300esb",
        class: Watchdog,
        id: PciId(0x25ab8086),
        ops: Ops::Watchdog,
    },
    Driver {
        name: "scsi",
        class: Block,
        id: VirtioId(8),
        ops: Ops::Block(scsi::open),
    },
    #[cfg(CONFIG_USB_STORAGE)]
    Driver {
        name: "usb",
        class: Block,
        id: PciClass(0x0c0330, 0xffffff),
        ops: Ops::Block(usb::open),
    },
    Driver {
        name: "nvme",
        class: Block,
        id: PciClass(0x010802, 0xffffff),
        ops: Ops::Block(nvme::open),
    },
    Driver {
        name: "mmc",
        class: Block,
        id: PciClass(0x080500, 0xfffffe),
        ops: Ops::Block(mmc::open),
    },
    Driver {
        name: "e1000",
        class: Ethernet,
        id: PciId(0x100e8086),
        ops: Ops::Ethernet {
            open: eth::Nic::open,
        },
    },
    Driver {
        name: "radeon_ddc",
        class: I2c,
        id: PciId(0x51591002),
        ops: Ops::I2c {
            bar: 2,
            read: i2c::read,
        },
    },
];

pub mod spi;
