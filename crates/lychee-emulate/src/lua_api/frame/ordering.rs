// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/state_render.rs, GPL-3.0-only).
use super::super::SimState;

impl SimState {
    pub(crate) fn raised_frame_level(&self, id: u64) -> u64 {
        std::iter::successors(self.widgets.get(id), |f| {
            f.parent_id.and_then(|id| self.widgets.get(id))
        })
        .take_while(|f| !matches!(f.name.as_deref(), Some("UIParent" | "WorldFrame")))
        .filter(|f| f.toplevel)
        .find_map(|f| self.top_levels.get(&f.id).copied())
        .unwrap_or(0)
    }
    pub(crate) fn top_level_visibility(&mut self, id: u64, visible: bool) {
        if visible && self.widgets.get(id).is_some_and(|f| f.toplevel) {
            self.show_sequence = self.show_sequence.saturating_add(1);
            self.top_levels.insert(id, self.show_sequence);
        } else {
            self.top_levels.remove(&id);
        }
    }
    pub(crate) fn raise_frame(&mut self, id: u64) {
        self.change_order(id, true);
    }
    pub(crate) fn lower_frame(&mut self, id: u64) {
        self.change_order(id, false);
    }
    fn change_order(&mut self, id: u64, raise: bool) {
        let Some(f) = self.widgets.get(id) else {
            return;
        };
        let siblings = self
            .widgets
            .iter_ids()
            .filter(|&other| other != id)
            .filter_map(|i| self.widgets.get(i))
            .filter(|other| {
                other.parent_id == f.parent_id
                    && other.frame_strata == f.frame_strata
                    && other.frame_level == f.frame_level
            })
            .map(|f| f.raise_order);
        let order = if raise {
            siblings.max().unwrap_or(0).saturating_add(1)
        } else {
            siblings.min().unwrap_or(0).saturating_sub(1)
        };
        let toplevel = f.toplevel && f.visible;
        if let Some(f) = self.widgets.get_mut_visual(id) {
            f.raise_order = order;
        }
        if raise && toplevel {
            self.top_level_visibility(id, true);
        }
    }
}
