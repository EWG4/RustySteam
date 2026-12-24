//! PICS: product information for packages and apps, and what an account is entitled to.

use crate::error::{ProtoError, Result};
use crate::kv::{self, Object};
use crate::session::{CmSession, License};
use futures_util::StreamExt;
use std::collections::{BTreeSet, HashMap};
use std::pin::pin;
use steam_vent::ConnectionTrait;
use steam_vent_proto::steammessages_clientserver_appinfo::{
    CMsgClientPICSAccessTokenRequest, CMsgClientPICSAccessTokenResponse,
    CMsgClientPICSProductInfoRequest, CMsgClientPICSProductInfoResponse,
    cmsg_client_picsproduct_info_request as request,
};
use tracing::{debug, warn};

/// Items per product info request; larger batches risk running into the request timeout.
const BATCH: usize = 100;

/// Content granted by one package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageInfo {
    pub id: u32,
    pub apps: BTreeSet<u32>,
    pub depots: BTreeSet<u32>,
}

impl PackageInfo {
    fn from_buffer(id: u32, buffer: &[u8]) -> Result<Self> {
        // The binary document is preceded by a 32-bit change number.
        let body = buffer
            .get(4..)
            .ok_or(ProtoError::Frame("package info is truncated"))?;
        let document = kv::parse_binary(body)?;
        let root = document
            .iter()
            .find_map(|(_, value)| value.as_object())
            .ok_or(ProtoError::Frame("package info has no root object"))?;
        let ids = |key| -> BTreeSet<u32> {
            root.object(key)
                .into_iter()
                .flat_map(Object::iter)
                .filter_map(|(_, value)| value.as_str()?.parse().ok())
                .collect()
        };
        Ok(Self {
            id,
            apps: ids("appids"),
            depots: ids("depotids"),
        })
    }
}

/// Product info of one app.
#[derive(Debug, Clone)]
pub struct AppInfo {
    pub id: u32,
    pub change_number: u32,
    /// Content of the `appinfo` root object.
    pub data: Object,
}

impl AppInfo {
    /// Parses the text KeyValues document Steam returns for an app.
    pub fn from_buffer(id: u32, change_number: u32, buffer: &[u8]) -> Result<Self> {
        let document = kv::parse_text(&String::from_utf8_lossy(buffer))?;
        let data = document
            .object("appinfo")
            .cloned()
            .ok_or_else(|| ProtoError::MissingData(format!("app {id}")))?;
        Ok(Self {
            id,
            change_number,
            data,
        })
    }
}

/// Everything the account holds a license for.
///
/// `rustysteam-cdn` consults this before it asks for any depot key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entitlements {
    apps: BTreeSet<u32>,
    depots: BTreeSet<u32>,
}

impl Entitlements {
    pub fn from_packages<'a>(packages: impl IntoIterator<Item = &'a PackageInfo>) -> Self {
        let mut result = Self::default();
        for package in packages {
            result.apps.extend(&package.apps);
            result.depots.extend(&package.depots);
        }
        result
    }

    pub fn owns_app(&self, app_id: u32) -> bool {
        self.apps.contains(&app_id)
    }

    /// Packages list some depots by depot ID and others through an app with the same ID.
    pub fn owns_depot(&self, depot_id: u32) -> bool {
        self.depots.contains(&depot_id) || self.apps.contains(&depot_id)
    }

    pub fn apps(&self) -> impl Iterator<Item = u32> + '_ {
        self.apps.iter().copied()
    }
}

impl CmSession {
    /// Resolves the account's licenses into the apps and depots they grant.
    pub async fn entitlements(&self) -> Result<Entitlements> {
        let licenses = self.licenses().await?;
        let packages = self.package_info(&licenses).await?;
        let entitlements = Entitlements::from_packages(&packages);
        debug!(
            packages = packages.len(),
            apps = entitlements.apps.len(),
            depots = entitlements.depots.len(),
            "resolved entitlements"
        );
        Ok(entitlements)
    }

