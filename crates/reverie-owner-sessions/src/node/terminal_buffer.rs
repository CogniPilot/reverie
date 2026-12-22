//! Node transport for the Rust terminal recording.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::terminal_buffer::TerminalBuffer;
use std::cell::RefCell;

#[napi]
pub struct OfficeTerminalBuffer {
    buffer: RefCell<TerminalBuffer>,
}

#[napi]
impl OfficeTerminalBuffer {
    #[napi(constructor)]
    pub fn new(max_units: u32, trim_units: u32) -> Self {
        Self {
            buffer: RefCell::new(TerminalBuffer::new(max_units as usize, trim_units as usize)),
        }
    }

    #[napi(getter)]
    pub fn length(&self) -> f64 {
        self.buffer.borrow().len() as f64
    }

    #[napi(getter)]
    pub fn value(&self) -> Utf16String {
        let buffer = self.buffer.borrow();
        buffer.tail(buffer.len()).into()
    }

    #[napi]
    pub fn tail(&self, units: u32) -> Utf16String {
        self.buffer.borrow().tail(units as usize).into()
    }

    #[napi]
    pub fn append(&self, text: Option<Utf16String>) {
        if let Some(text) = text {
            self.buffer.borrow_mut().append(&text);
        }
    }

    #[napi]
    pub fn replace(&self, text: Utf16String) {
        self.buffer.borrow_mut().replace(&text);
    }

    #[napi]
    pub fn clear(&self) {
        self.buffer.borrow_mut().clear();
    }
}

impl OfficeTerminalBuffer {
    pub(super) fn recording(&self) -> TerminalBuffer {
        self.buffer.borrow().clone()
    }
}
