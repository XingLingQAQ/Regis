use serde::{Deserialize, Serialize};

use crate::{
    RegError, RegPath, RegResult, RegValue, RegValueData,
    model::PrivilegeLevel,
    model::TargetStatus,
    path::{CanonicalPath, PathResolver, RegView},
    reg_format::{RegDocument, RegOperation},
    shield::{RiskAssessment, Shield},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TweakRecipe {
    pub id: String,
    pub title: String,
    pub description: String,
    pub required_privilege: PrivilegeLevel,
    pub restart: RestartRequirement,
    pub operations: Vec<RegOperation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestartRequirement {
    None,
    Explorer,
    SignOut,
    Reboot,
}

impl TweakRecipe {
    pub fn from_json(json: &str) -> RegResult<Self> {
        let recipe: Self = serde_json::from_str(json)?;
        recipe.validate()?;
        Ok(recipe)
    }

    pub fn validate(&self) -> RegResult<()> {
        if self.id.trim().is_empty() || self.title.trim().is_empty() || self.operations.is_empty() {
            return Err(RegError::parse(
                "recipe requires an ID, a title, and at least one operation",
            ));
        }
        Ok(())
    }

    pub fn document(&self) -> RegDocument {
        RegDocument {
            operations: self.operations.clone(),
        }
    }

    /// Keys which must already exist; an explicit earlier creation satisfies
    /// that prerequisite. A recipe must never create a missing key implicitly.
    pub fn required_keys(&self) -> Vec<&RegPath> {
        let mut required = std::collections::BTreeSet::new();
        let mut created = std::collections::BTreeSet::new();
        for operation in &self.operations {
            let path = operation.path();
            if matches!(operation, RegOperation::CreateKey { .. }) {
                created.insert(path);
                continue;
            }
            if !created.contains(path) {
                required.insert(path);
            }
            if matches!(operation, RegOperation::DeleteKey { .. }) {
                created.retain(|candidate| !candidate.is_within(path));
            }
        }
        required.into_iter().collect()
    }

    pub fn risks(
        &self,
        resolver: &PathResolver,
        view: RegView,
        shield: &Shield,
        mut status: impl FnMut(&CanonicalPath) -> RegResult<TargetStatus>,
    ) -> RegResult<Vec<RiskAssessment>> {
        self.operations
            .iter()
            .map(|op| Ok(shield.assess(&resolver.resolve(op.path(), view, &mut status)?)))
            .collect()
    }
}

pub fn builtin_recipes() -> Vec<TweakRecipe> {
    vec![
        dword_recipe(
            "show-file-extensions",
            "Show file extensions",
            "Display extensions in Explorer; hiding them can disguise executable files.",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
            "HideFileExt",
            0,
        ),
        dword_recipe(
            "show-hidden-files",
            "Show hidden files",
            "Display hidden files in Explorer without exposing protected operating-system files.",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
            "Hidden",
            1,
        ),
        dword_recipe(
            "disable-taskbar-animations",
            "Disable taskbar animations",
            "Reduce taskbar motion for a less distracting desktop.",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
            "TaskbarAnimations",
            0,
        ),
        dword_recipe(
            "disable-transparency",
            "Disable desktop transparency",
            "Use opaque desktop surfaces; the effect depends on the Windows version and theme.",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "EnableTransparency",
            0,
        ),
        TweakRecipe {
            id: "shorter-menu-delay".into(),
            title: "Shorter menu delay".into(),
            description: "Set the menu-show delay to 100 ms. Sign out to apply consistently."
                .into(),
            required_privilege: PrivilegeLevel::Standard,
            restart: RestartRequirement::SignOut,
            operations: vec![RegOperation::SetValue {
                path: RegPath::parse(r"HKCU\Control Panel\Desktop").expect("built-in path"),
                value: RegValue::new("MenuShowDelay", RegValueData::string("100")),
            }],
        },
    ]
}

fn dword_recipe(
    id: &str,
    title: &str,
    description: &str,
    path: &str,
    name: &str,
    data: u32,
) -> TweakRecipe {
    TweakRecipe {
        id: id.into(),
        title: title.into(),
        description: description.into(),
        required_privilege: PrivilegeLevel::Standard,
        restart: RestartRequirement::Explorer,
        operations: vec![RegOperation::SetValue {
            path: RegPath::parse(path).expect("built-in path"),
            value: RegValue::new(name, RegValueData::Dword(data)),
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shield::RiskTier;
    use std::collections::HashSet;

    #[test]
    fn builtins_expose_the_target_until_an_explicit_creation() {
        for mut recipe in builtin_recipes() {
            let path = recipe.operations[0].path().clone();
            assert_eq!(recipe.required_keys(), vec![&path]);
            recipe
                .operations
                .insert(0, RegOperation::CreateKey { path });
            assert!(recipe.required_keys().is_empty());
        }
    }

    #[test]
    fn builtins_are_unique_json_round_trippable_and_not_hard_blocked() {
        let mut ids = HashSet::new();
        for recipe in builtin_recipes() {
            recipe.validate().unwrap();
            assert!(ids.insert(recipe.id.clone()));
            let json = serde_json::to_string(&recipe).unwrap();
            assert_eq!(TweakRecipe::from_json(&json).unwrap(), recipe);
            let resolver = PathResolver {
                current_user_sid: "S-1-5-18".into(),
            };
            assert!(
                recipe
                    .risks(&resolver, RegView::Bits64, &Shield::new(), |_| Ok(
                        TargetStatus::Missing
                    ))
                    .unwrap()
                    .iter()
                    .all(|risk| risk.tier != RiskTier::T0)
            );
        }
    }

    #[test]
    fn json_rejects_invalid_paths_and_incomplete_recipes() {
        assert!(TweakRecipe::from_json("{}").is_err());
        let mut recipe = builtin_recipes().remove(0);
        recipe.operations.clear();
        assert!(TweakRecipe::from_json(&serde_json::to_string(&recipe).unwrap()).is_err());
    }
}
