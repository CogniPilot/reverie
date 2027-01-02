use reverie_contracts::terminal_lane_v1::session_graph::{Reply, TabRequest, TabSnapshot};
use reverie_core::session_tab::SessionTab;

pub(super) fn dispatch(tab: &mut SessionTab, request: TabRequest) -> Reply {
    let changed = match request {
        TabRequest::Read => {
            return Reply::Tab {
                value: snapshot(tab),
            };
        }
        TabRequest::Rename { name } => {
            tab.rename(name);
            None
        }
        TabRequest::RenameIfChanged { name } => Some(tab.rename_if_changed(name)),
        TabRequest::AutoNameTitle { title, max_units } => {
            Some(tab.auto_name_title(&title, max_units as usize))
        }
        TabRequest::SetColor { color } => Some(tab.set_color(&color)),
        TabRequest::SetPin { pinned, at } => {
            tab.set_pin(pinned, at.value());
            None
        }
        TabRequest::SetImageWatcher { enabled } => {
            tab.set_image_watcher(enabled);
            None
        }
        TabRequest::SetFlickerFilter { enabled } => {
            tab.set_flicker_filter(enabled);
            None
        }
    };
    changed.map_or(Reply::Done, |value| Reply::Changed { value })
}

fn snapshot(tab: &SessionTab) -> TabSnapshot {
    TabSnapshot {
        name: tab.name().to_vec(),
        name_source: tab.name_source().into(),
        color: tab.color().into(),
        pinned_at: tab.pinned_at().map(Into::into),
        image_watcher: tab.image_watcher(),
        flicker_filter: tab.flicker_filter(),
    }
}
