// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-xml/src/animation_templates.rs, GPL-3.0-only).
//! Virtual animation definitions, separate from widget and animation-group templates.
use super::{AnimationXml, XmlTemplateStore};
use std::collections::HashMap;

impl XmlTemplateStore {
    pub fn register_animation_template(&mut self, name: &str, animation: AnimationXml) {
        self.animations.insert(name.to_owned(), animation);
    }

    pub fn get_animation_template(&self, name: &str) -> Option<&AnimationXml> {
        self.animations.get(name)
    }

    /// Resolve parents before children, rejecting missing or cyclic definitions.
    pub fn resolve_animation_templates(&self, inherits: &str) -> Result<Vec<AnimationXml>, String> {
        let mut chain = Vec::new();
        let mut visiting = Vec::new();
        for name in inherits
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            append_template(name, &self.animations, &mut visiting, &mut chain)?;
        }
        Ok(chain)
    }
}

fn append_template(
    name: &str,
    templates: &HashMap<String, AnimationXml>,
    visiting: &mut Vec<String>,
    chain: &mut Vec<AnimationXml>,
) -> Result<(), String> {
    if visiting.iter().any(|parent| parent == name) {
        return Err(format!(
            "cyclic animation template inheritance: {} -> {name}",
            visiting.join(" -> ")
        ));
    }
    let template = templates
        .get(name)
        .ok_or_else(|| format!("unknown animation template: {name}"))?;
    visiting.push(name.to_owned());
    if let Some(inherits) = &template.inherits {
        for parent in inherits
            .split(',')
            .map(str::trim)
            .filter(|parent| !parent.is_empty())
        {
            append_template(parent, templates, visiting, chain)?;
        }
    }
    visiting.pop();
    chain.push(template.clone());
    Ok(())
}
