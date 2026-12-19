//! Snapshot UEFI-managed PCI and graphics devices before ExitBootServices.
//! Firmware protocols are never called after handoff, and no PCI configuration
//! writes, option-ROM flashing, bus-mastering changes or GPU MMIO are performed.
use bedrock::hardware::{Display, GraphicsProbe, Inventory, PciDevice};
use core::{ffi::c_void, fmt::Write, mem};
use crate::{serial::Serial, uefi::{self, Guid, Status, SystemTable, SUCCESS}};

const PCI_IO: Guid = Guid(0x4cf5b200,0x68b8,0x4ca5,[0x9e,0xec,0xb2,0x3e,0x3f,0x50,0x02,0x9a]);
const GOP: Guid = Guid(0x9042a9de,0x23dc,0x4a38,[0x96,0xfb,0x7a,0xde,0xd0,0x80,0x51,0x6a]);

type PciRead = unsafe extern "efiapi" fn(*mut PciIo, u32, u32, usize, *mut c_void) -> Status;
type GetLocation = unsafe extern "efiapi" fn(*mut PciIo, *mut usize, *mut usize, *mut usize, *mut usize) -> Status;
#[repr(C)]
struct PciIo {
    before_config: [usize; 6],
    config_read: PciRead,
    before_location: [usize; 7],
    get_location: GetLocation,
}
const _: () = {
    assert!(mem::offset_of!(PciIo, config_read) == 48);
    assert!(mem::offset_of!(PciIo, get_location) == 112);
};

#[repr(C)]
#[derive(Clone, Copy)]
struct BltPixel { blue: u8, green: u8, red: u8, reserved: u8 }
impl BltPixel {
    fn rgb_eq(self, other: Self) -> bool {
        self.red == other.red && self.green == other.green && self.blue == other.blue
    }
}
type Blt = unsafe extern "efiapi" fn(
    *mut GraphicsOutput, *mut BltPixel, u32, usize, usize, usize, usize, usize, usize, usize
) -> Status;
#[repr(C)]
struct GraphicsOutput { query_mode: usize, set_mode: usize, blt: Blt, mode: *const GopMode }
#[repr(C)]
struct GopMode {
    max_mode: u32, mode: u32, info: *const GopInfo, size_of_info: usize,
    framebuffer_base: u64, framebuffer_size: usize,
}
#[repr(C)]
struct GopInfo {
    version: u32, width: u32, height: u32, pixel_format: u32,
    pixel_masks: [u32; 4], pixels_per_scanline: u32,
}
const _: () = {
    assert!(mem::size_of::<BltPixel>() == 4);
    assert!(mem::size_of::<GopInfo>() == 36);
    assert!(mem::offset_of!(GraphicsOutput, mode) == 24);
    assert!(mem::offset_of!(GopMode, framebuffer_base) == 24);
};

pub unsafe fn survey(table: *mut SystemTable) -> Inventory {
    let mut inventory = Inventory::new();
    let outcome = uefi::visit_protocols(table, &PCI_IO, |raw| {
        let pci: *mut PciIo = raw.cast();
        let (mut segment,mut bus,mut device,mut function) = (0usize,0usize,0usize,0usize);
        let mut header = [0u32;16];
        // Width=2 (EfiPciIoWidthUint32), PCI config header only.
        let location = ((*pci).get_location)(pci,&mut segment,&mut bus,&mut device,&mut function);
        let status = ((*pci).config_read)(pci,2,0,header.len(),header.as_mut_ptr().cast());
        if location == SUCCESS && status == SUCCESS {
            if let Some(d) = PciDevice::from_header(segment,bus,device,function,&header) {
                inventory.add(d);
                return;
            }
        }
        inventory.read_errors += 1;
    });
    if let Ok((handles,errors)) = outcome {
        inventory.pci_available = true;
        inventory.total_handles = handles;
        inventory.read_errors += errors;
    }
    inventory.display = uefi::console_protocol(table,&GOP).and_then(|raw| {
        let output: *mut GraphicsOutput = raw.cast();
        let mode = (*output).mode.as_ref()?;
        if mode.mode >= mode.max_mode || mode.size_of_info < mem::size_of::<GopInfo>() {
            return None;
        }
        let info = mode.info.as_ref()?;
        let probe = if info.width != 0 && info.height != 0 {
            probe_pixel(output)
        } else { GraphicsProbe::Unsupported };
        Some(Display {
            width: info.width, height: info.height, stride: info.pixels_per_scanline,
            format: info.pixel_format, framebuffer_base: mode.framebuffer_base,
            framebuffer_size: mode.framebuffer_size, probe,
        })
    });
    inventory
}

