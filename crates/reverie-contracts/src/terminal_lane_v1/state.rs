//! The owner's published state: what the console reads without asking.
//!
//! A request on a socket costs two context switches, and on a busy host the owner's thread
//! can wait milliseconds for a processor before it answers. A console that reads a session
//! field many times in one handler cannot pay that. So the owner also publishes the state the
//! console reads most into a file both processes hold (descriptor [`STATE_FD`] in the
//! console), and the console reads it in place: no request, no wake-up, no wait.
//!
//! The file starts with a [`Header`] and has two document slots. The owner writes a new
//! document into the slot the header does not name, then replaces the header. A reader takes
//! the header, the document it names and the header again, and reads once more when the two
//! headers differ. A header that is unchanged across the read named a document that was not
//! being written, so the reader never waits for the owner and never sees half a document.
use super::{Interval, Mux, VERSION};
use reverie_core::revision::Generation;
use serde::{Deserialize, Serialize};

/// The descriptor the console child inherits for the published state, opened for reading.
pub const STATE_FD: i32 = 8;
/// Set to `1` in the console child's environment when [`STATE_FD`] is the published state.
pub const STATE_ENVIRONMENT: &str = "REVERIE_FRONT_TERMINAL_STATE";
/// The largest published document: the bound of the saved terminal metadata it describes.
pub const MAX_DOCUMENT: usize = 16 * 1024 * 1024;
/// Where each slot's document begins.
pub const SLOTS: [u64; 2] = [4096, 4096 + MAX_DOCUMENT as u64];
const MARK: u64 = 0x7265_7665_7269_6531;

/// Which document is current. Twenty-four bytes at the start of the file, big-endian: the
/// sequence, the document length, the slot, and a fixed mark that says the file was written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Header {
    /// Advances by one with every publication. A reader that has decoded this sequence
    /// already holds this document.
    pub sequence: u64,
    /// Zero when the owner has nothing to publish: the console treats the state as unknown.
    pub length: u32,
    pub slot: u8,
}

impl Header {
    pub const BYTES: usize = 24;

    pub fn encode(self) -> [u8; Self::BYTES] {
        let mut encoded = [0; Self::BYTES];
        encoded[..8].copy_from_slice(&self.sequence.to_be_bytes());
        encoded[8..12].copy_from_slice(&self.length.to_be_bytes());
        encoded[12..16].copy_from_slice(&u32::from(self.slot).to_be_bytes());
        encoded[16..].copy_from_slice(&MARK.to_be_bytes());
        encoded
    }

    /// The header these bytes hold, unless the file was never written. A header read while
    /// the owner replaces it may be neither the old one nor the new: a reader trusts a header
    /// only once a second read has returned the same bytes.
    pub fn decode(encoded: [u8; Self::BYTES]) -> Option<Self> {
        let word = |at: usize| u32::from_be_bytes([0, 1, 2, 3].map(|byte| encoded[at + byte]));
        let wide = |at: usize| (u64::from(word(at)) << 32) | u64::from(word(at + 4));
        let header = Self {
            sequence: wide(0),
            length: word(8),
            slot: u8::try_from(word(12)).ok().filter(|slot| *slot < 2)?,
        };
        (header.sequence > 0 && header.length as usize <= MAX_DOCUMENT && wide(16) == MARK)
            .then_some(header)
    }

    /// Where this header's document begins.
    pub fn offset(self) -> u64 {
        SLOTS[usize::from(self.slot)]
    }
}

/// The published document.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    /// The owner's generation when it published.
    pub generation: Generation,
    /// The interval of the statistics sampler this console started, when one is running.
    pub sampling: Option<Interval>,
    /// The mux registry, when this owner holds one.
    pub mux: Option<Mux>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StateWire {
    version: u8,
    generation: u64,
    sampling: Option<Interval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mux: Option<Mux>,
}

impl State {
    pub fn new(generation: Generation, sampling: Option<Interval>) -> Self {
        Self {
            generation,
            sampling,
            mux: None,
        }
    }

    pub fn with_mux(mut self, mux: Option<Mux>) -> Self {
        self.mux = mux;
        self
    }

    /// The document, when it fits a slot.
    pub fn encode(&self) -> Option<Vec<u8>> {
        serde_json::to_vec(&StateWire {
            version: VERSION,
            generation: self.generation.get(),
            sampling: self.sampling,
            mux: self.mux.clone(),
        })
        .ok()
        .filter(|document| document.len() <= MAX_DOCUMENT)
    }

    pub fn decode(document: &[u8]) -> Option<Self> {
        let wire = serde_json::from_slice::<StateWire>(document)
            .ok()
            .filter(|wire| wire.version == VERSION)?;
        Some(
            Self::new(Generation::try_new(wire.generation).ok()?, wire.sampling).with_mux(wire.mux),
        )
    }
}
