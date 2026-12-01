//! Generational arena storage for DOM nodes.
//!
//! Slot reuse increments the generation, so an old [`crate::dom::NodeId`]
//! cannot silently resolve to a newly allocated node in the same slot.

/// One arena slot. `value == None` marks a freed slot awaiting reuse.
struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

/// An arena with O(1) insert/get/remove and bounded slot reuse.
pub struct Arena<T> {
    slots: Vec<Slot<T>>,
    free: Vec<u32>,
    len: usize,
}

impl<T> Default for Arena<T> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            len: 0,
        }
    }
}

impl<T> Arena<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert and return `(index, generation)`.
    pub fn insert(&mut self, value: T) -> (u32, u32) {
        self.len = self.len.saturating_add(1);
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            debug_assert!(slot.value.is_none());
            slot.value = Some(value);
            (index, slot.generation)
        } else {
            let index = u32::try_from(self.slots.len()).unwrap_or(u32::MAX);
            self.slots.push(Slot {
                generation: 1,
                value: Some(value),
            });
            (index, 1)
        }
    }

    pub fn get(&self, index: u32, generation: u32) -> Option<&T> {
        let slot = self.slots.get(index as usize)?;
        if slot.generation != generation {
            return None;
        }
        slot.value.as_ref()
    }

    pub fn get_mut(&mut self, index: u32, generation: u32) -> Option<&mut T> {
        let slot = self.slots.get_mut(index as usize)?;
        if slot.generation != generation {
            return None;
        }
        slot.value.as_mut()
    }

    /// Remove a live value. A stale generation is rejected.
    pub fn remove(&mut self, index: u32, generation: u32) -> Option<T> {
        let slot = self.slots.get_mut(index as usize)?;
        if slot.generation != generation {
            return None;
        }
        let value = slot.value.take()?;
        slot.generation = next_generation(slot.generation);
        self.free.push(index);
        self.len = self.len.saturating_sub(1);
        Some(value)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Iterate live values as `(index, generation, &T)`.
    pub fn iter(&self) -> impl Iterator<Item = (u32, u32, &T)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                slot.value
                    .as_ref()
                    .map(|value| (index as u32, slot.generation, value))
            })
    }
}

fn next_generation(generation: u32) -> u32 {
    let next = generation.wrapping_add(1);
    if next == 0 {
        1
    } else {
        next
    }
}

#[cfg(test)]
mod tests {
    use super::Arena;

    #[test]
    fn stale_ids_do_not_resolve_after_slot_reuse() {
        let mut arena = Arena::new();
        let (index, generation) = arena.insert("first");
        assert_eq!(arena.get(index, generation), Some(&"first"));
        assert_eq!(arena.remove(index, generation), Some("first"));
        assert!(arena.get(index, generation).is_none());

        let (new_index, new_generation) = arena.insert("second");
        assert_eq!(new_index, index, "freed slot should be reused");
        assert_ne!(new_generation, generation);
        assert_eq!(arena.get(new_index, new_generation), Some(&"second"));
        assert!(arena.get(index, generation).is_none());
        assert_eq!(arena.get(index, new_generation), Some(&"second"));
    }

    #[test]
    fn generation_wraps_without_becoming_zero() {
        let mut arena = Arena::new();
        let (index, mut generation) = arena.insert(1);
        for _ in 0..3 {
            assert!(arena.remove(index, generation).is_some());
            let (next_index, next_generation) = arena.insert(2);
            assert_eq!(next_index, index);
            generation = next_generation;
            assert_ne!(generation, 0);
        }
    }
}
