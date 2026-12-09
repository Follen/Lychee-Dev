use lychee_emulate::*;
use std::{rc::Rc, sync::Arc};
struct Empty;
impl SourceLayer for Empty {
    fn read_file(&self, _: SourceOrigin, _: &str) -> Option<Arc<[u8]>> {
        None
    }
    fn resolve_case_insensitive(&self, _: SourceOrigin, _: &str) -> Option<String> {
        None
    }
    fn list_addon_dirs(&self, _: SourceOrigin) -> Vec<String> {
        vec![]
    }
    fn list_addon_tocs(&self, _: SourceOrigin, _: &str) -> Vec<String> {
        vec![]
    }
    fn layer_digest(&self) -> String {
        "empty".into()
    }
}
pub fn env() -> WowLuaEnv {
    let profile = RuntimeProfile::from_channel_alias(
        "retail",
        "12.0.5",
        123,
        120005,
        "enUS",
        AlignmentLevel::InterfaceOnly,
    )
    .unwrap();
    let mut env = WowLuaEnv::new(
        SimState::new(
            profile,
            Arc::new(Empty),
            Arc::new(NullDataProvider),
            Rc::new(FallbackTextMeasurer),
            Arc::new(FallbackIntlProvider),
        )
        .unwrap(),
    )
    .unwrap();
    env.resize(UiSize {
        width: 192.,
        height: 128.,
    })
    .unwrap();
    env
}
