//! A bulk deletion uses only the requests already selected for this caller.
//! An intervening change skips that subject. An uncertain effect stops the
//! sweep and must propagate to the caller, never count as a confirmed removal.
use std::future::Future;

pub async fn remove_selected<E, F: Future<Output = Result<bool, E>>>(
    selected: u32,
    mut remove: impl FnMut(u32) -> F,
) -> Result<u32, E> {
    let mut confirmed = 0;
    for index in 0..selected {
        if remove(index).await? {
            confirmed += 1;
        }
    }
    Ok(confirmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn skips_changed_rows_and_counts_only_publications() {
        let mut calls = Vec::new();
        let result = remove_selected(4, |index| {
            calls.push(index);
            std::future::ready(Ok::<_, ()>(index != 2))
        })
        .await;
        assert_eq!(result, Ok(3));
        assert_eq!(calls, [0, 1, 2, 3]);
    }

    #[tokio::test]
    async fn an_unconfirmed_effect_does_not_replay_or_admit_a_later_row() {
        let mut calls = Vec::new();
        let result = remove_selected(4, |index| {
            calls.push(index);
            std::future::ready((index != 1).then_some(true).ok_or("unconfirmed"))
        })
        .await;
        assert_eq!(result, Err("unconfirmed"));
        assert_eq!(calls, [0, 1]);
    }
}
