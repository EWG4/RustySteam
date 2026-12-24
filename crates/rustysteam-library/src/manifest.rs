//! `appmanifest_<id>.acf`, Steam's record of an installed app.

use crate::error::{LibraryError, Result};
use rustysteam_proto::kv::{self, Object, Value};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

/// Bit in `StateFlags` for an app that is complete and up to date or merely outdated.
const FULLY_INSTALLED: u32 = 4;
const UPDATE_REQUIRED: u32 = 2;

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
