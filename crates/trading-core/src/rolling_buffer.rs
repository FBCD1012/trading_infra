use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone)]
pub struct RollingBuffer<T> {
    data: VecDeque<T>,
    cap: usize,
}

impl<T> RollingBuffer<T> {
    pub fn new(cap: usize) -> Self {
        Self {
            data: VecDeque::with_capacity(cap),
            cap,
        }
    }

    pub fn push(&mut self, item: T) {
        if self.data.len() >= self.cap {
            self.data.pop_front();
        }
        self.data.push_back(item);
    }

    pub fn push_or_replace_latest_by_key<K, F>(&mut self, item: T, key: F) -> bool
    where
        K: Ord,
        F: Fn(&T) -> K,
    {
        match self.data.back_mut() {
            Some(last) if key(last) == key(&item) => {
                *last = item;
                true
            }
            Some(last) if key(last) > key(&item) => false,
            _ => {
                self.push(item);
                true
            }
        }
    }

    pub fn merge_by_key<K, F, I>(&mut self, items: I, key: F)
    where
        K: Ord,
        F: Fn(&T) -> K,
        I: IntoIterator<Item = T>,
    {
        let mut merged = BTreeMap::new();
        for item in self.data.drain(..) {
            merged.insert(key(&item), item);
        }
        for item in items {
            merged.insert(key(&item), item);
        }
        let skip = merged.len().saturating_sub(self.cap);
        self.data = merged.into_values().skip(skip).collect();
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    pub fn last(&self) -> Option<&T> {
        self.data.back()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> + ExactSizeIterator {
        self.data.iter()
    }
}

impl<T: Clone> RollingBuffer<T> {
    pub fn values(&self) -> Vec<T> {
        self.data.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::RollingBuffer;

    #[test]
    fn retains_latest_items_with_fixed_capacity() {
        let mut buffer = RollingBuffer::new(3);
        buffer.push(1);
        buffer.push(2);
        buffer.push(3);
        buffer.push(4);

        assert_eq!(buffer.len(), 3);
        assert_eq!(buffer.values(), vec![2, 3, 4]);
        assert_eq!(buffer.last(), Some(&4));
    }

    #[test]
    fn replaces_duplicate_latest_key_and_ignores_older_items() {
        let mut buffer = RollingBuffer::new(3);
        assert!(buffer.push_or_replace_latest_by_key((1, "old"), |item| item.0));
        assert!(buffer.push_or_replace_latest_by_key((2, "first"), |item| item.0));
        assert!(buffer.push_or_replace_latest_by_key((2, "replace"), |item| item.0));
        assert!(!buffer.push_or_replace_latest_by_key((1, "late-old"), |item| item.0));
        assert!(buffer.push_or_replace_latest_by_key((3, "next"), |item| item.0));

        assert_eq!(
            buffer.values(),
            vec![(1, "old"), (2, "replace"), (3, "next")]
        );
    }

    #[test]
    fn merges_late_items_in_key_order_and_preserves_capacity() {
        let mut buffer = RollingBuffer::new(4);
        buffer.push((3, "three"));
        buffer.push((5, "old-five"));
        buffer.merge_by_key(
            vec![(2, "two"), (4, "four"), (5, "new-five"), (6, "six")],
            |item| item.0,
        );
        assert_eq!(
            buffer.values(),
            vec![(3, "three"), (4, "four"), (5, "new-five"), (6, "six")]
        );
    }
}
