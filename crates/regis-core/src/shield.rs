use crate::path::{CanonicalPath, CanonicalRoot, RemoteRoot};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RiskTier {
    T0,
    T1,
    T2,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleMatch {
    pub name: String,
    pub consequence: String,
    pub tier: RiskTier,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiskAssessment {
    pub tier: RiskTier,
    pub rules: Vec<RuleMatch>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleRoot {
    Machine,
    Users,
    Exact(CanonicalRoot),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShieldRule {
    pub root: RuleRoot,
    pub subkey: Vec<u16>,
    pub risk: RuleMatch,
}

#[derive(Debug, Default)]
pub struct Shield {
    custom: Vec<ShieldRule>,
    offline: BTreeMap<String, CanonicalPath>,
}

impl Shield {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn append_rule(&mut self, rule: ShieldRule) {
        self.custom.push(rule);
    }

    /// Identity must come from a trusted hive loader, never from the filename.
    pub fn identify_offline_hive(
        &mut self,
        id: String,
        mounted_as: CanonicalPath,
    ) -> crate::RegResult<()> {
        mounted_as.validate()?;
        if matches!(mounted_as.root, CanonicalRoot::OfflineHive(_)) {
            return Err(crate::RegError::InvalidPath(
                "offline identity must be a machine or user path".into(),
            ));
        }
        self.offline.insert(id.to_uppercase(), mounted_as);
        Ok(())
    }

    pub fn assess(&self, path: &CanonicalPath) -> RiskAssessment {
        let original = path;
        let projected;
        let mut unidentified = false;
        let path = match &path.root {
            CanonicalRoot::OfflineHive(id) => match self.offline.get(&id.to_uppercase()) {
                Some(base) => {
                    projected = CanonicalPath {
                        root: base.root.clone(),
                        view: path.view,
                        subkey: [
                            base.subkey.as_slice(),
                            if base.subkey.is_empty() || path.subkey.is_empty() {
                                &[]
                            } else {
                                &[92]
                            },
                            &path.subkey,
                        ]
                        .concat(),
                    };
                    &projected
                }
                None => {
                    unidentified = true;
                    path
                }
            },
            _ => path,
        };
        let parts = security_components(&path.subkey);
        let original_parts = security_components(&original.subkey);
        let matches = |rule: &&ShieldRule| {
            root_matches(&rule.root, path) && related(&parts, &security_components(&rule.subkey))
        };
        let mut rules: Vec<_> = builtin_rules()
            .iter()
            .filter(matches)
            .chain(self.custom.iter().filter(|rule| {
                matches(rule)
                    || root_matches(&rule.root, original)
                        && related(&original_parts, &security_components(&rule.subkey))
            }))
            .map(|rule| rule.risk.clone())
            .collect();
        if unidentified {
            rules.push(RuleMatch {
                name: "Unidentified offline hive".into(),
                tier: RiskTier::T0,
                consequence: "The hive may contain boot, account, or security data.".into(),
            });
        }
        RiskAssessment {
            tier: rules.iter().map(|r| r.tier).min().unwrap_or(RiskTier::T2),
            rules,
        }
    }

    pub fn assess_rename(&self, source: &CanonicalPath, target: &CanonicalPath) -> RiskAssessment {
        let mut assessment = self.assess(source);
        let other = self.assess(target);
        assessment.tier = assessment.tier.min(other.tier);
        for rule in other.rules {
            if !assessment.rules.contains(&rule) {
                assessment.rules.push(rule);
            }
        }
        assessment
    }

    pub fn assess_all<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a CanonicalPath>,
    ) -> RiskAssessment {
        let mut result = RiskAssessment {
            tier: RiskTier::T2,
            rules: vec![],
        };
        for path in paths {
            let risk = self.assess(path);
            result.tier = result.tier.min(risk.tier);
            for rule in risk.rules {
                if !result.rules.contains(&rule) {
                    result.rules.push(rule);
                }
            }
        }
        result
    }
}

fn root_matches(root: &RuleRoot, path: &CanonicalPath) -> bool {
    match root {
        RuleRoot::Machine => matches!(
            path.root,
            CanonicalRoot::Hklm
                | CanonicalRoot::Remote {
                    root: RemoteRoot::Hklm,
                    ..
                }
        ),
        RuleRoot::Users => matches!(
            path.root,
            CanonicalRoot::Hku(_)
                | CanonicalRoot::Remote {
                    root: RemoteRoot::Hku(_),
                    ..
                }
        ),
        RuleRoot::Exact(root) => {
            let left = CanonicalPath {
                root: root.clone(),
                view: path.view,
                subkey: vec![],
            };
            let right = CanonicalPath {
                subkey: vec![],
                ..path.clone()
            };
            left == right
        }
    }
}

pub(crate) fn security_components(units: &[u16]) -> Vec<Vec<u16>> {
    let mut parts: Vec<_> = units
        .split(|u| *u == 92)
        .filter(|s| !s.is_empty())
        .map(super::path::canonical_fold)
        .filter(|s| s.as_slice() != ascii("WOW6432NODE"))
        .collect();
    if parts.first().is_some_and(|p| p == &ascii("SYSTEM"))
        && let Some(set) = parts.get_mut(1)
        && set.len() == 13
        && set.starts_with(&ascii("CONTROLSET"))
        && set[10..].iter().all(|u| (48..=57).contains(u))
    {
        *set = ascii("CURRENTCONTROLSET");
    }
    parts
}

fn ascii(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn related(a: &[Vec<u16>], b: &[Vec<u16>]) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub fn builtin_rules() -> Vec<ShieldRule> {
    let mut rules = Vec::new();
    let mut add = |root, tier, name: &str, path: &str, consequence: &str| {
        rules.push(ShieldRule {
            root,
            subkey: ascii(path),
            risk: RuleMatch {
                name: name.into(),
                consequence: consequence.into(),
                tier,
            },
        });
    };
    for (name, path, consequence) in [
        (
            "SAM",
            "SAM",
            "Changing the account database can destroy accounts and authentication.",
        ),
        (
            "SECURITY",
            "SECURITY",
            "Changing security policy or secrets can compromise authentication.",
        ),
        (
            "BCD",
            "BCD00000000",
            "Changing boot configuration can prevent Windows from starting.",
        ),
        (
            "Select",
            r"SYSTEM\Select",
            "Changing control-set selection can make Windows unbootable.",
        ),
        (
            "Setup",
            r"SYSTEM\Setup",
            "Changing setup state can break startup or run setup commands.",
        ),
        (
            "Services",
            r"SYSTEM\CurrentControlSet\Services",
            "Changing services or boot drivers can disable security or break startup.",
        ),
    ] {
        add(RuleRoot::Machine, RiskTier::T0, name, path, consequence);
    }
    for name in [
        "Lsa",
        "SecurityProviders",
        "Session Manager",
        "SafeBoot",
        "Class",
        "Terminal Server",
    ] {
        add(
            RuleRoot::Machine,
            RiskTier::T0,
            name,
            &format!(r"SYSTEM\CurrentControlSet\Control\{name}"),
            "Changing system control settings can compromise authentication, drivers, or startup.",
        );
    }
    for (name, consequence) in [
        (
            "Winlogon",
            "Changing sign-in initialization can prevent sign-in or execute code.",
        ),
        (
            "Image File Execution Options",
            "Debugger and image options can hijack executable launches.",
        ),
        (
            "SilentProcessExit",
            "Process-exit monitoring can execute attacker-selected programs.",
        ),
        (
            "Windows",
            "Global DLL loading and initialization settings can inject code into processes.",
        ),
    ] {
        add(
            RuleRoot::Machine,
            RiskTier::T0,
            name,
            &format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\{name}"),
            consequence,
        );
    }
    add(
        RuleRoot::Machine,
        RiskTier::T0,
        "System policies",
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System",
        "Changing UAC and sign-in policy can weaken system security.",
    );
    for path in [
        r"SOFTWARE\Microsoft\Windows Defender",
        r"SOFTWARE\Policies\Microsoft\Windows Defender",
    ] {
        add(
            RuleRoot::Machine,
            RiskTier::T0,
            "Windows Defender",
            path,
            "Changing Defender settings can disable malware protection.",
        );
    }
    for root in [RuleRoot::Machine, RuleRoot::Users] {
        for name in ["Run", "RunOnce", "RunOnceEx"] {
            add(
                root.clone(),
                RiskTier::T1,
                name,
                &format!(r"Software\Microsoft\Windows\CurrentVersion\{name}"),
                "Commands execute at sign-in.",
            );
        }
        for (name, path, consequence) in [
            (
                "Explorer Run",
                r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer\Run",
                "Policy commands execute at sign-in.",
            ),
            (
                "Classes",
                r"Software\Classes",
                "Changing file associations or COM registration can redirect program execution.",
            ),
            (
                "Policies",
                r"Software\Policies",
                "Changing policy can weaken restrictions or alter managed behavior.",
            ),
            (
                "Windows policies",
                r"Software\Microsoft\Windows\CurrentVersion\Policies",
                "Changing Windows policy can alter security and Explorer behavior.",
            ),
        ] {
            add(root.clone(), RiskTier::T1, name, path, consequence);
        }
    }
    for name in ["Winlogon", "Windows"] {
        add(
            RuleRoot::Users,
            RiskTier::T1,
            name,
            &format!(r"Software\Microsoft\Windows NT\CurrentVersion\{name}"),
            "Per-user initialization settings can execute code at sign-in.",
        );
    }
    for name in ["Environment", "Volatile Environment"] {
        add(
            RuleRoot::Users,
            RiskTier::T1,
            name,
            name,
            "Environment variables can redirect executable or DLL lookup.",
        );
    }
    add(
        RuleRoot::Machine,
        RiskTier::T1,
        "TaskCache",
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Schedule\TaskCache",
        "Changing scheduler metadata can disable tasks or establish persistence.",
    );
    rules
}

pub fn known_key_notes(path: &CanonicalPath) -> Vec<&'static crate::model::KnownKeyNote> {
    if matches!(path.root, CanonicalRoot::OfflineHive(_)) {
        return vec![];
    }
    let parts = security_components(&path.subkey);
    crate::model::KNOWN_KEY_NOTES
        .iter()
        .filter(|note| {
            let base = security_components(&ascii(note.subkey));
            let user = matches!(
                path.root,
                CanonicalRoot::Hku(_)
                    | CanonicalRoot::Remote {
                        root: RemoteRoot::Hku(_),
                        ..
                    }
            );
            (note.name != "Environment" || user)
                && (note.name != "Services" && note.name != "System Environment" || !user)
                && parts.starts_with(&base)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::RegView;
    fn path(root: CanonicalRoot, text: &str) -> CanonicalPath {
        CanonicalPath::new(root, RegView::Bits64, ascii(text)).unwrap()
    }

    #[test]
    fn every_builtin_matches_self_descendants_and_ancestors_not_siblings() {
        let shield = Shield::new();
        for rule in builtin_rules() {
            let root = match rule.root {
                RuleRoot::Machine => CanonicalRoot::Hklm,
                _ => CanonicalRoot::Hku("S-1-5-18".into()),
            };
            let p = CanonicalPath::new(root, RegView::Bits64, rule.subkey.clone()).unwrap();
            for test in [
                p.clone(),
                p.join(&ascii("Child")).unwrap(),
                p.parent().unwrap(),
            ] {
                assert!(shield.assess(&test).rules.contains(&rule.risk), "{test}");
            }
            let mut sibling = p;
            sibling.subkey.extend(ascii("Backup"));
            assert!(!shield.assess(&sibling).rules.contains(&rule.risk));
        }
    }

    #[test]
    fn aliases_rename_and_views_do_not_bypass_rules() {
        let shield = Shield::new();
        for set in ["CurrentControlSet", "ControlSet001", "ControlSet999"] {
            let mut p = path(CanonicalRoot::Hklm, &format!(r"SYSTEM\{set}\Services"));
            for view in [RegView::Bits32, RegView::Bits64] {
                p.view = view;
                assert_eq!(shield.assess(&p).tier, RiskTier::T0);
            }
        }
        let safe = path(CanonicalRoot::Hklm, r"SOFTWARE\Acme");
        let critical = path(
            CanonicalRoot::Hklm,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows NT\CurrentVersion\Winlogon",
        );
        assert_eq!(shield.assess(&safe).tier, RiskTier::T2);
        assert_eq!(shield.assess_rename(&safe, &critical).tier, RiskTier::T0);
        assert_eq!(shield.assess_rename(&critical, &safe).tier, RiskTier::T0);
        assert_eq!(
            shield
                .assess(&path(
                    CanonicalRoot::Hku("sid".into()),
                    r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon"
                ))
                .tier,
            RiskTier::T1
        );
    }

    #[test]
    fn custom_rules_are_additive_and_offline_requires_identification() {
        let mut shield = Shield::new();
        let p = path(CanonicalRoot::Hklm, "SAM");
        shield.append_rule(ShieldRule {
            root: RuleRoot::Machine,
            subkey: ascii("SAM"),
            risk: RuleMatch {
                name: "custom".into(),
                consequence: "custom warning".into(),
                tier: RiskTier::T2,
            },
        });
        assert_eq!(shield.assess(&p).tier, RiskTier::T0);
        let offline = path(CanonicalRoot::OfflineHive("loaded".into()), "Acme");
        assert_eq!(shield.assess(&offline).tier, RiskTier::T0);
        shield
            .identify_offline_hive("loaded".into(), path(CanonicalRoot::Hklm, "SOFTWARE"))
            .unwrap();
        assert_eq!(shield.assess(&offline).tier, RiskTier::T2);
        assert_eq!(
            shield
                .assess(&path(
                    CanonicalRoot::OfflineHive("loaded".into()),
                    r"Microsoft\Windows Defender"
                ))
                .tier,
            RiskTier::T0
        );
    }

    #[test]
    fn remote_targets_and_exact_offline_custom_rules_are_not_bypassed() {
        let mut shield = Shield::new();
        let remote = CanonicalRoot::Remote {
            machine: "pc".into(),
            machine_guid: "guid".into(),
            root: RemoteRoot::Hklm,
        };
        assert_eq!(shield.assess(&path(remote, "SAM")).tier, RiskTier::T0);
        let root = CanonicalRoot::OfflineHive("mounted".into());
        let p = path(root.clone(), "Acme");
        let risk = RuleMatch {
            name: "custom offline".into(),
            consequence: "sensitive".into(),
            tier: RiskTier::T0,
        };
        shield.append_rule(ShieldRule {
            root: RuleRoot::Exact(root),
            subkey: ascii("Acme"),
            risk: risk.clone(),
        });
        assert!(shield.assess(&p).rules.contains(&risk));
        shield
            .identify_offline_hive("mounted".into(), path(CanonicalRoot::Hklm, "Software"))
            .unwrap();
        assert!(shield.assess(&p).rules.contains(&risk));
        assert_eq!(shield.assess(&p).tier, RiskTier::T0);
    }

    #[test]
    fn notes_are_offline_and_component_bounded() {
        for note in crate::model::KNOWN_KEY_NOTES {
            let root = if note.name == "Environment" {
                CanonicalRoot::Hku("sid".into())
            } else {
                CanonicalRoot::Hklm
            };
            assert!(known_key_notes(&path(root, note.subkey)).contains(&note));
        }
        assert!(
            known_key_notes(&path(
                CanonicalRoot::Hklm,
                r"Software\Microsoft\Windows\CurrentVersion\RunBackup"
            ))
            .is_empty()
        );
    }
}
