pub fn sort_dedup_keep_recent_by_key<T, K: Ord>(
    values: &mut Vec<T>,
    limit: usize,
    mut key: impl FnMut(&T) -> K,
) {
    values.sort_by_key(|value| key(value));
    values.dedup_by_key(|value| key(value));
    if values.len() > limit {
        values.drain(..values.len() - limit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_deduplicates_and_keeps_the_most_recent_values() {
        let mut values = vec![(3, "c"), (1, "a"), (2, "old"), (2, "new")];
        sort_dedup_keep_recent_by_key(&mut values, 2, |value| value.0);
        assert_eq!(values, [(2, "old"), (3, "c")]);
    }

    #[test]
    fn zero_limit_removes_every_value() {
        let mut values = vec![2, 1];
        sort_dedup_keep_recent_by_key(&mut values, 0, |value| *value);
        assert!(values.is_empty());
    }
}
