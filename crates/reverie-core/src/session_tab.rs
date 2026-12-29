//! Live tab settings carried through a session's saved record.
use crate::chat_message::trim;
use crate::live_sessions::Revision;

pub struct SessionTab {
    name: Vec<u16>,
    title: Revision,
    name_source: String,
    color: &'static str,
    pinned: Option<f64>,
    image_watcher: bool,
    flicker_filter: bool,
}

impl SessionTab {
    pub fn new(name: Vec<u16>, source: Option<String>) -> Self {
        let name_source = source.unwrap_or_else(|| inferred_name_source(&name).into());
        Self {
            name,
            title: Revision::default(),
            name_source,
            color: "default",
            pinned: None,
            image_watcher: false,
            flicker_filter: false,
        }
    }

    pub fn name(&self) -> &[u16] {
        &self.name
    }

    pub fn name_source(&self) -> &str {
        &self.name_source
    }

    pub(crate) fn title_revision(&self) -> Revision {
        self.title.clone()
    }

    pub fn rename(&mut self, name: Vec<u16>) {
        self.title.replace();
        self.name = name;
        self.name_source = "manual".into();
    }

    /// An unchanged options submission leaves automatic naming eligible.
    pub fn rename_if_changed(&mut self, name: Vec<u16>) -> bool {
        if self.name == name {
            return false;
        }
        self.rename(name);
        true
    }

    pub fn auto_name_title(&mut self, title: &[u16], max_units: usize) -> bool {
        if self.name_source != "placeholder" || title.is_empty() {
            return false;
        }
        let composed = crate::session_auto_name::compose(&self.name, title, max_units);
        let name = trim(&composed);
        if name.is_empty() {
            return false;
        }
        self.name_source = "auto".into();
        if self.name == name {
            return false;
        }
        self.title.replace();
        self.name = name.to_vec();
        true
    }

    pub fn color(&self) -> &'static str {
        self.color
    }

    pub fn set_color(&mut self, input: &str) -> bool {
        const COLORS: [&str; 8] = [
            "default", "red", "orange", "yellow", "green", "blue", "purple", "pink",
        ];
        let Some(color) = COLORS.into_iter().find(|&color| color == input) else {
            return false;
        };
        self.color = color;
        true
    }

    pub fn pinned_at(&self) -> Option<f64> {
        self.pinned
    }

    pub fn set_pin(&mut self, pinned: bool, at: f64) {
        self.pinned = pinned.then_some(at);
    }

    pub fn image_watcher(&self) -> bool {
        self.image_watcher
    }

    pub fn set_image_watcher(&mut self, enabled: bool) {
        self.image_watcher = enabled;
    }

    pub fn flicker_filter(&self) -> bool {
        self.flicker_filter
    }

    pub fn set_flicker_filter(&mut self, enabled: bool) {
        self.flicker_filter = enabled;
    }
}

fn inferred_name_source(name: &[u16]) -> &'static str {
    if name.is_empty() || generated_name(name) {
        "placeholder"
    } else {
        "manual"
    }
}

/// Match the saved w<n>-<case> and s<n>-<case> names assigned by the Office.
fn generated_name(name: &[u16]) -> bool {
    let [0x77 | 0x73, rest @ ..] = name else {
        return false;
    };
    let Some(separator) = rest.iter().position(|&unit| unit == 0x2d) else {
        return false;
    };
    let number = &rest[..separator];
    let case = &rest[separator + 1..];
    !number.is_empty()
        && number.iter().all(|unit| (0x30..=0x39).contains(unit))
        && !case.is_empty()
        && case
            .iter()
            .all(|&unit| matches!(unit, 0x30..=0x39 | 0x41..=0x5a | 0x61..=0x7a | 0x2d | 0x5f))
}

#[cfg(test)]
mod tests {
    use super::SessionTab;

    #[test]
    fn options_edits_preserve_an_unchanged_name_and_reject_unknown_colors() {
        let name = "w12-case".encode_utf16().collect::<Vec<_>>();
        let mut tab = SessionTab::new(name.clone(), None);
        assert!(!tab.rename_if_changed(name));
        assert_eq!(tab.name_source(), "placeholder");
        assert!(tab.rename_if_changed(vec![0xd800]));
        assert_eq!(tab.name(), &[0xd800]);
        assert_eq!(tab.name_source(), "manual");
        assert!(tab.set_color("blue"));
        assert!(!tab.set_color("BLUE"));
        assert_eq!(tab.color(), "blue");
        assert!(tab.set_color("default"));
    }
}
