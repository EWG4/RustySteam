//! Published files: workshop items, guides, screenshots and artwork.

use crate::error::{CommunityError, Result};
use crate::text::from_bbcode;
use rustysteam_proto::CmSession;
use rustysteam_proto::messages::steammessages_publishedfile_steamclient::{
    CPublishedFile_AreFilesInSubscriptionList_Request, CPublishedFile_GetDetails_Request,
    CPublishedFile_GetSubSectionData_Request, CPublishedFile_GetUserFiles_Request,
    CPublishedFile_QueryFiles_Request, CPublishedFile_Subscribe_Request,
    CPublishedFile_Unsubscribe_Request, PublishedFileDetails,
};

const PER_PAGE: u32 = 30;
/// The list of workshop items that games load.
const SUBSCRIPTIONS: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    Workshop,
    Guide,
    Screenshot,
    Artwork,
    Video,
}

impl FileKind {
    /// Steam's number for queries.
    fn matching(self) -> u32 {
        match self {
            Self::Workshop => 0,
            Self::Artwork => 2,
            Self::Video => 3,
            Self::Screenshot => 4,
            Self::Guide => 10,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FileOrder {
    #[default]
    Popular,
    TopRated,
    Newest,
}

impl FileOrder {
    fn query_type(self) -> u32 {
        match self {
            Self::TopRated => 0,
            Self::Newest => 1,
            Self::Popular => 3,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PublishedFile {
    pub id: u64,
    pub app_id: u32,
    pub author: u64,
    pub title: String,
    pub summary: String,
    pub description: String,
    pub preview: String,
    /// The picture in full size, for screenshots and artwork.
    pub picture: String,
    pub size: u64,
    pub created: u64,
    pub updated: u64,
    pub subscribers: u32,
    pub favorites: u32,
    pub views: u32,
    pub votes_up: u32,
    pub votes_down: u32,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileList {
    pub files: Vec<PublishedFile>,
    pub total: u32,
}

impl FileList {
    pub fn pages(&self) -> u32 {
        self.total.div_ceil(PER_PAGE).max(1)
    }
}

fn file(details: &PublishedFileDetails) -> PublishedFile {
    let title = from_bbcode(details.title());
    let summary = from_bbcode(details.short_description());
    let picture = [details.image_url(), details.file_url()];
    let picture = picture.into_iter().find(|url| url.starts_with("https://"));
    let picture = picture.unwrap_or_default().to_owned();
    PublishedFile {
        id: details.publishedfileid(),
        app_id: match details.consumer_appid() {
            0 | 760 | 767 => details.creator_appid(),
            app => app,
        },
        author: details.creator(),
        title: match (title.is_empty(), summary.is_empty()) {
            (false, _) => title,
            (true, false) => summary.clone(),
            (true, true) => "Untitled".to_owned(),
        },
        summary,
        description: from_bbcode(details.file_description()),
        preview: match details.preview_url() {
            "" => picture.clone(),
            url => url.to_owned(),
        },
        picture,
        size: details.file_size(),
        created: details.time_created().into(),
        updated: details.time_updated().into(),
        subscribers: details.lifetime_subscriptions(),
        favorites: details.lifetime_favorited(),
        views: details.views(),
        votes_up: details.vote_data.votes_up(),
        votes_down: details.vote_data.votes_down(),
        tags: details
            .tags
            .iter()
            .map(|tag| tag.display_name.as_deref().unwrap_or(tag.tag()).to_owned())
            .collect(),
    }
}

fn list(details: &[PublishedFileDetails], total: u32) -> FileList {
    let found = details.iter().filter(|details| details.result() == 1);
    FileList {
        files: found.map(file).collect(),
        total,
    }
}

/// Files of an app that everybody can see. Pages count from 1.
pub async fn browse(
    session: &CmSession,
    app_id: u32,
    kind: FileKind,
    order: FileOrder,
    search: &str,
    page: u32,
) -> Result<FileList> {
    let mut request = CPublishedFile_QueryFiles_Request {
        query_type: Some(order.query_type()),
        page: Some(page.max(1)),
        numperpage: Some(PER_PAGE),
        appid: Some(app_id),
        filetype: Some(kind.matching()),
        days: (order == FileOrder::Popular).then_some(90),
        return_vote_data: Some(true),
        return_tags: Some(true),
        return_previews: Some(false),
        return_short_description: Some(true),
        return_metadata: Some(true),
        return_details: Some(true),
        ..Default::default()
    };
    if !search.trim().is_empty() {
        // Ranked by how well they match.
        request.query_type = Some(12);
        request.search_text = Some(search.trim().to_owned());
        request.days = None;
    }
    let response = session.call(request).await?;
    Ok(list(&response.publishedfiledetails, response.total()))
}

pub async fn details(session: &CmSession, id: u64) -> Result<PublishedFile> {
    let request = CPublishedFile_GetDetails_Request {
        publishedfileids: vec![id],
        includetags: Some(true),
        includevotes: Some(true),
        includemetadata: Some(true),
        ..Default::default()
    };
    let response = session.call(request).await?;
    let found = response.publishedfiledetails.first();
    let found = found.filter(|details| details.result() == 1).map(file);
    found.ok_or(CommunityError::Response("this file is not available"))
}

/// Title and text of each section of a guide.
pub async fn guide(session: &CmSession, id: u64) -> Result<Vec<(String, String)>> {
    let request = CPublishedFile_GetSubSectionData_Request {
        publishedfileid: Some(id),
        ..Default::default()
    };
    let mut sections = session.call(request).await?.sub_sections;
    sections.sort_by_key(|section| section.sort_order());
    let sections = sections.iter().map(|section| {
        let text = from_bbcode(section.description_text());
        (section.title().to_owned(), text)
    });
    Ok(sections.collect())
}

/// Screenshots the account has uploaded, newest first.
pub async fn own_screenshots(session: &CmSession, page: u32) -> Result<FileList> {
    let request = CPublishedFile_GetUserFiles_Request {
        steamid: Some(session.steam_id()),
        appid: Some(0),
        page: Some(page.max(1)),
        numperpage: Some(PER_PAGE),
        type_: Some("myfiles".to_owned()),
        sortmethod: Some("creationorder".to_owned()),
        // All, not just what others can see.
        privacy: Some(8),
        filetype: Some(4),
        return_vote_data: Some(true),
        return_short_description: Some(true),
        ..Default::default()
    };
    let response = session.call(request).await?;
    Ok(list(&response.publishedfiledetails, response.total()))
}

/// Workshop items of an app that the account is subscribed to.
pub async fn subscriptions(session: &CmSession, app_id: u32, page: u32) -> Result<FileList> {
    let request = CPublishedFile_GetUserFiles_Request {
        steamid: Some(session.steam_id()),
        appid: Some(app_id),
        page: Some(page.max(1)),
        numperpage: Some(PER_PAGE),
        type_: Some("mysubscriptions".to_owned()),
        filetype: Some(0),
        return_vote_data: Some(true),
        return_tags: Some(true),
        return_short_description: Some(true),
        ..Default::default()
    };
    let response = session.call(request).await?;
    Ok(list(&response.publishedfiledetails, response.total()))
}

pub async fn is_subscribed(session: &CmSession, app_id: u32, id: u64) -> Result<bool> {
    let request = CPublishedFile_AreFilesInSubscriptionList_Request {
        appid: Some(app_id),
        publishedfileids: vec![id],
        listtype: Some(SUBSCRIPTIONS),
        ..Default::default()
    };
    let response = session.call(request).await?;
    Ok(response.files.iter().any(|entry| entry.inlist()))
}

/// Subscribes to a workshop item, or ends the subscription.
pub async fn subscribe(session: &CmSession, app_id: u32, id: u64, on: bool) -> Result<()> {
    let app_id = i32::try_from(app_id).ok();
    if on {
        let request = CPublishedFile_Subscribe_Request {
            publishedfileid: Some(id),
            list_type: Some(SUBSCRIPTIONS),
            appid: app_id,
            notify_client: Some(true),
            ..Default::default()
        };
        session.call(request).await?;
    } else {
        let request = CPublishedFile_Unsubscribe_Request {
            publishedfileid: Some(id),
            list_type: Some(SUBSCRIPTIONS),
            appid: app_id,
            notify_client: Some(true),
            ..Default::default()
        };
        session.call(request).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustysteam_proto::Logon;
    use rustysteam_proto::session::discover_servers;

    /// Works without an account, because these files are public.
    #[tokio::test]
    #[ignore = "asks Steam"]
    async fn real_files_are_understood() -> Result<()> {
        let servers = discover_servers().await?;
        let (session, _streams) = CmSession::connect(&servers, Logon::Anonymous).await?;
        for kind in [
            FileKind::Workshop,
            FileKind::Guide,
            FileKind::Screenshot,
            FileKind::Artwork,
        ] {
            let list = browse(&session, 620, kind, FileOrder::Popular, "", 1).await?;
            let first = list.files.first();
            println!(
                "{kind:?}: {} of {}, first {:?} by {:?}, preview {:?}",
                list.files.len(),
                list.total,
                first.map(|file| &file.title),
                first.map(|file| file.author),
                first.map(|file| &file.preview),
            );
            assert!(!list.files.is_empty(), "{kind:?}");
            let file = details(&session, list.files[0].id).await?;
            assert_eq!(file.id, list.files[0].id);
            if kind == FileKind::Guide {
                // Steam only hands out the text to accounts.
                let sections = guide(&session, file.id).await;
                println!("  {:?} sections", sections.map(|sections| sections.len()));
            }
        }
        let found = browse(
            &session,
            620,
            FileKind::Guide,
            FileOrder::Popular,
            "achievement",
            1,
        );
        assert!(!found.await?.files.is_empty(), "search");
        session.log_off().await;
        Ok(())
    }
}
