use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Saved positions for the session list. A pin keeps its Active position
/// so unpinning it can put the chat back without disturbing its neighbors.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionOrder {
    active: BTreeMap<i64, i128>,
    pins: Vec<i64>,
    pub working_collapsed: bool,
}

// Session IDs increase on allocation. Leave space between consecutive IDs for
// drags and returns, without depending on wall clocks or file modification time.
const GAP: i128 = 1 << 64;
// Moving above the newest ID still leaves room for the next new session.
const TOP_STEP: i128 = 1 << 32;

impl SessionOrder {
    pub fn from_legacy(ids: &[i64]) -> Self {
        let mut order = Self::default();
        order.spread(ids.iter().copied());
        order
    }

    fn spread(&mut self, ids: impl Iterator<Item = i64>) {
        self.active.clear();
        for (index, id) in ids.filter(|id| *id > 0).enumerate() {
            self.active.insert(id, -(index as i128 + 1) * GAP);
        }
    }

    pub fn position(&self, id: i64) -> i128 {
        self.active
            .get(&id)
            .copied()
            .unwrap_or(i128::from(id) * GAP)
    }

    pub fn pins(&self) -> &[i64] {
        &self.pins
    }

    pub fn pin_position(&self, id: i64) -> Option<usize> {
        self.pins.iter().position(|pin| *pin == id)
    }

    pub fn is_pinned(&self, id: i64) -> bool {
        self.pins.contains(&id)
    }

    pub fn set_pinned(&mut self, id: i64, pinned: bool) -> bool {
        if id <= 0 || self.is_pinned(id) == pinned {
            return false;
        }
        if pinned {
            self.pins.push(id);
        } else {
            self.pins.retain(|pin| *pin != id);
        }
        true
    }

    /// Use the whole catalog so clearing a search cannot undo a move. A drop
    /// onto a pin only changes the pin list. Active ranks survive pinning.
    pub fn move_relative(
        &mut self,
        id: i64,
        target: i64,
        after: bool,
        ids: impl Iterator<Item = i64>,
    ) -> bool {
        if id == target || id <= 0 || target <= 0 {
            return false;
        }
        let mut ids = ids.filter(|id| *id > 0).collect::<Vec<_>>();
        if let Some(index) = self.pin_position(target) {
            if !ids.contains(&id) || !ids.contains(&target) {
                return false;
            }
            if let Some(source) = self.pin_position(id) {
                return crate::folders::reorder(&mut self.pins, source, index, after);
            }
            self.pins.insert(index + usize::from(after), id);
            return true;
        }

        ids.sort_unstable_by_key(|id| self.active_key(*id, false));
        ids.dedup();
        let Some(old) = ids.iter().position(|other| *other == id) else {
            return false;
        };
        ids.remove(old);
        let Some(target) = ids.iter().position(|other| *other == target) else {
            return false;
        };
        let unpinned = self.set_pinned(id, false);
        let new = target + usize::from(after);
        if new == old {
            return unpinned;
        }
        let before = new.checked_sub(1).map(|i| self.position(ids[i]));
        let next = ids.get(new).map(|other| self.position(*other));
        let position = match (before, next) {
            (Some(upper), Some(lower)) => upper.midpoint(lower),
            (Some(upper), None) => upper.saturating_sub(GAP),
            (None, Some(lower)) => lower.saturating_add(TOP_STEP),
            (None, None) => return false,
        };
        if Some(position) == before || Some(position) == next {
            // Repeatedly halving one gap can exhaust it. Only then renumber.
            ids.insert(new, id);
            self.spread(ids.into_iter());
        } else {
            self.active.insert(id, position);
        }
        true
    }

    pub fn return_to_top(&mut self, id: i64, newest_id: i64) -> bool {
        if id <= 0 || self.is_pinned(id) {
            return false;
        }
        let top = self
            .active
            .values()
            .copied()
            .max()
            .unwrap_or_default()
            .max(i128::from(newest_id.max(id)) * GAP);
        self.active.insert(id, top.saturating_add(TOP_STEP));
        true
    }
}

#[cfg(test)]
#[path = "order_tests.rs"]
mod tests;
