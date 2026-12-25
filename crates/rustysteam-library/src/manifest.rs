//! `appmanifest_<id>.acf`, Steam's record of an installed app.

use crate::error::{LibraryError, Result};
use rustysteam_proto::kv::{self, Object, Value};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::{Component, Path};

/// Bit in `StateFlags` for an app that is complete and up to date or merely outdated.
const FULLY_INSTALLED: u32 = 4;
const UPDATE_REQUIRED: u32 = 2;
/// Bits that are set while the client changes an app's files, or has stopped halfway: update
/// running, paused and started, uninstalling, and the stages from reconfiguring to committing.
const BUSY: u32 = 0x007F_0F00;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledDepot {
    pub id: u32,
    pub manifest: u64,
    pub size: u64,
    /// Set for depots that belong to a DLC.
    pub dlc_app: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppManifest {
    pub app_id: u32,
    pub name: String,
    /// Folder below `steamapps/common`. Always a single, plain path component.
    pub install_dir: String,
    pub state_flags: u32,
    pub build_id: u32,
    pub size_on_disk: u64,
    /// Unix time, or 0 when never played.
    pub last_played: u64,
    pub bytes_to_download: u64,
    pub bytes_downloaded: u64,
    pub depots: Vec<InstalledDepot>,
}

impl AppManifest {
    pub fn parse(text: &str) -> Result<Self> {
        let document = kv::parse_text(text)?;
        let state = document
            .object("AppState")
            .ok_or(LibraryError::Manifest("AppState is missing"))?;
        let app_id = state
            .parsed("appid")
            .ok_or(LibraryError::Manifest("appid is missing or not a number"))?;
        let install_dir = state
            .text("installdir")
            .ok_or(LibraryError::Manifest("installdir is missing"))?;
        if !is_plain_name(install_dir) {
            return Err(LibraryError::Manifest("installdir is not a folder name"));
        }
        let number = |key| state.parsed(key).unwrap_or_default();
        Ok(Self {
            app_id,
            name: state
                .text("name")
                .filter(|name| !name.is_empty())
                .map_or_else(|| format!("App {app_id}"), str::to_owned),
            install_dir: install_dir.to_owned(),
            state_flags: state.parsed("StateFlags").unwrap_or_default(),
            build_id: state.parsed("buildid").unwrap_or_default(),
            size_on_disk: number("SizeOnDisk"),
            last_played: number("LastPlayed"),
            bytes_to_download: number("BytesToDownload"),
            bytes_downloaded: number("BytesDownloaded"),
            depots: state
                .object("InstalledDepots")
                .into_iter()
                .flat_map(Object::numbered)
                .filter_map(|(id, value)| installed_depot(id, value))
                .collect(),
        })
    }

    pub fn is_installed(&self) -> bool {
        self.state_flags & FULLY_INSTALLED != 0
    }

    pub fn needs_update(&self) -> bool {
        self.state_flags & UPDATE_REQUIRED != 0
    }

    /// Whether the official client is changing the app's files.
    pub fn is_busy(&self) -> bool {
        self.state_flags & BUSY != 0
    }
}

/// What the official client has to know about an app that is completely installed.
pub(crate) struct Registration<'a> {
    pub app_id: u32,
    pub name: &'a str,
    pub install_dir: &'a str,
    pub build_id: u32,
    pub size: u64,
    pub depots: Vec<InstalledDepot>,
    pub language: &'a str,
    pub branch: Option<&'a str>,
    pub without_dlc: Vec<u32>,
    pub updated_at: u64,
    pub last_played: u64,
    /// SteamID of the account that has installed it.
    pub owner: Option<u64>,
    /// When the client updates the app, by its own numbering.
    pub auto_update: u32,
}

impl Registration<'_> {
    pub fn to_text(&self) -> String {
        let mut text = String::from("\"AppState\"\n{\n");
        let mut line = |depth: usize, key: &str, value: &str| {
            let value: String = value
                .chars()
                .filter(|c| !c.is_control())
                .flat_map(|c| {
                    matches!(c, '"' | '\\')
                        .then_some('\\')
                        .into_iter()
                        .chain([c])
                })
                .collect();
            let _ = writeln!(text, "{}\"{key}\"\t\t\"{value}\"", "\t".repeat(depth));
        };
        line(1, "appid", &self.app_id.to_string());
        line(1, "Universe", "1");
        line(1, "name", self.name);
        line(1, "StateFlags", &FULLY_INSTALLED.to_string());
        line(1, "installdir", self.install_dir);
        line(1, "LastUpdated", &self.updated_at.to_string());
        line(1, "LastPlayed", &self.last_played.to_string());
        line(1, "SizeOnDisk", &self.size.to_string());
        line(1, "StagingSize", "0");
        line(1, "buildid", &self.build_id.to_string());
        if let Some(owner) = self.owner {
            line(1, "LastOwner", &owner.to_string());
        }
        for key in [
            "UpdateResult",
            "BytesToDownload",
            "BytesDownloaded",
            "BytesToStage",
            "BytesStaged",
        ] {
            line(1, key, "0");
        }
        line(1, "TargetBuildID", &self.build_id.to_string());
        line(1, "AutoUpdateBehavior", &self.auto_update.to_string());
        text.push_str("\t\"InstalledDepots\"\n\t{\n");
        for depot in &self.depots {
            let _ = write!(
                text,
                "\t\t\"{}\"\n\t\t{{\n\t\t\t\"manifest\"\t\t\"{}\"\n\t\t\t\"size\"\t\t\"{}\"\n",
                depot.id, depot.manifest, depot.size
            );
            if let Some(dlc) = depot.dlc_app {
                let _ = writeln!(text, "\t\t\t\"dlcappid\"\t\t\"{dlc}\"");
            }
            text.push_str("\t\t}\n");
        }
        text.push_str("\t}\n");
        let without: Vec<_> = self.without_dlc.iter().map(u32::to_string).collect();
        for section in ["UserConfig", "MountedConfig"] {
            let _ = write!(text, "\t\"{section}\"\n\t{{\n");
            let values = [
                ("language", self.language),
                ("BetaKey", self.branch.unwrap_or_default()),
                ("DisabledDLC", &without.join(",")),
            ];
            for (key, value) in values {
                let plain = value.replace(['"', '\\', '\n', '\r'], "");
                if !plain.is_empty() {
                    let _ = writeln!(text, "\t\t\"{key}\"\t\t\"{plain}\"");
                }
            }
            text.push_str("\t}\n");
        }
        text.push_str("}\n");
        text
    }
}

