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
    env_for_channel("retail", "12.0.5", 120005)
}

pub fn env_for_channel(alias: &str, build_version: &str, interface_version: u32) -> WowLuaEnv {
    env_for_source(alias, build_version, interface_version, Arc::new(Empty))
}

pub fn env_for_source(
    alias: &str,
    build_version: &str,
    interface_version: u32,
    source: Arc<dyn SourceLayer>,
) -> WowLuaEnv {
    let profile = RuntimeProfile::from_channel_alias(
        alias,
        build_version,
        123,
        interface_version,
        "enUS",
        AlignmentLevel::InterfaceOnly,
    )
    .unwrap();
    let mut env = WowLuaEnv::new(
        SimState::new(
            profile,
            source,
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