/// Prove that the current firmware GOP can draw and read pixels. Only one
/// pixel is touched, and its original color is restored before returning.
unsafe fn probe_pixel(gop: *mut GraphicsOutput) -> GraphicsProbe {
    let blt = (*gop).blt;
    let mut original = BltPixel { blue:0, green:0, red:0, reserved:0 };
    // EfiBltVideoToBltBuffer (1).
    if blt(gop,&mut original,1,0,0,0,0,1,1,0) != SUCCESS {
        return GraphicsProbe::Unsupported;
    }
    let mut test = BltPixel { blue: original.blue ^ 255, green: original.green ^ 255,
        red: original.red ^ 255, reserved: 0 };
    let write = blt(gop,&mut test,0,0,0,0,0,1,1,0);
    let mut observed = original;
    let read = blt(gop,&mut observed,1,0,0,0,0,1,1,0);
    // Restore even if either probe transaction returns an error.
    let restore = blt(gop,&mut original,2,0,0,0,0,1,1,0);
    if restore != SUCCESS { return GraphicsProbe::RestoreFailed; }
    let mut restored = test;
    if blt(gop,&mut restored,1,0,0,0,0,1,1,0) != SUCCESS || !restored.rgb_eq(original) {
        return GraphicsProbe::RestoreFailed;
    }
    if write == SUCCESS && read == SUCCESS && observed.rgb_eq(test) {
        GraphicsProbe::Passed
    } else { GraphicsProbe::Failed }
}

pub fn summary(uart: &mut Serial, hw: &Inventory) {
    let _ = writeln!(uart, "OK hardware pci={} devices={} handles={} errors={} display={} accelerators={}",
        if hw.pci_available {"uefi-pci-io"} else {"unavailable"},
        hw.devices().len(), hw.total_handles, hw.read_errors,
        if hw.display.is_some() {"uefi-gop"} else {"unavailable"},
        hw.accelerators().count());
}
pub fn display(uart: &mut Serial, hw: &Inventory) {
    if let Some(d) = hw.display {
        let _ = writeln!(uart, "OK display=uefi-gop resolution={}x{} stride={} format={} framebuffer={:#x} bytes={} blt-probe={}",
            d.width,d.height,d.stride,d.format_name(),d.framebuffer_base,d.framebuffer_size,d.probe.name());
    } else {
        let _ = writeln!(uart, "OK display=unavailable blt-probe={}", GraphicsProbe::NotAvailable.name());
    }
}
pub fn devices(uart: &mut Serial, hw: &Inventory, accelerators_only: bool) {
    summary(uart,hw);
    for d in hw.devices() {
        if accelerators_only && !d.is_accelerator() { continue; }
        let _ = writeln!(uart,
            "OK pci={:04x}:{:02x}:{:02x}.{} id={:04x}:{:04x} vendor={} kind={} class={:02x}{:02x}{:02x} bar0={:#010x} bar1={:#010x}",
            d.segment,d.bus,d.device,d.function,d.vendor_id,d.device_id,d.vendor(),d.kind(),
            d.class,d.subclass,d.interface,d.bars[0],d.bars[1]);
        if d.is_accelerator() {
            let _ = writeln!(uart, "OK accelerator-vendor={} compute=unavailable driver=not-implemented",d.vendor());
        }
    }
    if accelerators_only {
        display(uart,hw);
        let _ = writeln!(uart, "OK gpu-compute=unavailable reason=no-native-compute-driver");
    }
}