fn installed_depot(id: u32, value: &Value) -> Option<InstalledDepot> {
    let depot = value.as_object()?;
    Some(InstalledDepot {
        id,
        manifest: depot.parsed("manifest")?,
        size: depot.parsed("size").unwrap_or_default(),
        dlc_app: depot.parsed("dlcappid"),
    })
}

/// A manifest must not be able to point outside `steamapps/common`.
pub(crate) fn is_plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) && !name.contains(['/', '\\', ':'])
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const SAMPLE: &str = r#"
"AppState"
{
	"appid"		"1905180"
	"Universe"		"1"
	"name"		"OBS Studio"
	"StateFlags"		"4"
	"installdir"		"OBS Studio"
	"LastPlayed"		"1796253108"
	"SizeOnDisk"		"616832610"
	"buildid"		"26842450"
	"BytesToDownload"		"141341152"
	"BytesDownloaded"		"141341152"
	"InstalledDepots"
	{
		"1905181"
		{
			"manifest"		"2556266293749347664"
			"size"		"616832610"
		}
		"broken"		{ }
	}
}
"#;

    #[test]
    fn parses_a_manifest() -> Result<()> {
        let app = AppManifest::parse(SAMPLE)?;
        assert_eq!(app.app_id, 1905180);
        assert_eq!(app.name, "OBS Studio");
        assert_eq!(app.build_id, 26842450);
        assert!(app.is_installed() && !app.needs_update());
        assert_eq!(
            app.depots,
            [InstalledDepot {
                id: 1905181,
                manifest: 2556266293749347664,
                size: 616832610,
                dlc_app: None,
            }]
        );
        Ok(())
    }

    #[test]
    fn a_registration_can_be_read_back() -> Result<()> {
        let depots = vec![
            InstalledDepot {
                id: 11,
                manifest: u64::MAX,
                size: 7,
                dlc_app: None,
            },
            InstalledDepot {
                id: 12,
                manifest: 5,
                size: 1,
                dlc_app: Some(99),
            },
        ];
        let text = Registration {
            app_id: 10,
            name: "A \"quoted\" \\ name",
            install_dir: "Game",
            build_id: 3,
            size: 8,
            depots: depots.clone(),
            language: "english",
            branch: Some("beta"),
            without_dlc: vec![98, 97],
            updated_at: 1,
            last_played: 2,
            owner: Some(4),
            auto_update: 1,
        }
        .to_text();
        let app = AppManifest::parse(&text)?;
        assert_eq!((app.app_id, app.build_id, app.size_on_disk), (10, 3, 8));
        assert_eq!(app.name, "A \"quoted\" \\ name");
        assert_eq!((app.install_dir.as_str(), app.last_played), ("Game", 2));
        assert_eq!(app.depots, depots);
        assert!(app.is_installed() && !app.needs_update() && !app.is_busy());
        let document = kv::parse_text(&text)?;
        let config = document.path(&["AppState", "UserConfig"]).unwrap();
        assert_eq!(config.text("BetaKey"), Some("beta"));
        assert_eq!(config.text("DisabledDLC"), Some("98,97"));
        Ok(())
    }

    #[test]
    fn missing_optional_fields_get_defaults() -> Result<()> {
        let app = AppManifest::parse(r#""AppState" { "appid" "10" "installdir" "Game" }"#)?;
        assert_eq!(app.name, "App 10");
        assert!(!app.is_installed());
        assert!(app.depots.is_empty());
        Ok(())
    }

    #[test]
    fn rejects_unusable_manifests() {
        for text in [
            "",
            r#""Other" { }"#,
            r#""AppState" { "installdir" "x" }"#,
            r#""AppState" { "appid" "abc" "installdir" "x" }"#,
            r#""AppState" { "appid" "10" }"#,
        ] {
            assert!(AppManifest::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn install_dir_cannot_escape() {
        for dir in [
            "..",
            "../x",
            r"..\\x",
            "/etc",
            r"C:\\Windows",
            "a/b",
            "",
            ".",
        ] {
            let text = format!(r#""AppState" {{ "appid" "10" "installdir" "{dir}" }}"#);
            assert!(AppManifest::parse(&text).is_err(), "{dir:?}");
        }
    }
}
