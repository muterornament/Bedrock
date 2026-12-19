//! Minimal post-handoff status panel; no firmware calls after ExitBootServices.
//! Only known 32-bit linear framebuffer formats are supported.
use bedrock::hardware::{Display, GraphicsProbe};
use core::ptr;

fn glyph(c: u8) -> [u8;7] {
    match c {
        b'A'=>[14,17,17,31,17,17,17], b'B'=>[30,17,17,30,17,17,30],
        b'C'=>[14,17,16,16,16,17,14], b'D'=>[30,17,17,17,17,17,30],
        b'E'=>[31,16,16,30,16,16,31], b'F'=>[31,16,16,30,16,16,16],
        b'G'=>[14,17,16,23,17,17,14], b'H'=>[17,17,17,31,17,17,17],
        b'I'=>[31,4,4,4,4,4,31], b'J'=>[7,2,2,2,18,18,12],
        b'K'=>[17,18,20,24,20,18,17], b'L'=>[16,16,16,16,16,16,31],
        b'M'=>[17,27,21,21,17,17,17], b'N'=>[17,25,21,19,17,17,17],
        b'O'=>[14,17,17,17,17,17,14], b'P'=>[30,17,17,30,16,16,16],
        b'Q'=>[14,17,17,17,21,18,13], b'R'=>[30,17,17,30,20,18,17],
        b'S'=>[15,16,16,14,1,1,30], b'T'=>[31,4,4,4,4,4,4],
        b'U'=>[17,17,17,17,17,17,14], b'V'=>[17,17,17,17,17,10,4],
        b'W'=>[17,17,17,21,21,21,10], b'X'=>[17,17,10,4,10,17,17],
        b'Y'=>[17,17,10,4,4,4,4], b'Z'=>[31,1,2,4,8,16,31],
        b'2'=>[14,17,1,2,4,8,31], b'4'=>[2,6,10,18,31,2,2],
        b'+'=>[0,4,4,31,4,4,0], b'='=>[0,0,31,0,31,0,0],
        _=>[0;7],
    }
}

struct Surface { base: *mut u32, w: usize, h: usize, stride: usize, format: u32 }
impl Surface {
    fn new(d: Display) -> Option<Self> {
        let (w,h,stride) = (d.width as usize,d.height as usize,d.stride as usize);
        let base = usize::try_from(d.framebuffer_base).ok()?;
        let bytes = stride.checked_mul(h)?.checked_mul(4)?;
        if d.probe != GraphicsProbe::Passed || !matches!(d.format,0|1)
            || base == 0 || base % 4 != 0 || w < 320 || h < 180 || stride < w
            || bytes > d.framebuffer_size || base.checked_add(bytes).is_none() { return None; }
        Some(Self {base: base as *mut u32,w,h,stride,format:d.format})
    }
    fn color(&self, r:u8,g:u8,b:u8) -> u32 {
        if self.format == 0 { u32::from_le_bytes([r,g,b,0]) }
        else {u32::from_le_bytes([b,g,r,0])}
    }
    unsafe fn rect(&mut self,x:usize,y:usize,w:usize,h:usize,color:u32) {
        for yy in y.min(self.h)..y.saturating_add(h).min(self.h) {
            for xx in x.min(self.w)..x.saturating_add(w).min(self.w) {
                ptr::write_volatile(self.base.add(yy*self.stride+xx),color);
            }
        }
    }
    unsafe fn text(&mut self,x:usize,y:usize,scale:usize,words:&[u8],color:u32) {
        for (i,c) in words.iter().enumerate() {
            for (row,bits) in glyph(*c).iter().enumerate() {
                for col in 0..5 { if bits & (16>>col) != 0 {
                    self.rect(x+i*6*scale+col*scale,y+row*scale,scale,scale,color);
                }}
            }
        }
    }
}

/// The firmware-supplied linear framebuffer stays mapped by the inherited
/// page tables. No direct access on BLT-only or invalid modes.
pub unsafe fn show(display: Option<Display>, model: Option<bool>, selected: bool, safe: bool) -> bool {
    let Some(mut s) = display.and_then(Surface::new) else {return false;};
    let bg=s.color(12,19,28); let fg=s.color(234,241,247); let accent=s.color(93,220,172);
    let error=s.color(255,166,110);
    s.rect(0,0,s.w,s.h,bg);
    s.text(20,20,4,b"BEDROCK",accent);
    s.text(20,62,2,b"UEFI HANDOFF COMPLETE",fg);
    match model {
        Some(true) => s.text(20,86,2,b"QWEN TEST 2+2=4 PASS",accent),
        Some(false) => s.text(20,86,2,b"QWEN TEST FAILED",error),
        None if selected => s.text(20,86,2,b"MODEL DETECTED",accent),
        None => s.text(20,86,2,b"NO MODEL DEMO ONLY",error),
    }
    s.text(20,116,2,if safe {b"SERIAL API ONLY"} else {b"SAFETY LOCKED  "},if safe {fg} else {error});
    true
}
