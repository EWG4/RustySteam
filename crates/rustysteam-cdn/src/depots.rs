//! Picking the depots of an app that apply to this machine.

use rustysteam_proto::kv::{Object, Value};
use rustysteam_proto::{AppInfo, Entitlements};

pub const PUBLIC_BRANCH: &str = "public";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepotInfo {
    pub id: u32,
    /// The app that the depot is requested from. Differs for shared components.
    pub source_app: u32,
    /// The branch that the manifest belongs to.
    pub branch: String,
    pub manifest_id: u64,
    /// Installed size according to Steam, 0 when unknown.
    pub size: u64,
    pub platforms: Vec<String>,
    pub architecture: Option<String>,
    pub language: Option<String>,
    /// Set for depots that belong to a DLC.
    pub dlc_app: Option<u32>,
}

impl DepotInfo {
    fn parse(app: u32, id: u32, depot: &Object, branch: &str) -> Option<Self> {
        // Depots shared from another app, such as redistributables, are not part of this one.
        if depot.get("depotfromapp").is_some() {
            return None;
        }
        // Depots that a branch does not change only have an entry for the public one.
        let manifests = depot.object("manifests")?;
        let (branch, entry) = match manifests.get(branch) {
            Some(entry) => (branch, entry),
            None => (PUBLIC_BRANCH, manifests.get(PUBLIC_BRANCH)?),
        };
        let (manifest_id, size) = match entry {
            Value::Object(manifest) => (
                manifest.parsed("gid")?,
                manifest.parsed("size").unwrap_or_default(),
            ),
            Value::Text(id) => (id.parse().ok()?, 0),
        };
        let config = |key| {
            depot
                .object("config")
                .and_then(|config| config.text(key))
                .filter(|text| !text.is_empty())
        };
        Some(Self {
            id,
            source_app: app,
            branch: branch.to_owned(),
            manifest_id,
            size,
            platforms: config("oslist")
                .unwrap_or_default()
                .split(',')
                .filter(|name| !name.is_empty())
                .map(|name| name.trim().to_owned())
                .collect(),
            architecture: config("osarch").map(str::to_owned),
            language: config("language").map(str::to_owned),
            dlc_app: depot.parsed("dlcappid"),
        })
    }
}

/// All depots with content on `branch`.
pub fn list(app: &AppInfo, branch: &str) -> Vec<DepotInfo> {
    app.data
        .object("depots")
        .into_iter()
        .flat_map(Object::numbered)
        .filter_map(|(id, value)| DepotInfo::parse(app.id, id, value.as_object()?, branch))
        .collect()
}

/// Components that an app takes from another one, such as Visual C++: app and depot.
pub fn shared(app: &AppInfo) -> Vec<(u32, u32)> {
    let depots = app.data.object("depots").into_iter();
    depots
        .flat_map(Object::numbered)
        .filter_map(|(id, value)| Some((value.as_object()?.parsed("depotfromapp")?, id)))
        .filter(|(source, _)| *source != app.id)
        .collect()
}

/// What to download for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    pub os: String,
    pub architecture: String,
    pub language: String,
}

impl Platform {
    /// The machine this program was built for.
    pub fn current(language: impl Into<String>) -> Self {
        Self {
            os: std::env::consts::OS.to_owned(),
            architecture: if cfg!(target_pointer_width = "64") {
                "64".to_owned()
            } else {
                "32".to_owned()
            },
            language: language.into(),
        }
    }

    pub fn matches(&self, depot: &DepotInfo) -> bool {
        (depot.platforms.is_empty() || depot.platforms.contains(&self.os))
            && depot
                .architecture
                .as_ref()
                .is_none_or(|architecture| *architecture == self.architecture)
            && depot
                .language
                .as_ref()
                .is_none_or(|language| *language == self.language)
    }

    /// The depots of `app` that fit this platform and that the account is licensed for.
    pub fn select(&self, app: &AppInfo, owned: &Entitlements, branch: &str) -> Vec<DepotInfo> {
        list(app, branch)
            .into_iter()
            .filter(|depot| {
                self.matches(depot)
                    && owned.owns_depot(depot.id)
                    && depot.dlc_app.is_none_or(|dlc| owned.owns_app(dlc))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> AppInfo {
        AppInfo::from_buffer(
            10,
            1,
            br#""appinfo" { "depots" {
                "11" { "config" { "oslist" "windows" "osarch" "64" }
                       "manifests" { "public" { "gid" "111" "size" "5" } "beta" { "gid" "112" } } }
                "12" { "config" { "oslist" "linux" } "manifests" { "public" "121" } }
                "13" { "config" { "language" "german" } "manifests" { "public" { "gid" "131" } } }
                "14" { "manifests" { "public" { "gid" "141" } } }
                "15" { "dlcappid" "99" "manifests" { "public" { "gid" "151" } } }
                "16" { "depotfromapp" "228980" "manifests" { "public" { "gid" "161" } } }
                "17" { "encryptedmanifests" { } }
                "branches" { "public" { "buildid" "1" } }
            } }"#,
        )
        .unwrap()
    }

    fn ids(depots: &[DepotInfo]) -> Vec<u32> {
        depots.iter().map(|depot| depot.id).collect()
    }

    fn owned(depots: &[u32]) -> Entitlements {
        Entitlements::from_packages(&[rustysteam_proto::PackageInfo {
            id: 1,
            apps: [10].into(),
            depots: depots.iter().copied().collect(),
        }])
    }

    #[test]
    fn lists_depots_with_content() {
        assert_eq!(ids(&list(&app(), PUBLIC_BRANCH)), [11, 12, 13, 14, 15]);
        let beta = list(&app(), "beta");
        assert_eq!((beta.len(), beta[0].manifest_id), (5, 112));
    }

    #[test]
    fn selection_respects_platform_and_ownership() {
        let app = app();
        let platform = |os: &str, language: &str| Platform {
            os: os.into(),
            architecture: "64".into(),
            language: language.into(),
        };
        let everything = owned(&[11, 12, 13, 14, 15]);
        let select = |platform: Platform, owned: &Entitlements| {
            ids(&platform.select(&app, owned, PUBLIC_BRANCH))
        };
        assert_eq!(
            select(platform("windows", "english"), &everything),
            [11, 14]
        );
        assert_eq!(
            select(platform("linux", "german"), &everything),
            [12, 13, 14]
        );
        assert_eq!(select(platform("windows", "english"), &owned(&[14])), [14]);
        assert!(select(platform("windows", "english"), &Entitlements::default()).is_empty());
    }

    #[test]
    fn branches_fall_back_to_the_public_one() {
        let beta = list(&app(), "beta");
        let find = |id| beta.iter().find(|depot| depot.id == id).unwrap();
        assert_eq!(
            (find(11).manifest_id, find(11).branch.as_str()),
            (112, "beta")
        );
        assert_eq!(
            (find(14).manifest_id, find(14).branch.as_str()),
            (141, "public")
        );
        assert_eq!(find(14).source_app, 10);
        assert_eq!(shared(&app()), [(228980, 16)]);
    }
}