    /// Looks up the content of the given licenses.
    pub async fn package_info(&self, licenses: &[License]) -> Result<Vec<PackageInfo>> {
        let mut result = Vec::with_capacity(licenses.len());
        for batch in licenses.chunks(BATCH) {
            let packages = batch
                .iter()
                .map(|license| request::PackageInfo {
                    packageid: Some(license.package_id),
                    access_token: Some(license.access_token),
                    ..Default::default()
                })
                .collect();
            let message = CMsgClientPICSProductInfoRequest {
                packages,
                meta_data_only: Some(false),
                ..Default::default()
            };
            for response in self.product_info(message).await? {
                for package in response.packages {
                    let id = package.packageid();
                    match PackageInfo::from_buffer(id, package.buffer()) {
                        Ok(info) => result.push(info),
                        Err(error) => warn!(id, %error, "skipping unreadable package"),
                    }
                }
            }
        }
        Ok(result)
    }

    /// Looks up product info of the given apps. Unknown apps are left out.
    pub async fn app_info(&self, app_ids: &[u32]) -> Result<Vec<AppInfo>> {
        let mut result = Vec::with_capacity(app_ids.len());
        for batch in app_ids.chunks(BATCH) {
            let tokens = self.app_access_tokens(batch).await?;
            let apps = batch
                .iter()
                .map(|id| request::AppInfo {
                    appid: Some(*id),
                    access_token: Some(tokens.get(id).copied().unwrap_or_default()),
                    ..Default::default()
                })
                .collect();
            let message = CMsgClientPICSProductInfoRequest {
                apps,
                meta_data_only: Some(false),
                ..Default::default()
            };
            for response in self.product_info(message).await? {
                for app in response.apps {
                    let id = app.appid();
                    match AppInfo::from_buffer(id, app.change_number(), app.buffer()) {
                        Ok(info) => result.push(info),
                        Err(error) => warn!(id, %error, "skipping unreadable app info"),
                    }
                }
            }
        }
        Ok(result)
    }

    async fn app_access_tokens(&self, app_ids: &[u32]) -> Result<HashMap<u32, u64>> {
        let response: CMsgClientPICSAccessTokenResponse = self
            .connection()
            .job(CMsgClientPICSAccessTokenRequest {
                appids: app_ids.to_vec(),
                ..Default::default()
            })
            .await?;
        Ok(response
            .app_access_tokens
            .iter()
            .map(|token| (token.appid(), token.access_token()))
            .collect())
    }

    async fn product_info(
        &self,
        message: CMsgClientPICSProductInfoRequest,
    ) -> Result<Vec<CMsgClientPICSProductInfoResponse>> {
        let mut parts = Vec::new();
        let mut stream = pin!(
            self.connection()
                .job_multi::<_, CMsgClientPICSProductInfoResponse>(message)
        );
        while let Some(part) = stream.next().await {
            parts.push(part?);
        }
        Ok(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package_buffer() -> Vec<u8> {
        let mut data = vec![1, 0, 0, 0];
        data.extend_from_slice(b"\x0042\0\x02packageid\0\x2a\0\0\0");
        data.extend_from_slice(b"\x00appids\0\x020\0\x0a\0\0\0\x021\0\x14\0\0\0\x08");
        data.extend_from_slice(b"\x00depotids\0\x020\0\x0b\0\0\0\x08");
        data.extend_from_slice(b"\x08\x08");
        data
    }

    #[test]
    fn package_info_is_parsed() -> Result<()> {
        let info = PackageInfo::from_buffer(42, &package_buffer())?;
        assert_eq!(info.apps, BTreeSet::from([10, 20]));
        assert_eq!(info.depots, BTreeSet::from([11]));
        assert!(PackageInfo::from_buffer(42, &[0, 0]).is_err());
        Ok(())
    }

    #[test]
    fn entitlements_only_cover_licensed_content() -> Result<()> {
        let owned =
            Entitlements::from_packages(&[PackageInfo::from_buffer(42, &package_buffer())?]);
        assert!(owned.owns_app(10) && !owned.owns_app(11));
        assert!(owned.owns_depot(11) && owned.owns_depot(20) && !owned.owns_depot(12));
        assert!(!Entitlements::default().owns_depot(0));
        Ok(())
    }
}
