//! Host-testable PCI inventory and capability classification.
//! Identification is not a claim that Bedrock implements the device's driver.

pub const MAX_PCI_DEVICES: usize = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PciDevice {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class: u8,
    pub subclass: u8,
    pub interface: u8,
    pub revision: u8,
    pub bars: [u32; 6],
}

impl PciDevice {
    /// Parse PCI header DWORDs already read from EFI_PCI_IO_PROTOCOL.
    /// Only type-zero endpoint BAR registers are copied. No size probing,
    /// configuration writes, DMA enable, or device MMIO occurs.
    pub fn from_header(segment: usize, bus: usize, device: usize, function: usize,
                       header: &[u32; 16]) -> Option<Self> {
        if segment > u16::MAX as usize || bus > 255 || device > 31 || function > 7 {
            return None;
        }
        let vendor_id = header[0] as u16;
        if vendor_id == 0xffff || vendor_id == 0 {
            return None;
        }
        let mut bars = [0u32; 6];
        if (header[3] >> 16) as u8 & 0x7f == 0 {
            bars.copy_from_slice(&header[4..10]);
        }
        Some(Self {
            segment: segment as u16, bus: bus as u8, device: device as u8,
            function: function as u8, vendor_id, device_id: (header[0] >> 16) as u16,
            class: (header[2] >> 24) as u8, subclass: (header[2] >> 16) as u8,
            interface: (header[2] >> 8) as u8, revision: header[2] as u8, bars,
        })
    }

    pub fn is_accelerator(self) -> bool { self.class == 0x03 || self.class == 0x12 }
    pub fn vendor(self) -> &'static str {
        match self.vendor_id {
            0x10de => "NVIDIA",
            0x1002 | 0x1022 => "AMD",
            0x8086 => "Intel",
            0x1af4 => "VirtIO",
            0x1234 => "QEMU",
            0x15ad => "VMware",
            0x1b36 => "Red-Hat-QEMU",
            0x1414 => "Microsoft",
            0x5143 | 0x17cb => "Qualcomm",
            0x13b5 => "Arm",
            0x106b => "Apple",
            0x1010 => "Imagination",
            0x14e4 => "Broadcom",
            0x10ec => "Realtek",
            0x144d => "Samsung",
            0x1b21 => "ASMedia",
            _ => "Unknown",
        }
    }
    pub fn kind(self) -> &'static str {
        match (self.class, self.subclass, self.interface) {
            (0x01, 0x01, _) => "IDE",
            (0x01, 0x06, 0x01) => "AHCI",
            (0x01, 0x08, 0x02) => "NVMe",
            (0x01, _, _) => "Storage",
            (0x02, 0x00, _) => "Ethernet",
            (0x02, _, _) => "Network",
            (0x03, 0x00, _) => "VGA",
            (0x03, 0x02, _) => "3D-GPU",
            (0x03, _, _) => "Display",
            (0x04, 0x03, _) => "HD-Audio",
            (0x04, _, _) => "Multimedia",
            (0x06, 0x00, _) => "Host-Bridge",
            (0x06, 0x04, _) => "PCI-Bridge",
            (0x06, _, _) => "Bridge",
            (0x0c, 0x03, 0x30) => "xHCI",
            (0x0c, 0x03, 0x20) => "EHCI",
            (0x0c, 0x03, 0x10) => "OHCI",
            (0x0c, 0x03, 0x00) => "UHCI",
            (0x0c, 0x03, _) => "USB",
            (0x0c, 0x05, _) => "SMBus",
            (0x12, _, _) => "Processing-Accelerator",
            _ => "Other",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicsProbe { NotAvailable, Unsupported, Passed, Failed, RestoreFailed }
impl GraphicsProbe {
    pub fn name(self) -> &'static str {
        match self {
            Self::NotAvailable => "unavailable",
            Self::Unsupported => "unsupported",
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::RestoreFailed => "restore-failed",
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Display {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: u32,
    pub framebuffer_base: u64,
    pub framebuffer_size: usize,
    pub probe: GraphicsProbe,
}
impl Display {
    pub fn format_name(self) -> &'static str {
        match self.format {
            0 => "RGBX8888", 1 => "BGRX8888", 2 => "BitMask", 3 => "BltOnly", _ => "Unknown",
        }
    }
}

pub struct Inventory {
    devices: [PciDevice; MAX_PCI_DEVICES],
    count: usize,
    pub total_handles: usize,
    pub read_errors: usize,
    pub pci_available: bool,
    pub display: Option<Display>,
}
impl Inventory {
    pub fn new() -> Self {
        Self { devices: [PciDevice::default(); MAX_PCI_DEVICES], count: 0,
            total_handles: 0, read_errors: 0, pci_available: false, display: None }
    }
    pub fn add(&mut self, dev: PciDevice) {
        if let Some(slot) = self.devices.get_mut(self.count) {
            *slot = dev;
            self.count += 1;
        }
    }
    pub fn devices(&self) -> &[PciDevice] { &self.devices[..self.count] }
    pub fn accelerators(&self) -> impl Iterator<Item=&PciDevice> {
        self.devices().iter().filter(|d| d.is_accelerator())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_vendors_and_device_classes() {
        for (vendor, name) in [(0x10de,"NVIDIA"), (0x1002,"AMD"), (0x8086,"Intel"), (0x1af4,"VirtIO")] {
            let mut header = [0; 16];
            header[0] = 0x1234_0000 | vendor;
            header[2] = 0x0302_0001;
            header[4] = 0x1020_0000;
            let d = PciDevice::from_header(2,1,3,0,&header).unwrap();
            assert_eq!(d.vendor(),name);
            assert_eq!(d.kind(),"3D-GPU");
            assert!(d.is_accelerator());
            assert_eq!(d.bars[0],0x1020_0000);
            assert_eq!(d.segment,2);
        }
    }
    #[test]
    fn storage_usb_bridge_classification_and_invalid_header() {
        let mut h = [0;16];
        h[0] = 0x0001_8086;
        for (class,kind) in [(0x0108_0200,"NVMe"),(0x0106_0100,"AHCI"),(0x0c03_3000,"xHCI"),(0x0604_0000,"PCI-Bridge")] {
            h[2] = class;
            assert_eq!(PciDevice::from_header(0,0,0,0,&h).unwrap().kind(),kind);
        }
        h[3] = 1 << 16; h[4] = 0xdead_beef;
        assert_eq!(PciDevice::from_header(0,0,0,0,&h).unwrap().bars,[0;6]);
        assert!(PciDevice::from_header(0,0,32,0,&h).is_none());
        h[0] = 0xffff;
        assert!(PciDevice::from_header(0,0,0,0,&h).is_none());
    }
    #[test]
    fn inventory_is_bounded() {
        let mut list = Inventory::new();
        for _ in 0..MAX_PCI_DEVICES+10 { list.add(PciDevice::default()); }
        assert_eq!(list.devices().len(),MAX_PCI_DEVICES);
    }
}
