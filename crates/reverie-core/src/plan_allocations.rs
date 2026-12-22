//! Group bound sessions in catalogue order, retaining the input session order.

pub fn group<T>(
    account_count: usize,
    assignments: impl IntoIterator<Item = (Option<usize>, T)>,
) -> Option<Vec<Vec<T>>> {
    let mut groups: Vec<Vec<T>> = (0..account_count).map(|_| Vec::new()).collect();
    for (account, session) in assignments {
        if let Some(index) = account {
            groups.get_mut(index)?.push(session);
        }
    }
    Some(groups)
}
