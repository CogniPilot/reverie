use crate::{main_state::MAX_BYTES, private_document::Document, private_fs::owned_stamp};

pub(crate) const COMPANY: Document<'static> = Document {
    name: "company.json",
    lock: "company.json.lock",
    temporary: ".company-",
    bound: MAX_BYTES,
    stamp: owned_stamp,
};
