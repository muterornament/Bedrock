//! Bounded model discovery and selection; shared with host tests.
use crate::{model, qwen};

pub const MAX_MODELS: usize = 24;
pub const MAX_NAME: usize = 63;
pub const RAM_RESERVE: u64 = 128 * 1024 * 1024;
pub const MAX_PAYLOAD: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Dense, Transformer, Unsupported }
impl Kind {
    pub fn from_name(name: &str) -> Option<Self> {
        let ext = name.rsplit_once('.')?.1;
        if ext.eq_ignore_ascii_case("brm") { Some(Self::Dense) }
        else if ext.eq_ignore_ascii_case("brq") { Some(Self::Transformer) }
        else if ["gguf","safetensors","onnx","bin","pt","pth","tflite","ggml"]
            .iter().any(|s| ext.eq_ignore_ascii_case(s)) { Some(Self::Unsupported) }
        else { None }
    }
    pub fn accepts(self, size: u64) -> bool {
        match self {
            Self::Dense => (8..=model::MAX_MODEL_BYTES as u64).contains(&size),
            Self::Transformer => size == qwen::MODEL_BYTES as u64,
            Self::Unsupported => false,
        }
    }
    pub fn label(self) -> &'static str {
        match self { Self::Dense => "BRM1", Self::Transformer => "BRQ1", Self::Unsupported => "unsupported" }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State { Ready, Unsupported, Invalid, MemoryLimit, ReadError }
impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "ready", Self::Unsupported => "unsupported", Self::Invalid => "invalid",
            Self::MemoryLimit => "memory-limit", Self::ReadError => "read-error",
        }
    }
}
#[derive(Clone, Copy)]
pub struct Entry {
    pub name: [u8; MAX_NAME],
    pub len: usize,
    pub kind: Kind,
    pub state: State,
    pub bytes: u64,
    pub data: Option<&'static [u8]>,
    pub legacy: bool,
}
impl Entry {
    pub fn new(name: &str, kind: Kind, bytes: u64) -> Option<Self> {
        if name.is_empty() || name.len() > MAX_NAME || name.starts_with('.') ||
            !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c,b'.'|b'_'|b'-')) { return None; }
        let mut out = Self {name: [0;MAX_NAME], len:name.len(),kind,state:State::Invalid,bytes,data:None,legacy:false};
        out.name[..name.len()].copy_from_slice(name.as_bytes());
        Some(out)
    }
    pub fn name(&self) -> &str { core::str::from_utf8(&self.name[..self.len]).unwrap() }
}
pub struct Catalog {
    pub entries: [Option<Entry>; MAX_MODELS],
    pub len: usize,
    pub truncated: bool,
}
impl Catalog {
    pub const fn new() -> Self { Self { entries: [None;MAX_MODELS], len:0,truncated:false } }
    pub fn push(&mut self, entry: Entry) -> bool {
        if self.len == MAX_MODELS { self.truncated = true; return false; }
        self.entries[self.len] = Some(entry);
        self.len += 1;
        true
    }
    pub fn get(&self, index: usize) -> Option<&Entry> { self.entries.get(index)?.as_ref() }
    pub fn find(&self, value: &str) -> Option<usize> {
        if let Ok(index) = value.parse::<usize>() { return self.get(index).map(|_| index); }
        self.entries[..self.len].iter().position(|e| e.is_some_and(|e| e.name().eq_ignore_ascii_case(value)))
    }
    pub fn first_ready(&self) -> Option<usize> {
        self.entries[..self.len].iter().position(|e| e.is_some_and(|e| e.state == State::Ready))
    }
}
pub fn budget(conventional: u64) -> u64 { conventional.saturating_sub(RAM_RESERVE).min(MAX_PAYLOAD) }
pub fn charge(bytes: u64) -> Option<u64> { Some(bytes.checked_add(4095)? & !4095) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_and_formats() {
        assert_eq!(Kind::from_name("Sarvam.GGUF"), Some(Kind::Unsupported));
        assert_eq!(Kind::from_name("model.BRM"), Some(Kind::Dense));
        assert_eq!(Kind::from_name("README.txt"), None);
        assert!(Entry::new("../evil.brm",Kind::Dense,8).is_none());
        assert!(!Kind::Transformer.accepts(8));
        assert!(!Kind::Dense.accepts(u64::MAX));
    }
    #[test]
    fn bounded_catalog_and_budget() {
        let mut c = Catalog::new();
        let mut e = Entry::new("A.BRM",Kind::Dense,32).unwrap();
        e.state = State::Ready;
        for _ in 0..MAX_MODELS { assert!(c.push(e)); }
        assert!(!c.push(e)); assert!(c.truncated);
        assert_eq!(c.find("a.brm"),Some(0)); assert_eq!(c.find("24"),None);
        assert_eq!(c.first_ready(),Some(0));
        assert_eq!(budget(RAM_RESERVE-1),0);
        assert_eq!(budget(u64::MAX),MAX_PAYLOAD);
        assert_eq!(charge(4097),Some(8192));
        assert_eq!(charge(u64::MAX),None);
    }
}
