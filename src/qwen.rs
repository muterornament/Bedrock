//! Qwen2.5-0.5B-Instruct, fixed architecture, quantized weights, native x86-64.
//! No host inference, dynamic allocation, or operating system is required.
//! BRQ1 is a local export format documented in QWEN.md.

use core::{arch::asm, mem, slice};

pub const DIM: usize = 896;
pub const FF: usize = 4864;
pub const LAYERS: usize = 24;
pub const HEADS: usize = 14;
pub const KV_HEADS: usize = 2;
pub const HEAD: usize = 64;
const KV: usize = KV_HEADS * HEAD;
pub const VOCAB: usize = 151936;
pub const CONTEXT: usize = 64;
pub const EOS: u32 = 151645;
const LAYER_BYTES: usize = 2*DIM*4 + (2*DIM+2*KV)*(DIM+4) + (DIM+2*KV)*4
    + 2*FF*(DIM+4) + DIM*(FF+4);
pub const MODEL_BYTES: usize = 8 + VOCAB*(DIM+4) + LAYERS*LAYER_BYTES
    + DIM*4 + 2*CONTEXT*(HEAD/2)*4;
const END_OF_TEXT: u32 = 151643;

#[derive(Debug, PartialEq, Eq)]
pub enum Error { Header, Length, Alignment, Token, Context, NonFinite, Interrupted }

#[derive(Clone, Copy)]
struct Matrix<'a> {
    scale: &'a [f32],
    weight: &'a [i8],
    rows: usize,
    cols: usize,
}

impl<'a> Matrix<'a> {
    fn row(&self, row: usize) -> &[i8] {
        &self.weight[row * self.cols..(row + 1) * self.cols]
    }
    fn embedding(&self, token: usize, dst: &mut [f32]) {
        for (d, &w) in dst.iter_mut().zip(self.row(token)) {
            *d = w as f32 * self.scale[token];
        }
    }
    fn mul(&self, x: &[f32], out: &mut [f32], temp: &mut [i16]) {
        debug_assert_eq!(x.len(), self.cols);
        debug_assert_eq!(out.len(), self.rows);
        let scale = quantize(x, temp);
        for (row, value) in out.iter_mut().enumerate() {
            *value = dot(self.row(row), &temp[..self.cols]) as f32 * scale * self.scale[row];
        }
    }
    fn argmax(&self, x: &[f32], temp: &mut [i16]) -> Result<u32, Error> {
        let scale = quantize(x, temp);
        let mut best = f32::NEG_INFINITY;
        let mut id = 0;
        for row in 0..self.rows {
            let score = dot(self.row(row), &temp[..self.cols]) as f32 * scale * self.scale[row];
            if !score.is_finite() { return Err(Error::NonFinite); }
            if score > best { best = score; id = row as u32; }
        }
        Ok(id)
    }
}

// Dynamic signed int8 activation quantization; widened to i16 for SSE2 dot.
// A row is at most 4864 entries, so signed i32 accumulators cannot overflow.
fn quantize(x: &[f32], temp: &mut [i16]) -> f32 {
    let max = x.iter().fold(0.0f32, |a, &b| a.max(b.abs()));
    let scale = if max == 0.0 { 1.0 } else { max / 127.0 };
    for (dst, &value) in temp.iter_mut().zip(x) {
        let v = value / scale;
        *dst = (v + if v < 0.0 { -0.5 } else { 0.5 }) as i16;
    }
    scale
}

