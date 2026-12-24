//! Steam's community. Every question has one answer, so that the interface can keep them.

use super::{Event, UiSender};
use rustysteam_community::account::{
    Family, Inventory, Notifications, Profile, Rewards, TradeOffer,
};
use rustysteam_community::cloud::{CloudApp, CloudFile, Collection};
use rustysteam_community::files::{FileKind, FileList, FileOrder, PublishedFile};
use rustysteam_community::forum::{Thread, Topic};
use rustysteam_community::groups::{Group, GroupMessage};
use rustysteam_community::market::{MarketItem, Quote};
use rustysteam_community::{
    CommunityError, Result, WebClient, account, cloud, files, forum, groups, market,
};
use rustysteam_proto::CmSession;
use std::path::PathBuf;
use std::time::Duration;
use tokio::time::timeout;
use tracing::warn;

const TIMEOUT: Duration = Duration::from_secs(40);
/// Cloud saves can be large.
const COPY_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// Something that can be looked up. Pages count from 1.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Query {
    Profile,
    Inventory {
        app_id: u32,
        context: u64,
        start: Option<u64>,
    },
    TradeOffers,
    Notifications,
    Points,
    Rewards {
        kind: Option<u32>,
        app_id: Option<u32>,
        cursor: Option<String>,
    },
    Family,
    Market {
        term: String,
        app_id: Option<u32>,
        page: u32,
    },
    Quote {
        app_id: u32,
        hash_name: String,
    },
    Files {
        app_id: u32,
        kind: FileKind,
        order: FileOrder,
        search: String,
        page: u32,
    },
    Subscriptions {
        app_id: u32,
        page: u32,
    },
    Screenshots {
        page: u32,
    },
    File(u64),
    IsSubscribed {
        app_id: u32,
        id: u64,
    },
    Guide(u64),
    Topics {
        app_id: u32,
        page: u32,
    },
    Thread {
        path: String,
        page: u32,
    },
    Groups,
    GroupHistory {
        group: u64,
        room: u64,
    },
    CloudApps,
    CloudFiles(u32),
    Collections,
}

impl Query {
    /// Whether everybody may ask this, also without an account.
    pub fn is_public(&self) -> bool {
        matches!(
            self,
            Self::Market { .. } | Self::Quote { .. } | Self::Topics { .. } | Self::Thread { .. }
        )
    }
}

#[derive(Debug, Clone)]
pub enum Answer {
    Profile(Profile),
    Inventory(Inventory),
    TradeOffers(Vec<TradeOffer>),
    Notifications(Notifications),
    Points(u64),
    Rewards(Rewards),
    Family(Option<Family>),
    Market(Vec<MarketItem>),
    Quote(Quote),
    Files(FileList),
    File(Box<PublishedFile>),
    IsSubscribed(bool),
    Guide(Vec<(String, String)>),
    Topics(Vec<Topic>),
    Thread(Thread),
    Groups(Vec<Group>),
    GroupHistory(Vec<GroupMessage>),
    CloudApps(Vec<CloudApp>),
    CloudFiles(Vec<CloudFile>),
    Collections(Vec<Collection>),
}

/// Something the user has asked to change.
#[derive(Clone)]
pub enum Action {
    MarkNotificationsRead,
    Subscribe {
        app_id: u32,
        id: u64,
        on: bool,
    },
    SendToGroup {
        group: u64,
        room: u64,
        text: String,
    },
    /// Copies cloud saves into a new folder.
    CopyCloudFiles {
        app_id: u32,
        folder: PathBuf,
    },
}

