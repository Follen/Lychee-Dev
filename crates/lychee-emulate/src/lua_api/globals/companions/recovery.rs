// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/wrath_legacy/companions/recovery.rs, GPL-3.0-only).
use super::{CompanionRecovery, SimState};
#[derive(Clone, Copy)]
struct RecoverySelection {
    latest: u32,
    start: u32,
    duration: u32,
    enable: bool,
}

impl RecoverySelection {
    // Req-13: signed wrapping endpoint comparison; equality overwrites. Enable is
    // sticky only for accepted held own/category candidates, never rejected ones.
    fn accept(&mut self, end: u32, start: u32, duration: u32, held: bool) {
        if (end.wrapping_sub(self.latest) as i32) < 0 {
            return;
        }
        self.latest = end;
        self.start = start;
        self.duration = duration;
        self.enable &= !held;
    }
}

pub(super) fn companion_cooldown_times(sim: &SimState, spell_id: u32, now: u32) -> (f64, f64, f64) {
    if !matches!(
        sim.data_provider.spell_name(spell_id),
        crate::DataLookup::Found { .. }
    ) || sim
        .gameplay
        .companions
        .cooldown_excluded_spells
        .contains(&spell_id)
    {
        return (0.0, 0.0, 1.0);
    }
    let mut selected = RecoverySelection {
        latest: now,
        start: 0,
        duration: 0,
        enable: true,
    };
    // Vec order is explicit host Head/Next order; no HashMap iteration or invented
    // own/category class priority across nodes. Within each: own, category, GCD.
    for history in &sim.gameplay.companions.companion_recovery_history {
        select_own(&mut selected, history, spell_id, now);
        select_category(&mut selected, history, sim, spell_id, now);
        select_start_recovery(&mut selected, history, sim, spell_id);
    }
    (
        f64::from(selected.start) / 1000.0,
        f64::from(selected.duration) / 1000.0,
        if selected.enable { 1.0 } else { 0.0 },
    )
}

fn select_own(
    selected: &mut RecoverySelection,
    history: &CompanionRecovery,
    spell_id: u32,
    now: u32,
) {
    if history.spell_id != spell_id || history.item_id != 0 {
        return;
    }
    if history.recovery_ms == 0 && !history.on_hold {
        return;
    }
    let comparison_start = if history.on_hold {
        now.wrapping_add(1)
    } else {
        history.time_ms
    };
    let (start, duration) = if history.on_hold {
        (now, 1)
    } else {
        (history.time_ms, history.recovery_ms)
    };
    selected.accept(
        comparison_start.wrapping_add(history.recovery_ms),
        start,
        duration,
        history.on_hold,
    );
}

fn select_category(
    selected: &mut RecoverySelection,
    history: &CompanionRecovery,
    sim: &SimState,
    spell_id: u32,
    now: u32,
) {
    const SHARED_CATEGORY_FLAG: u32 = 0x2;
    let same = history.category != 0
        && sim
            .gameplay
            .companions
            .spell_cooldown_categories
            .get(&spell_id)
            == Some(&history.category);
    let shared = sim
        .gameplay
        .companions
        .spell_category_flags
        .get(&history.category)
        .is_some_and(|flags| flags & SHARED_CATEGORY_FLAG != 0);
    if history.category_recovery_ms == 0 || !(same || shared) {
        return;
    }
    let start = if history.on_hold {
        now
    } else {
        history.category_time_ms
    };
    selected.accept(
        start.wrapping_add(history.category_recovery_ms),
        start,
        history.category_recovery_ms,
        history.on_hold,
    );
}

fn select_start_recovery(
    selected: &mut RecoverySelection,
    history: &CompanionRecovery,
    sim: &SimState,
    spell_id: u32,
) {
    let Some(category) = sim
        .gameplay
        .companions
        .spell_start_recovery_categories
        .get(&spell_id)
    else {
        return;
    };
    if *category != history.start_recovery_category || history.start_recovery_ms == 0 {
        return;
    }
    selected.accept(
        history.time_ms.wrapping_add(history.start_recovery_ms),
        history.time_ms,
        history.start_recovery_ms,
        false,
    );
}
