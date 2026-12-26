//! Match tmux mouse mode to the active window of each registered Office session.
use super::{Effect, Inner, Interval, Mux, Outcome, Registration, log};
use std::{
    collections::HashMap,
    sync::{Arc, PoisonError, Weak},
};
use tokio::time::{Instant, MissedTickBehavior, interval_at};

#[derive(PartialEq, Eq)]
pub(super) struct Applied {
    registration: Registration,
    pid: i32,
    panes: usize,
}

pub(super) type Layouts = HashMap<String, Applied>;

impl Mux {
    pub(in crate::office_terminals) fn watch_mouse_mode(&self, interval: Option<Interval>) {
        let mut watcher = self
            .0
            .mouse_watcher
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if watcher
            .as_ref()
            .is_some_and(|(active, task)| Some(*active) == interval && !task.is_finished())
        {
            return;
        }
        if let Some((_, previous)) = watcher.take() {
            previous.abort();
        }
        *watcher = interval.map(|interval| {
            let task = tokio::spawn(watch(Arc::downgrade(&self.0), interval));
            (interval, task)
        });
    }

    pub(super) async fn refresh_mouse_mode(&self, applied: &mut Layouts) {
        let targets: Vec<_> = self
            .registry()
            .sessions
            .iter()
            .filter_map(|session| {
                Some((
                    session.record.text("muxName")?,
                    session.registration.clone(),
                ))
            })
            .collect();
        let mut current = Layouts::with_capacity(targets.len());
        for (name, registration) in targets {
            let previous = applied.remove(&name);
            if let Some(layout) = self.sync_mouse_mode(&name, registration, previous).await {
                current.insert(name, layout);
            }
        }
        *applied = current;
    }

    async fn sync_mouse_mode(
        &self,
        name: &str,
        registration: Registration,
        previous: Option<Applied>,
    ) -> Option<Applied> {
        let pid = self.registered_pid(&registration, name).ok()?;
        let previous =
            previous.filter(|entry| entry.registration == registration && entry.pid == pid);
        let observed = self.0.host.tmux(Effect::Panes { name: name.into() }).await;
        let Some(panes) = pane_count(observed) else {
            return previous;
        };
        self.verify_registered_pid(&registration, name, pid).ok()?;
        if previous.as_ref().is_some_and(|entry| entry.panes == panes) {
            return previous;
        }
        let effect = Effect::Mouse {
            name: name.into(),
            on: panes > 1,
        };
        let result = self.0.host.tmux(effect).await;
        self.verify_registered_pid(&registration, name, pid).ok()?;
        if result == Outcome::Done(true) {
            Some(Applied {
                registration,
                pid,
                panes,
            })
        } else {
            log(&format!("Could not synchronize tmux mouse mode for {name}"));
            previous
        }
    }
}

fn pane_count(read: Outcome) -> Option<usize> {
    let Outcome::Text(Some(part)) = read else {
        return None;
    };
    if part.rest.is_some() || part.part.trim().is_empty() {
        return None;
    }
    let mut count = 0;
    for line in part.part.trim().lines() {
        let mut fields = line.split(':');
        let id = fields.next()?.strip_prefix('%')?;
        id.parse::<u32>().ok()?;
        fields.next()?.parse::<u32>().ok()?;
        count += 1;
    }
    Some(count)
}

async fn watch(mux: Weak<Inner>, interval: Interval) {
    let period = interval.duration();
    let mut ticks = interval_at(Instant::now() + period, period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut applied = Layouts::new();
    loop {
        ticks.tick().await;
        let Some(mux) = mux.upgrade().map(Mux) else {
            return;
        };
        mux.refresh_mouse_mode(&mut applied).await;
    }
}
