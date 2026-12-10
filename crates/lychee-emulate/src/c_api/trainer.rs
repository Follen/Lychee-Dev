// Adapted from Osso/wow-ui-sim@41075c91 (c_api/trainer_service.rs, GPL-3.0-only).

#[derive(Debug, Default)]
pub struct TrainerState {
    pub trainer_type: TrainerType,
    pub categorize_ui: bool,
}
#[repr(u8)]
#[derive(Debug, Default, Copy, Clone)]
pub enum TrainerType {
    #[default]
    General,
    TalentsObsolete,
    Tradeskills,
    Pet,
}
c_ns_fns! { install, "C_Trainer";
    "GetCategorizeTrainerUI" => sim_get!(|h| h.gameplay.trainer.categorize_ui),
    "GetTrainerType" => sim_get!(|h| h.gameplay.trainer.trainer_type as u8 as f64),
    "SetCategorizeTrainerUI" => sim_set!(|h, enabled: bool| h.gameplay.trainer.categorize_ui = enabled),
}
