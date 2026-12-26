//! Reconstruct submitted composer text and derive a title for an unnamed session.

mod draft;
mod title;
mod tracker;

pub(crate) use title::compose;
pub use title::derive;
pub use tracker::SubmittedPromptTracker;

fn points(mut units: &[u16]) -> impl Iterator<Item = &[u16]> {
    std::iter::from_fn(move || {
        let (&first, rest) = units.split_first()?;
        let width = 1 + usize::from(
            high_surrogate(first) && rest.first().is_some_and(|&unit| low_surrogate(unit)),
        );
        let (point, rest) = units.split_at(width);
        units = rest;
        Some(point)
    })
}

fn high_surrogate(unit: u16) -> bool {
    (0xd800..=0xdbff).contains(&unit)
}

fn low_surrogate(unit: u16) -> bool {
    (0xdc00..=0xdfff).contains(&unit)
}

#[cfg(test)]
mod tests;