fn dot(w: &[i8], x: &[i16]) -> i32 {
    debug_assert_eq!(w.len(), x.len());
    let chunks = w.len() / 16;
    let mut lanes = [0i32; 4];
    // The Rust UEFI target uses a soft-float ABI and disables SSE in the
    // compiler. Explicit SSE2 instructions avoid LLVM vector legalization
    // and preserve that ABI. The guest enables OSFXSR before calling us.
    unsafe {
        asm!(
            "pxor xmm0, xmm0",
            "pxor xmm1, xmm1",
            "test rdx, rdx",
            "jz 3f",
            "2:",
            "movdqu xmm2, [rax]",
            "movdqa xmm3, xmm1",
            "pcmpgtb xmm3, xmm2",
            "movdqa xmm4, xmm2",
            "punpcklbw xmm4, xmm3",
            "punpckhbw xmm2, xmm3",
            "movdqu xmm5, [rcx]",
            "pmaddwd xmm4, xmm5",
            "movdqu xmm5, [rcx + 16]",
            "pmaddwd xmm2, xmm5",
            "paddd xmm0, xmm4",
            "paddd xmm0, xmm2",
            "add rax, 16",
            "add rcx, 32",
            "dec rdx",
            "jnz 2b",
            "3:",
            "movdqu [r8], xmm0",
            inout("rax") w.as_ptr() => _,
            inout("rcx") x.as_ptr() => _,
            inout("rdx") chunks => _,
            in("r8") lanes.as_mut_ptr(),
            clobber_abi("C"),
            options(nostack),
        );
    }
    let mut total = lanes.iter().sum::<i32>();
    for i in chunks * 16..w.len() { total += w[i] as i32 * x[i] as i32; }
    total
}

#[derive(Clone, Copy)]
struct Layer<'a> {
    norm: &'a [f32], post: &'a [f32],
    q: Matrix<'a>, k: Matrix<'a>, v: Matrix<'a>, o: Matrix<'a>,
    qb: &'a [f32], kb: &'a [f32], vb: &'a [f32],
    gate: Matrix<'a>, up: Matrix<'a>, down: Matrix<'a>,
}

pub struct Qwen<'a> {
    embed: Matrix<'a>,
    layers: [Layer<'a>; LAYERS],
    final_norm: &'a [f32],
    cos: &'a [f32],
    sin: &'a [f32],
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if n > self.0.len() { return Err(Error::Length); }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn floats(&mut self, n: usize) -> Result<&'a [f32], Error> {
        let raw = self.take(n * 4)?;
        if raw.as_ptr().align_offset(mem::align_of::<f32>()) != 0 {
            return Err(Error::Alignment);
        }
        // x86-64 is little-endian; all f32 bit patterns are valid Rust values.
        let values = unsafe { slice::from_raw_parts(raw.as_ptr().cast(), n) };
        if values.iter().any(|x: &f32| !x.is_finite()) { return Err(Error::NonFinite); }
        Ok(values)
    }
    fn matrix(&mut self, rows: usize, cols: usize) -> Result<Matrix<'a>, Error> {
        let scale = self.floats(rows)?;
        if scale.iter().any(|&x| x < 0.0) { return Err(Error::NonFinite); }
        let raw = self.take(rows * cols)?;
        let weight = unsafe { slice::from_raw_parts(raw.as_ptr().cast(), raw.len()) };
        Ok(Matrix { rows, cols, scale, weight })
    }
    fn layer(&mut self) -> Result<Layer<'a>, Error> {
        Ok(Layer {
            norm: self.floats(DIM)?, post: self.floats(DIM)?,
            q: self.matrix(DIM, DIM)?, k: self.matrix(KV, DIM)?,
            v: self.matrix(KV, DIM)?, o: self.matrix(DIM, DIM)?,
            qb: self.floats(DIM)?, kb: self.floats(KV)?, vb: self.floats(KV)?,
            gate: self.matrix(FF, DIM)?, up: self.matrix(FF, DIM)?,
            down: self.matrix(DIM, FF)?,
        })
    }
}