async fn answer(session: Option<&CmSession>, web: &WebClient, query: &Query) -> Result<Answer> {
    // Public pages need no login.
    match query {
        Query::Market { term, app_id, page } => {
            let items = market::search(web, term, *app_id, *page).await?;
            return Ok(Answer::Market(items));
        }
        Query::Quote { app_id, hash_name } => {
            return Ok(Answer::Quote(market::quote(web, *app_id, hash_name).await?));
        }
        Query::Topics { app_id, page } => {
            return Ok(Answer::Topics(forum::topics(web, *app_id, *page).await?));
        }
        Query::Thread { path, page } => {
            return Ok(Answer::Thread(forum::thread(web, path, *page).await?));
        }
        _ => {}
    }
    let session = session.ok_or(CommunityError::Response("not connected to Steam"))?;
    Ok(match query {
        Query::Profile => Answer::Profile(account::profile(session, session.steam_id()).await?),
        Query::Inventory {
            app_id,
            context,
            start,
        } => Answer::Inventory(account::inventory(session, *app_id, *context, *start).await?),
        Query::TradeOffers => Answer::TradeOffers(account::trade_offers(session).await?),
        Query::Notifications => Answer::Notifications(account::notifications(session).await?),
        Query::Points => Answer::Points(account::points(session).await?),
        Query::Rewards {
            kind,
            app_id,
            cursor,
        } => {
            let cursor = cursor.as_deref();
            Answer::Rewards(account::rewards(session, *kind, *app_id, cursor).await?)
        }
        Query::Family => Answer::Family(account::family(session).await?),
        Query::Files {
            app_id,
            kind,
            order,
            search,
            page,
        } => Answer::Files(files::browse(session, *app_id, *kind, *order, search, *page).await?),
        Query::Subscriptions { app_id, page } => {
            Answer::Files(files::subscriptions(session, *app_id, *page).await?)
        }
        Query::Screenshots { page } => Answer::Files(files::own_screenshots(session, *page).await?),
        Query::File(id) => Answer::File(Box::new(files::details(session, *id).await?)),
        Query::IsSubscribed { app_id, id } => {
            Answer::IsSubscribed(files::is_subscribed(session, *app_id, *id).await?)
        }
        Query::Guide(id) => Answer::Guide(files::guide(session, *id).await?),
        Query::Groups => Answer::Groups(groups::groups(session).await?),
        Query::GroupHistory { group, room } => {
            Answer::GroupHistory(groups::history(session, *group, *room).await?)
        }
        Query::CloudApps => Answer::CloudApps(cloud::apps(session).await?),
        Query::CloudFiles(app_id) => Answer::CloudFiles(cloud::files(session, *app_id).await?),
        Query::Collections => Answer::Collections(cloud::collections(session).await?),
        Query::Market { .. }
        | Query::Quote { .. }
        | Query::Topics { .. }
        | Query::Thread { .. } => {
            return Err(CommunityError::Response("already answered"));
        }
    })
}

pub fn look_up(session: Option<CmSession>, web: WebClient, query: Query, ui: UiSender) {
    tokio::spawn(async move {
        let work = answer(session.as_ref(), &web, &query);
        let result = match timeout(TIMEOUT, work).await {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(error)) => {
                warn!(?query, %error, "a community request failed");
                Err(error.to_string())
            }
            Err(_) => Err("Steam does not answer".to_owned()),
        };
        ui.send(Event::Community { query, result }).await;
    });
}

async fn perform(session: &CmSession, web: &WebClient, action: &Action) -> Result<Option<String>> {
    match action {
        Action::MarkNotificationsRead => account::mark_notifications_read(session).await?,
        Action::Subscribe { app_id, id, on } => {
            files::subscribe(session, *app_id, *id, *on).await?;
        }
        Action::SendToGroup { group, room, text } => {
            groups::send(session, *group, *room, text).await?;
        }
        Action::CopyCloudFiles { app_id, folder } => {
            let count = cloud::download(session, web, *app_id, folder).await?;
            return Ok(Some(format!(
                "{count} files copied to {}",
                folder.display()
            )));
        }
    }
    Ok(None)
}

/// The queries whose answers are outdated after an action.
fn outdated(action: &Action) -> Option<Query> {
    match action {
        Action::MarkNotificationsRead => Some(Query::Notifications),
        Action::Subscribe { app_id, id, .. } => Some(Query::IsSubscribed {
            app_id: *app_id,
            id: *id,
        }),
        Action::SendToGroup { group, room, .. } => Some(Query::GroupHistory {
            group: *group,
            room: *room,
        }),
        Action::CopyCloudFiles { .. } => None,
    }
}

pub fn act(session: Option<CmSession>, web: WebClient, action: Action, ui: UiSender) {
    tokio::spawn(async move {
        let Some(session) = session else {
            ui.notice("Not connected to Steam").await;
            return;
        };
        let limit = match action {
            Action::CopyCloudFiles { .. } => COPY_TIMEOUT,
            _ => TIMEOUT,
        };
        match timeout(limit, perform(&session, &web, &action)).await {
            Ok(Ok(Some(done))) => ui.notice(done).await,
            Ok(Ok(None)) => {}
            Ok(Err(error)) => {
                warn!(%error, "a community action failed");
                ui.notice(format!("That did not work: {error}")).await;
            }
            Err(_) => ui.notice("Steam does not answer").await,
        }
        if let Some(query) = outdated(&action) {
            look_up(Some(session), web, query, ui);
        }
    });
}
