//! Logged-on Connection Manager sessions.

use crate::error::{ProtoError, Result};
use crate::raw::{Call, Fields, Method};
use futures_util::stream::{BoxStream, StreamExt};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use steam_vent::ServiceMethodRequest;
use steam_vent::connection::UnAuthenticatedConnection;
use steam_vent::{Connection, ConnectionTrait, NetworkError, ReadonlyConnection, ServerList};
use steam_vent_proto::steammessages_clientserver::CMsgClientLicenseList;
use steam_vent_proto::steammessages_clientserver_friends::{
    CMsgClientFriendsList, CMsgClientPersonaState,
};
use steam_vent_proto::steammessages_clientserver_login::{CMsgClientLogOff, CMsgClientLoggedOff};
use steam_vent_proto::steammessages_friendmessages_steamclient::CFriendMessages_IncomingMessage_Notification;
use steam_vent_proto::steammessages_twofactor_steamclient::CTwoFactor_Time_Request;
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::timeout;
use tracing::{debug, warn};

/// Upper bound for opening the socket plus logging on; `steam-vent` itself sets none.
const LOGON_TIMEOUT: Duration = Duration::from_secs(30);
const LICENSE_TIMEOUT: Duration = Duration::from_secs(20);

/// Package every anonymous session may use (dedicated servers and redistributables).
const ANONYMOUS_PACKAGE: u32 = 17906;

/// How to identify to the CM.
#[derive(Clone, Copy)]
pub enum Logon<'a> {
    /// No account. Only gives access to content Valve publishes to everyone.
    Anonymous,
    /// Refresh token obtained through `rustysteam-auth`.
    RefreshToken { account: &'a str, token: &'a str },
}

impl fmt::Debug for Logon<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Logon::Anonymous => f.write_str("Anonymous"),
            Logon::RefreshToken { .. } => f.write_str("RefreshToken([REDACTED])"),
        }
    }
}

/// A license held by the account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct License {
    pub package_id: u32,
    pub(crate) access_token: u64,
}

/// Messages pushed by Steam during a session.
///
/// The subscriptions are created before logging on. Steam sends the friends and license lists
/// immediately after the logon response, so subscribing afterwards would be a race.
pub struct SessionStreams {
    pub friends_list: BoxStream<'static, CMsgClientFriendsList>,
    pub persona_states: BoxStream<'static, CMsgClientPersonaState>,
    pub incoming_chat: BoxStream<'static, CFriendMessages_IncomingMessage_Notification>,
    /// Yields the result code when Steam ends the session.
    pub logged_off: BoxStream<'static, i32>,
}

impl fmt::Debug for SessionStreams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionStreams").finish_non_exhaustive()
    }
}

struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A cheaply cloneable handle to a logged-on session.
#[derive(Clone)]
pub struct CmSession {
    connection: Connection,
    licenses: watch::Receiver<Option<Arc<[License]>>>,
    _license_task: Option<Arc<AbortOnDrop>>,
}

impl fmt::Debug for CmSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CmSession").finish_non_exhaustive()
    }
}

/// Decode errors and lagging receivers are logged and skipped: one bad message must not end
/// the subscription.
fn skip_errors<T: Send + 'static>(
    what: &'static str,
    stream: impl futures_util::Stream<Item = Result<T, NetworkError>> + Send + 'static,
) -> BoxStream<'static, T> {
    stream
        .filter_map(move |item| async move {
            item.inspect_err(|error| warn!(%error, what, "dropped a message"))
                .ok()
        })
        .boxed()
}

impl CmSession {
    /// Connects to the next server in `servers` and logs on.
    pub async fn connect(servers: &ServerList, logon: Logon<'_>) -> Result<(Self, SessionStreams)> {
        timeout(LOGON_TIMEOUT, Self::connect_inner(servers, logon))
            .await
            .map_err(|_| ProtoError::Timeout("logging on"))?
    }