impl<'a> Qwen<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let mut r = Reader(bytes);
        if r.take(8)? != b"BRQ1\x00\x00\x00\x00" { return Err(Error::Header); }
        let embed = r.matrix(VOCAB, DIM)?;
        let mut layers = [None; LAYERS];
        for layer in &mut layers { *layer = Some(r.layer()?); }
        let final_norm = r.floats(DIM)?;
        let cos = r.floats(CONTEXT * HEAD / 2)?;
        let sin = r.floats(CONTEXT * HEAD / 2)?;
        if !r.0.is_empty() { return Err(Error::Length); }
        Ok(Self { embed, layers: layers.map(Option::unwrap), final_norm, cos, sin })
    }

    /// Evaluate one token and update the KV cache for its position. The caller
    /// supplies sequential positions starting at zero for each request.
    pub fn forward(&self, token: u32, pos: usize, s: &mut Scratch, logits: bool) -> Result<Option<u32>, Error> {
        self.forward_guarded(token,pos,s,logits,|| true)
    }

    /// Run a token with cooperative interlocks at each layer and before logits.
    pub fn forward_guarded(&self, token: u32, pos: usize, s: &mut Scratch, logits: bool,mut allowed: impl FnMut() -> bool) -> Result<Option<u32>, Error> {
        if !allowed() { return Err(Error::Interrupted); }
        if token as usize >= VOCAB { return Err(Error::Token); }
        if pos >= CONTEXT { return Err(Error::Context); }
        self.embed.embedding(token as usize, &mut s.x);
        let cos = &self.cos[pos * HEAD / 2..(pos + 1) * HEAD / 2];
        let sin = &self.sin[pos * HEAD / 2..(pos + 1) * HEAD / 2];
        for (l, layer) in self.layers.iter().enumerate() {
            if !allowed() { return Err(Error::Interrupted); }
            norm(&s.x, layer.norm, &mut s.n);
            layer.q.mul(&s.n, &mut s.q, &mut s.quant);
            layer.k.mul(&s.n, &mut s.k, &mut s.quant);
            layer.v.mul(&s.n, &mut s.v, &mut s.quant);
            add(&mut s.q, layer.qb);
            add(&mut s.k, layer.kb);
            add(&mut s.v, layer.vb);
            rope(&mut s.q, cos, sin);
            rope(&mut s.k, cos, sin);
            let base = l * CONTEXT * KV;
            let offset = base + pos * KV;
            s.keys[offset..offset + KV].copy_from_slice(&s.k);
            s.values[offset..offset + KV].copy_from_slice(&s.v);
            for h in 0..HEADS {
                let start = h * HEAD;
                let kv_head = (h / (HEADS / KV_HEADS)) * HEAD;
                let query = &s.q[start..start + HEAD];
                let att = &mut s.att[..pos + 1];
                let mut max = f32::NEG_INFINITY;
                for (t, score) in att.iter_mut().enumerate() {
                    let k = base + t * KV + kv_head;
                    *score = query.iter().zip(&s.keys[k..k + HEAD]).map(|(a,b)| a*b).sum::<f32>() / 8.0;
                    max = max.max(*score);
                }
                let mut denom = 0.0;
                for score in att.iter_mut() { *score = exp(*score - max); denom += *score; }
                let out = &mut s.a[start..start + HEAD];
                out.fill(0.0);
                for (t, &score) in att.iter().enumerate() {
                    let v = base + t * KV + kv_head;
                    let weight = score / denom;
                    for (dst, &value) in out.iter_mut().zip(&s.values[v..v + HEAD]) {
                        *dst += weight * value;
                    }
                }
            }
            layer.o.mul(&s.a, &mut s.n, &mut s.quant);
            add(&mut s.x, &s.n);
            norm(&s.x, layer.post, &mut s.n);
            layer.gate.mul(&s.n, &mut s.gate, &mut s.quant);
            layer.up.mul(&s.n, &mut s.up, &mut s.quant);
            for (g, &u) in s.gate.iter_mut().zip(&s.up) { *g = *g / (1.0 + exp(-*g)) * u; }
            layer.down.mul(&s.gate, &mut s.n, &mut s.quant);
            add(&mut s.x, &s.n);
        }
        if !allowed() { return Err(Error::Interrupted); }
        if s.x.iter().any(|v| !v.is_finite()) { return Err(Error::NonFinite); }
        if !logits { return Ok(None); }
        norm(&s.x, self.final_norm, &mut s.n);
        // Qwen2.5-0.5B ties the token embedding and language model head.
        let result = self.embed.argmax(&s.n, &mut s.quant).map(Some);
        if !allowed() { return Err(Error::Interrupted); }
        result
    }
}

