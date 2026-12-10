use super::Frame;
use crate::fx_hash::FxHashMap;

pub(crate) const MAX_DENSE_SLOTS: u64 = 1 << 20;

#[derive(Debug, Default)]
pub(super) struct WidgetArena {
    // Growing the ID table never moves the large frames or allocates frames for holes.
    pub(super) slots: Vec<Option<Box<Frame>>>,
    pub(super) overflow: FxHashMap<u64, Frame>,
}

impl WidgetArena {
    #[inline]
    pub(super) fn get(&self, &id: &u64) -> Option<&Frame> {
        if id < MAX_DENSE_SLOTS {
            self.slots.get(id as usize)?.as_deref()
        } else {
            self.overflow.get(&id)
        }
    }

    #[inline]
    pub(super) fn get_mut(&mut self, &id: &u64) -> Option<&mut Frame> {
        if id < MAX_DENSE_SLOTS {
            self.slots.get_mut(id as usize)?.as_deref_mut()
        } else {
            self.overflow.get_mut(&id)
        }
    }

    pub(super) fn contains_key(&self, id: &u64) -> bool {
        self.get(id).is_some()
    }

    pub(super) fn insert(&mut self, id: u64, frame: Frame) {
        if id >= MAX_DENSE_SLOTS {
            self.overflow.insert(id, frame);
            return;
        }
        let index = id as usize;
        if self.slots.len() <= index {
            self.slots.resize_with(index + 1, || None);
        }
        self.slots[index] = Some(Box::new(frame));
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &Frame> {
        self.slots
            .iter()
            .filter_map(Option::as_deref)
            .chain(self.overflow.values())
    }

    pub(super) fn iter_mut(&mut self) -> impl Iterator<Item = (u64, &mut Frame)> {
        self.slots
            .iter_mut()
            .enumerate()
            .filter_map(|(id, slot)| Some((id as u64, slot.as_deref_mut()?)))
            .chain(self.overflow.iter_mut().map(|(&id, f)| (id, f)))
    }
}