    async fn connect_inner(
        servers: &ServerList,
        logon: Logon<'_>,
    ) -> Result<(Self, SessionStreams)> {
        let raw = UnAuthenticatedConnection::connect(servers).await?;
        let mut license_lists = skip_errors("license list", raw.on::<CMsgClientLicenseList>());
        let streams = SessionStreams {
            friends_list: skip_errors("friends list", raw.on()),
            persona_states: skip_errors("persona state", raw.on()),
            incoming_chat: skip_errors("chat message", raw.on_notification()),
            logged_off: skip_errors("logged off", raw.on::<CMsgClientLoggedOff>())
                .map(|message| message.eresult())
                .boxed(),
        };

        let session = match logon {
            Logon::Anonymous => {
                let license = License {
                    package_id: ANONYMOUS_PACKAGE,
                    access_token: 0,
                };
                let (_, licenses) = watch::channel(Some(Arc::from([license])));
                CmSession {
                    connection: raw.anonymous().await?,
                    licenses,
                    _license_task: None,
                }
            }
            Logon::RefreshToken { account, token } => {
                let connection = raw.access(account, token).await?;
                let (tx, licenses) = watch::channel(None);
                let task = tokio::spawn(async move {
                    while let Some(list) = license_lists.next().await {
                        let list: Arc<[License]> = list
                            .licenses
                            .iter()
                            .map(|license| License {
                                package_id: license.package_id(),
                                access_token: license.access_token(),
                            })
                            .collect();
                        debug!(count = list.len(), "received licenses");
                        if tx.send(Some(list)).is_err() {
                            break;
                        }
                    }
                });
                CmSession {
                    connection,
                    licenses,
                    _license_task: Some(Arc::new(AbortOnDrop(task.abort_handle()))),
                }
            }
        };
        Ok((session, streams))
    }

    /// The underlying connection, for sending requests through [`ConnectionTrait`].
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Sends a request to one of Steam's services and waits for the answer.
    pub async fn call<R: ServiceMethodRequest>(&self, request: R) -> Result<R::Response> {
        Ok(self.connection.service_method(request).await?)
    }

    /// Like [`Self::call`], for methods without message types.
    pub async fn call_raw<M: Method>(&self, fields: Fields) -> Result<Fields> {
        self.call(Call::<M>::new(fields)).await
    }

    pub fn steam_id(&self) -> u64 {
        self.connection.steam_id().steam64()
    }

    /// Steam's idea of the closest content region.
    pub fn cell_id(&self) -> u32 {
        self.connection.cell_id()
    }

    /// Licenses of the account, waiting for the first list if it has not arrived yet.
    pub async fn licenses(&self) -> Result<Arc<[License]>> {
        let mut receiver = self.licenses.clone();
        let list = timeout(LICENSE_TIMEOUT, receiver.wait_for(Option::is_some))
            .await
            .map_err(|_| ProtoError::Timeout("waiting for the license list"))?
            .map_err(|_| ProtoError::Closed("waiting for the license list"))?;
        list.clone()
            .ok_or(ProtoError::Closed("waiting for the license list"))
    }

    /// Changes whenever Steam sends the license list again, for example after a purchase.
    pub fn license_updates(&self) -> watch::Receiver<Option<Arc<[License]>>> {
        self.licenses.clone()
    }

    /// Tells Steam that the session is over. Best effort.
    pub async fn log_off(&self) {
        if let Err(error) = self.connection.send(CMsgClientLogOff::default()).await {
            debug!(%error, "log off was not delivered");
        }
    }

    /// Checks that the CM still answers.
    ///
    /// `steam-vent` 0.5 does not report a dead socket: its streams just go quiet. Callers have
    /// to probe with a cheap request instead.
    pub async fn ping(&self) -> Result<()> {
        match self
            .connection
            .service_method(CTwoFactor_Time_Request::default())
            .await
        {
            Ok(_) => Ok(()),
            // A refusal is still an answer.
            Err(NetworkError::ApiError(_)) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

/// Fetches the current list of Connection Managers from the Steam Web API.
pub async fn discover_servers() -> Result<ServerList> {
    timeout(LOGON_TIMEOUT, ServerList::discover())
        .await
        .map_err(|_| ProtoError::Timeout("looking up Steam servers"))?
        .map_err(Into::into)
}
