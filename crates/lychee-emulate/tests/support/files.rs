use lychee_emulate::{SourceLayer, SourceOrigin};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
#[derive(Default)]
pub struct Files(
    BTreeMap<String, Arc<[u8]>>,
    pub Option<Arc<lychee_emulate::ApiCatalogOverlay>>,
);
impl Files {
    pub fn add(&mut self, addon: &str, path: &str, bytes: impl AsRef<[u8]>) {
        self.0.insert(
            format!("Interface/AddOns/{addon}/{path}"),
            Arc::from(bytes.as_ref()),
        );
    }
}
impl SourceLayer for Files {
    fn list_addon_dirs(&self, origin: SourceOrigin) -> Vec<String> {
        self.0
            .keys()
            .filter(|p| {
                p.split('/').nth(2).is_some_and(|n| {
                    n.starts_with("Blizzard_") == (origin == SourceOrigin::Blizzard)
                })
            })
            .map(|p| p.split('/').nth(2).unwrap().to_owned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
    fn list_addon_tocs(&self, _: SourceOrigin, name: &str) -> Vec<String> {
        self.0
            .keys()
            .filter(|p| p.ends_with(".toc") && p.split('/').nth(2) == Some(name))
            .cloned()
            .collect()
    }
    fn read_file(&self, _: SourceOrigin, path: &str) -> Option<Arc<[u8]>> {
        self.0.get(path).cloned()
    }
    fn resolve_case_insensitive(&self, _: SourceOrigin, path: &str) -> Option<String> {
        self.0
            .keys()
            .find(|p| p.eq_ignore_ascii_case(path))
            .cloned()
    }
    fn api_catalog(&self) -> Option<Arc<lychee_emulate::ApiCatalogOverlay>> {
        self.1.clone()
    }
    fn layer_digest(&self) -> String {
        "memory".into()
    }
}
