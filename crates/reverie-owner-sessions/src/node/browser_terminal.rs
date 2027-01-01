//! Route adapter for the browser terminal protocol during the paired migration.
use napi::bindgen_prelude::{Either4, Utf16String};
use napi_derive::napi;
use reverie_contracts::terminal_api::{
    MAX_INPUT_UNITS, ResizeRequest, ResizeViewport,
    browser::{self, ClientFrame, Input, OUTPUT_INTERVAL_MS, OutputBatch},
};

#[napi(object, object_from_js = false)]
pub struct OfficeTerminalInputCompatibility {
    pub version: &'static str,
    pub header: &'static str,
    pub query: &'static str,
}

#[napi]
pub fn office_terminal_input_compatibility() -> OfficeTerminalInputCompatibility {
    OfficeTerminalInputCompatibility {
        version: browser::INPUT_PROTOCOL_VERSION,
        header: browser::INPUT_PROTOCOL_HEADER,
        query: browser::INPUT_PROTOCOL_QUERY,
    }
}

#[napi]
#[derive(Default)]
pub struct OfficeTerminalOutputBatch(OutputBatch);

#[napi]
impl OfficeTerminalOutputBatch {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn interval_ms(&self) -> u32 {
        OUTPUT_INTERVAL_MS
    }

    #[napi]
    pub fn append(&mut self, output: Utf16String) -> Option<String> {
        self.0.append(&output)
    }

    #[napi]
    pub fn flush(&mut self) -> Option<String> {
        self.0.flush()
    }

    #[napi]
    pub fn discard(&mut self) {
        self.0.discard();
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeBrowserKeystrokes {
    pub kind: &'static str,
    pub data: Utf16String,
    pub client_id: Option<Utf16String>,
    pub seq: Option<f64>,
    pub use_mux: Option<bool>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeBrowserInputHeld {
    pub kind: &'static str,
    pub seq: Option<f64>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeBrowserInputTooLarge {
    pub kind: &'static str,
    pub seq: Option<f64>,
    pub max: u32,
}

#[napi(object, object_from_js = false)]
pub struct OfficeBrowserResize {
    pub kind: &'static str,
    pub cols: u32,
    pub rows: u32,
    pub viewport_type: Option<&'static str>,
    pub force: bool,
}

impl From<ResizeRequest> for OfficeBrowserResize {
    fn from(resize: ResizeRequest) -> Self {
        Self {
            kind: "resize",
            cols: resize.cols,
            rows: resize.rows,
            viewport_type: match resize.viewport_type {
                ResizeViewport::Desktop => Some("desktop"),
                ResizeViewport::Mobile => Some("mobile"),
                ResizeViewport::Tablet => Some("tablet"),
                ResizeViewport::Unspecified => None,
            },
            force: resize.force,
        }
    }
}

type BrowserFrame = Either4<
    OfficeBrowserKeystrokes,
    OfficeBrowserInputHeld,
    OfficeBrowserInputTooLarge,
    OfficeBrowserResize,
>;

#[napi]
pub fn office_parse_browser_terminal_frame(message: String) -> Option<BrowserFrame> {
    Some(match browser::parse(&message)? {
        ClientFrame::Input(Input::Keystrokes(input)) => Either4::A(OfficeBrowserKeystrokes {
            kind: "input",
            data: input.data.into(),
            client_id: input.client_id.map(Into::into),
            seq: input.seq.map(|seq| seq as f64),
            use_mux: input.use_mux,
        }),
        ClientFrame::Input(Input::Held { seq }) => Either4::B(OfficeBrowserInputHeld {
            kind: "held",
            seq: seq.map(|seq| seq as f64),
        }),
        ClientFrame::Input(Input::TooLarge { seq }) => Either4::C(OfficeBrowserInputTooLarge {
            kind: "too-large",
            seq,
            max: MAX_INPUT_UNITS as u32,
        }),
        ClientFrame::Resize(resize) => Either4::D(resize.into()),
    })
}