pub fn is_stop(token: u32) -> bool { token == EOS || token == END_OF_TEXT }

fn add(x: &mut [f32], y: &[f32]) { for (a, b) in x.iter_mut().zip(y) { *a += b; } }
fn norm(x: &[f32], weight: &[f32], out: &mut [f32]) {
    let mean = x.iter().map(|v| v*v).sum::<f32>() / x.len() as f32 + 1e-6;
    let mut root = 0.0f32;
    unsafe {
        asm!(
            "sqrtss xmm0, dword ptr [{input}]",
            "movss dword ptr [{output}], xmm0",
            input = in(reg) &mean,
            output = in(reg) &mut root,
            clobber_abi("C"),
            options(nostack),
        );
    }
    let inv = 1.0 / root;
    for ((o, &x), &w) in out.iter_mut().zip(x).zip(weight) { *o = x * inv * w; }
}

// Hugging Face Qwen2 uses the split-half (NeoX) rotary layout.
fn rope(v: &mut [f32], cos: &[f32], sin: &[f32]) {
    for head in v.chunks_exact_mut(HEAD) {
        for i in 0..HEAD/2 {
            let (a, b) = (head[i], head[i + HEAD/2]);
            head[i] = a*cos[i] - b*sin[i];
            head[i + HEAD/2] = b*cos[i] + a*sin[i];
        }
    }
}

// Range-reduced exponential: polynomial on [-ln(2)/2, ln(2)/2].
fn exp(x: f32) -> f32 {
    let x = x.clamp(-80.0, 80.0);
    let t = x * 1.4426950408889634;
    let k = (t + if t < 0.0 { -0.5 } else { 0.5 }) as i32;
    let r = x - k as f32 * 0.6931471805599453;
    let p = 1.0 + r*(1.0+r*(0.5+r*(1.0/6.0+r*(1.0/24.0+r*(1.0/120.0+r/720.0)))));
    f32::from_bits(((k + 127) as u32) << 23) * p
}

const CACHE: usize = LAYERS * CONTEXT * KV;
pub struct Scratch {
    x: [f32; DIM], n: [f32; DIM], q: [f32; DIM], a: [f32; DIM],
    k: [f32; KV], v: [f32; KV], gate: [f32; FF], up: [f32; FF],
    keys: [f32; CACHE], values: [f32; CACHE], att: [f32; CONTEXT],
    quant: [i16; FF],
}
impl Scratch {
    pub const fn new() -> Self {
        Self {
            x: [0.0; DIM], n: [0.0; DIM], q: [0.0; DIM], a: [0.0; DIM],
            k: [0.0; KV], v: [0.0; KV], gate: [0.0; FF], up: [0.0; FF],
            keys: [0.0; CACHE], values: [0.0; CACHE], att: [0.0; CONTEXT], quant: [0; FF],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_dot_matches_scalar() {
        let w = core::array::from_fn::<_, 35, _>(|i| i as i8 - 18);
        let x = core::array::from_fn::<_, 35, _>(|i| 50 - i as i16 * 3);
        let expected = w.iter().zip(x).map(|(&a,b)| a as i32 * b as i32).sum::<i32>();
        assert_eq!(dot(&w,&x), expected);
    }
    #[test]
    fn quantization_and_exponential() {
        let mut q = [0i16; 3];
        let s = quantize(&[-20.0,0.0,20.0], &mut q);
        assert_eq!(q,[-127,0,127]);
        assert!((s*127.0 - 20.0).abs() < 0.0001);
        assert!((exp(1.0)-2.7182818).abs()<0.0001);
        assert!((exp(-1.0)-0.36787944).abs()<0.0001);
    }
    #[test]
    fn truncated_model_rejected() {
        assert!(matches!(Qwen::parse(b"BRQ1\x00\x00\x00\x00"),Err(Error::Length)));
    }
}
