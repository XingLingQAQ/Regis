use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    path::{CanonicalPath, RegView},
    shield::RiskTier,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AppScope {
    Machine,
    User,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppEntry {
    pub id: String,
    pub display_name: String,
    pub publisher: Option<String>,
    pub version: Option<String>,
    pub install_location: Option<String>,
    pub display_icon: Option<String>,
    pub uninstall_key: Option<CanonicalPath>,
    pub reg_view: RegView,
    pub scope: AppScope,
    pub exe_names: Vec<String>,
    #[serde(default)]
    pub footprint_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AppFootprintCategory {
    SoftwareConfig,
    UninstallAndAppPaths,
    StartupAndServices,
    AssociationsAndShell,
    SystemTraces,
}

impl AppFootprintCategory {
    pub const ALL: [Self; 5] = [
        Self::SoftwareConfig,
        Self::UninstallAndAppPaths,
        Self::StartupAndServices,
        Self::AssociationsAndShell,
        Self::SystemTraces,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MatchConfidence {
    Exact,
    Heuristic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppFootprintItem {
    pub path: CanonicalPath,
    pub value_name: Option<String>,
    pub value_preview: Option<String>,
    pub category: AppFootprintCategory,
    pub confidence: MatchConfidence,
    pub risk_tier: RiskTier,
    pub match_reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppFilterTarget {
    Installed(Box<AppEntry>),
    Keyword(String),
}

impl AppFilterTarget {
    pub fn installed(entry: AppEntry) -> Self {
        Self::Installed(Box::new(entry))
    }

    pub fn keyword(keyword: impl Into<String>) -> Self {
        Self::Keyword(keyword.into())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppFilterQuery {
    pub categories: Vec<AppFootprintCategory>,
    pub confidence: Option<MatchConfidence>,
    pub risk_tiers: Vec<RiskTier>,
    pub keyword: Option<String>,
}

impl AppFilterQuery {
    pub fn matches(&self, item: &AppFootprintItem) -> bool {
        if !self.categories.is_empty() && !self.categories.contains(&item.category) {
            return false;
        }
        if let Some(confidence) = self.confidence
            && item.confidence != confidence
        {
            return false;
        }
        if !self.risk_tiers.is_empty() && !self.risk_tiers.contains(&item.risk_tier) {
            return false;
        }
        if let Some(keyword) = self.keyword.as_deref() {
            let trimmed = keyword.trim();
            if !trimmed.is_empty() {
                let needle = trimmed.to_ascii_lowercase();
                let path_hit = item.path.to_string().to_ascii_lowercase().contains(&needle);
                let name_hit = item
                    .value_name
                    .as_deref()
                    .is_some_and(|v| v.to_ascii_lowercase().contains(&needle));
                let preview_hit = item
                    .value_preview
                    .as_deref()
                    .is_some_and(|v| v.to_ascii_lowercase().contains(&needle));
                let reason_hit = item.match_reason.to_ascii_lowercase().contains(&needle);
                if !(path_hit || name_hit || preview_hit || reason_hit) {
                    return false;
                }
            }
        }
        true
    }

    pub fn filter<'a>(&self, items: &'a [AppFootprintItem]) -> Vec<&'a AppFootprintItem> {
        items.iter().filter(|item| self.matches(item)).collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppFootprintSummary {
    pub total: usize,
    pub exact_count: usize,
    pub heuristic_count: usize,
    pub t0_count: usize,
    pub t1_count: usize,
    pub t2_count: usize,
    pub by_category: BTreeMap<AppFootprintCategory, usize>,
}

impl AppFootprintSummary {
    pub fn from_items(items: &[AppFootprintItem]) -> Self {
        let mut summary = Self {
            total: items.len(),
            ..Self::default()
        };
        for item in items {
            match item.confidence {
                MatchConfidence::Exact => summary.exact_count += 1,
                MatchConfidence::Heuristic => summary.heuristic_count += 1,
            }
            match item.risk_tier {
                RiskTier::T0 => summary.t0_count += 1,
                RiskTier::T1 => summary.t1_count += 1,
                RiskTier::T2 => summary.t2_count += 1,
            }
            *summary.by_category.entry(item.category).or_insert(0) += 1;
        }
        summary
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppScanProgress {
    pub category: AppFootprintCategory,
    pub scanned_keys: u64,
    pub matched_items: u64,
    pub current_path: Option<CanonicalPath>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::CanonicalRoot;

    fn sample_item(
        subkey: &str,
        value_name: Option<&str>,
        value_preview: Option<&str>,
        category: AppFootprintCategory,
        confidence: MatchConfidence,
        risk_tier: RiskTier,
    ) -> AppFootprintItem {
        AppFootprintItem {
            path: CanonicalPath::new(
                CanonicalRoot::Hklm,
                RegView::Bits64,
                subkey.encode_utf16().collect(),
            )
            .unwrap(),
            value_name: value_name.map(str::to_owned),
            value_preview: value_preview.map(str::to_owned),
            category,
            confidence,
            risk_tier,
            match_reason: "matched".into(),
        }
    }

    #[test]
    fn filter_query_and_summary_aggregate_accurately() {
        let items = vec![
            sample_item(
                r"Software\Acme\Tool",
                None,
                None,
                AppFootprintCategory::SoftwareConfig,
                MatchConfidence::Exact,
                RiskTier::T2,
            ),
            sample_item(
                r"SYSTEM\CurrentControlSet\Services\AcmeSvc",
                Some("ImagePath"),
                Some(r"C:\Program Files\Acme\acme.exe"),
                AppFootprintCategory::StartupAndServices,
                MatchConfidence::Exact,
                RiskTier::T0,
            ),
            sample_item(
                r"Software\Microsoft\Windows\CurrentVersion\Run",
                Some("AcmeHelper"),
                Some(r"C:\Temp\acme_helper.exe"),
                AppFootprintCategory::StartupAndServices,
                MatchConfidence::Heuristic,
                RiskTier::T1,
            ),
        ];

        let summary = AppFootprintSummary::from_items(&items);
        assert_eq!(summary.total, 3);
        assert_eq!(summary.exact_count, 2);
        assert_eq!(summary.heuristic_count, 1);
        assert_eq!(summary.t0_count, 1);
        assert_eq!(summary.t1_count, 1);
        assert_eq!(summary.t2_count, 1);
        assert_eq!(
            summary
                .by_category
                .get(&AppFootprintCategory::SoftwareConfig),
            Some(&1)
        );
        assert_eq!(
            summary
                .by_category
                .get(&AppFootprintCategory::StartupAndServices),
            Some(&2)
        );

        let query = AppFilterQuery {
            categories: vec![AppFootprintCategory::StartupAndServices],
            confidence: Some(MatchConfidence::Exact),
            risk_tiers: vec![RiskTier::T0],
            keyword: Some("imagepath".into()),
        };
        let filtered = query.filter(&items);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].value_name.as_deref(), Some("ImagePath"));
    }

    #[test]
    fn app_footprint_models_round_trip_serde() {
        let entry = AppEntry {
            id: "machine:acme-tool".into(),
            display_name: "Acme Tool".into(),
            publisher: Some("Acme Corp".into()),
            version: Some("1.2.3".into()),
            install_location: Some(r"C:\Program Files\Acme\Tool".into()),
            display_icon: Some(r"C:\Program Files\Acme\Tool\acme.exe,0".into()),
            uninstall_key: Some(
                CanonicalPath::new(
                    CanonicalRoot::Hklm,
                    RegView::Bits64,
                    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AcmeTool"
                        .encode_utf16()
                        .collect(),
                )
                .unwrap(),
            ),
            reg_view: RegView::Bits64,
            scope: AppScope::Machine,
            exe_names: vec!["acme.exe".into()],
            footprint_count: 0,
        };
        let target = AppFilterTarget::installed(entry);
        let json = serde_json::to_string(&target).unwrap();
        assert_eq!(
            serde_json::from_str::<AppFilterTarget>(&json).unwrap(),
            target
        );
    }
}
