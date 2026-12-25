//! What belongs to the signed-in account.

use crate::error::{CommunityError, Result};
use crate::web::{WebClient, WebLogin};
use rustysteam_proto::messages::steammessages_econ_steamclient::{
    CEcon_Asset, CEcon_GetInventoryItemsWithDescriptions_Request, CEconItem_Description,
};
use rustysteam_proto::messages::steammessages_familygroups_steamclient::{
    CFamilyGroups_GetFamilyGroupForUser_Request, CFamilyGroups_GetSharedLibraryApps_Request,
};
use rustysteam_proto::messages::steammessages_notifications_steamclient::SteamNotificationData;
use rustysteam_proto::messages::steammessages_player_steamclient::{
    CPlayer_GetFavoriteBadge_Request, CPlayer_GetGameBadgeLevels_Request,
    CPlayer_GetPlayerLinkDetails_Request, CPlayer_GetProfileItemsEquipped_Request,
};
use rustysteam_proto::protobuf::Message;
use rustysteam_proto::raw::Fields;
use rustysteam_proto::{CmSession, methods};
use serde_json::Value;
use std::collections::HashMap;

methods! {
    GetNotifications = "SteamNotification.GetSteamNotifications#1";
    MarkRead = "SteamNotification.MarkNotificationsRead#1";
    GetPoints = "LoyaltyRewards.GetSummary#1";
    QueryRewards = "LoyaltyRewards.QueryRewardItems#1";
    AddToWishlist = "Wishlist.AddToWishlist#1";
    RemoveFromWishlist = "Wishlist.RemoveFromWishlist#1";
}

/// Where profile decorations and point shop pictures are.
const ITEM_PICTURES: &str = "https://shared.akamai.steamstatic.com/community_assets/images";
const ECONOMY_PICTURES: &str = "https://community.akamai.steamstatic.com/economy/image";
/// First Steam ID of ordinary accounts; account numbers count from here.
const ACCOUNT_BASE: u64 = 76_561_197_960_265_728;

/// Turns an account number into a Steam ID.
pub fn steam_id(account: u32) -> u64 {
    ACCOUNT_BASE + u64::from(account)
}

fn item_picture(path: &str) -> Option<String> {
    (!path.is_empty()).then(|| format!("{ITEM_PICTURES}/{path}"))
}

// --- Profile ------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    pub steam_id: u64,
    pub name: String,
    /// SHA-1 of the picture, in hexadecimal.
    pub avatar: Option<String>,
    pub avatar_frame: Option<String>,
    pub background: Option<String>,
    pub online: bool,
    /// Unix time, 0 if unknown.
    pub created: u64,
    /// Whether everybody can see the profile.
    pub public: bool,
    pub level: u32,
    pub badges: Vec<Badge>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Badge {
    /// The game of a trading card badge, 0 for badges of Steam itself.
    pub app_id: u32,
    pub badge_id: u32,
    pub level: u32,
}

fn hex(bytes: &[u8]) -> Option<String> {
    let known = bytes.iter().any(|byte| *byte != 0);
    known.then(|| bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub async fn profile(session: &CmSession, steam_id: u64) -> Result<Profile> {
    let links = CPlayer_GetPlayerLinkDetails_Request {
        steamids: vec![steam_id],
        ..Default::default()
    };
    let items = CPlayer_GetProfileItemsEquipped_Request {
        steamid: Some(steam_id),
        ..Default::default()
    };
    let badge = CPlayer_GetFavoriteBadge_Request {
        steamid: Some(steam_id),
        ..Default::default()
    };
    let (links, items, badge, level) = tokio::join!(
        session.call(links),
        session.call(items),
        session.call(badge),
        session.call(CPlayer_GetGameBadgeLevels_Request::default()),
    );
    let mut profile = Profile {
        steam_id,
        ..Profile::default()
    };
    if let Some(details) = links?.accounts.first() {
        let (public, private) = (&details.public_data, &details.private_data);
        profile.name = public.persona_name().to_owned();
        profile.avatar = hex(public.sha_digest_avatar());
        profile.public = public.visibility_state() == 3;
        profile.created = private.time_created().into();
        profile.online = private.persona_state() != 0;
    }
    // Decoration is optional.
    if let Ok(items) = items {
        profile.avatar_frame = item_picture(items.avatar_frame.image_small());
        profile.background = item_picture(items.profile_background.image_large());
    }
    if let Ok(badge) = badge
        && badge.has_favorite_badge()
    {
        profile.badges.push(Badge {
            app_id: badge.appid(),
            badge_id: badge.badgeid(),
            level: badge.level(),
        });
    }
    if let Ok(level) = level {
        profile.level = level.player_level();
    }
    Ok(profile)
}

/// Puts an app on the wishlist, or takes it off.
pub async fn wish(session: &CmSession, app_id: u32, on: bool) -> Result<()> {
    let request = Fields::default().with_number(1, app_id);
    if on {
        session.call_raw::<AddToWishlist>(request).await?;
    } else {
        session.call_raw::<RemoveFromWishlist>(request).await?;
    }
    Ok(())
}

/// Who is meant by a friend code, a Steam ID or the address of a profile.
pub async fn find_person(web: &WebClient, text: &str) -> Result<u64> {
    const MAX_PAGE: usize = 1 << 20;
    let unknown = CommunityError::Response("nobody was found with that code or address");
    let name = match named(text) {
        Some(Named::Id(id)) => return Ok(id),
        Some(Named::Custom(name)) => name,
        None => return Err(unknown),
    };
    let url = format!("https://steamcommunity.com/id/{name}/");
    let page = web.get(&url, &[("xml", "1")], MAX_PAGE).await?;
    let page = String::from_utf8_lossy(&page);
    let id = page.split("<steamID64>").nth(1);
    let id = id.and_then(|rest| rest.split('<').next()?.parse().ok());
    id.ok_or(unknown)
}

#[derive(Debug, PartialEq, Eq)]
enum Named {
    Id(u64),
    /// The name in the address of a profile, chosen by its owner.
    Custom(String),
}

fn named(text: &str) -> Option<Named> {
    let text = text.trim().trim_end_matches('/');
    let address = text.trim_start_matches("https://");
    let address = address.trim_start_matches("http://");
    let address = address.trim_start_matches("www.");
    let part = match address.strip_prefix("steamcommunity.com/") {
        Some(path) => match path.split_once('/')? {
            ("profiles", id) => return Some(Named::Id(id.split('/').next()?.parse().ok()?)),
            ("id", name) => name.split('/').next()?,
            _ => return None,
        },
        None => address,
    };
    if let Ok(number) = part.parse::<u64>() {
        // Friend codes are the lower half of a Steam ID.
        return Some(Named::Id(match u32::try_from(number) {
            Ok(0) => return None,
            Ok(code) => steam_id(code),
            Err(_) => number,
        }));
    }
    let is_plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    (!part.is_empty() && part.chars().all(is_plain)).then(|| Named::Custom(part.to_owned()))
}

// --- Inventory ----------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    pub asset_id: u64,
    pub app_id: u32,
    pub amount: u64,
    pub name: String,
    pub kind: String,
    /// Six hexadecimal digits, or empty.
    pub color: String,
    pub picture: String,
    pub description: String,
    pub tradable: bool,
    pub marketable: bool,
    /// Name on the market.
    pub market_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    pub items: Vec<Item>,
    pub total: u32,
    /// Where to go on, if there is more.
    pub next: Option<u64>,
}

type Descriptions = HashMap<(u64, u64), CEconItem_Description>;

fn index(descriptions: Vec<CEconItem_Description>) -> Descriptions {
    let entries = descriptions.into_iter();
    entries
        .map(|entry| ((entry.classid(), entry.instanceid()), entry))
        .collect()
}

fn item(asset: &CEcon_Asset, descriptions: &Descriptions) -> Item {
    let mut item = Item {
        asset_id: asset.assetid(),
        app_id: asset.appid(),
        amount: u64::try_from(asset.amount()).unwrap_or(1).max(1),
        ..Item::default()
    };
    let Some(entry) = descriptions.get(&(asset.classid(), asset.instanceid())) else {
        "Unknown item".clone_into(&mut item.name);
        return item;
    };
    item.name = entry.name().to_owned();
    item.kind = entry.type_().to_owned();
    item.color = entry.name_color().to_owned();
    if !entry.icon_url().is_empty() {
        item.picture = format!("{ECONOMY_PICTURES}/{}/256fx256f", entry.icon_url());
    }
    let lines = entry.descriptions.iter().map(|line| line.value());
    item.description = crate::forum::plain(&lines.collect::<Vec<_>>().join("<br>"));
    item.tradable = entry.tradable();
    item.marketable = entry.marketable();
    item.market_name = entry.market_hash_name().to_owned();
    item
}

/// A part of the inventory of a game. `context` is 2 for most games and 6 for Steam itself.
pub async fn inventory(
    session: &CmSession,
    app_id: u32,
    context: u64,
    start: Option<u64>,
) -> Result<Inventory> {
    const COUNT: i32 = 250;
    let request = CEcon_GetInventoryItemsWithDescriptions_Request {
        steamid: Some(session.steam_id()),
        appid: Some(app_id),
        contextid: Some(context),
        get_descriptions: Some(true),
        language: Some("english".to_owned()),
        start_assetid: start,
        count: Some(COUNT),
        ..Default::default()
    };
    let response = session.call(request).await?;
    let next = response.more_items().then(|| response.last_assetid());
    let total = response.total_inventory_count();
    let descriptions = index(response.descriptions);
    let items = response.assets.iter();
    Ok(Inventory {
        items: items.map(|asset| item(asset, &descriptions)).collect(),
        total,
        next,
    })
}

// --- Trade offers -------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TradeOffer {
    pub id: u64,
    pub partner: u64,
    pub message: String,
    pub sent: bool,
    /// Unix time.
    pub created: u64,
    pub expires: u64,
    pub state: &'static str,
    pub give: Vec<Item>,
    pub receive: Vec<Item>,
}

fn offer_state(state: u64) -> &'static str {
    match state {
        2 => "Active",
        3 => "Accepted",
        4 => "Countered",
        5 => "Expired",
        6 => "Canceled",
        7 => "Declined",
        8 => "Items no longer available",
        9 => "Needs confirmation",
        10 => "Canceled by confirmation",
        11 => "On hold",
        _ => "Unknown",
    }
}

/// Trade offers that are still open.
pub async fn trade_offers(web: &WebClient, login: &WebLogin) -> Result<Vec<TradeOffer>> {
    const MAX_ANSWER: usize = 16 << 20;
    let query = [
        ("get_sent_offers", "1"),
        ("get_received_offers", "1"),
        ("get_descriptions", "1"),
        ("active_only", "1"),
        ("language", "english"),
    ];
    let method = "IEconService/GetTradeOffers/v1";
    let body = web.api(login, method, &query, MAX_ANSWER).await?;
    let answer: Value = serde_json::from_slice(&body)
        .map_err(|_| CommunityError::Response("the trade offers cannot be read"))?;
    Ok(offers(&answer["response"]))
}

/// Large numbers come as text.
fn number(value: &Value) -> u64 {
    let text = || value.as_str().and_then(|text| text.parse().ok());
    value.as_u64().or_else(text).unwrap_or_default()
}

fn offers(response: &Value) -> Vec<TradeOffer> {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let flag = |value: &Value| value.as_bool().unwrap_or(number(value) != 0);
    let descriptions = list(&response["descriptions"]);
    let descriptions = descriptions.into_iter().map(|entry| CEconItem_Description {
        classid: Some(number(&entry["classid"])),
        instanceid: Some(number(&entry["instanceid"])),
        name: Some(text(&entry["name"])),
        type_: Some(text(&entry["type"])),
        name_color: Some(text(&entry["name_color"])),
        icon_url: Some(text(&entry["icon_url"])),
        market_hash_name: Some(text(&entry["market_hash_name"])),
        tradable: Some(flag(&entry["tradable"])),
        marketable: Some(flag(&entry["marketable"])),
        ..Default::default()
    });
    let descriptions = index(descriptions.collect());
    let items = |value: &Value| -> Vec<Item> {
        let assets = list(value).into_iter().map(|asset| CEcon_Asset {
            appid: u32::try_from(number(&asset["appid"])).ok(),
            assetid: Some(number(&asset["assetid"])),
            classid: Some(number(&asset["classid"])),
            instanceid: Some(number(&asset["instanceid"])),
            amount: i64::try_from(number(&asset["amount"])).ok(),
            ..Default::default()
        });
        assets.map(|asset| item(&asset, &descriptions)).collect()
    };
    let read = |field: &str, sent| {
        let offers = list(&response[field]).into_iter();
        offers
            .map(|offer| TradeOffer {
                id: number(&offer["tradeofferid"]),
                partner: steam_id(number(&offer["accountid_other"]) as u32),
                message: text(&offer["message"]),
                sent,
                created: number(&offer["time_created"]),
                expires: number(&offer["expiration_time"]),
                state: offer_state(number(&offer["trade_offer_state"])),
                give: items(&offer["items_to_give"]),
                receive: items(&offer["items_to_receive"]),
            })
            .collect::<Vec<_>>()
    };
    let mut offers = read("trade_offers_received", false);
    offers.extend(read("trade_offers_sent", true));
    offers
}

// --- Notifications ------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notification {
    pub id: u64,
    pub title: String,
    pub text: String,
    pub app_id: Option<u32>,
    pub time: u64,
    pub read: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notifications {
    pub list: Vec<Notification>,
    pub unread: u32,
    pub gifts: u32,
    pub friend_invites: u32,
    /// Trades and market listings that wait for the mobile app.
    pub confirmations: u32,
}

pub async fn notifications(session: &CmSession) -> Result<Notifications> {
    let request = Fields::default()
        .with_number(3, true)
        .with_number(4, true)
        .with_number(5, true);
    let response = session.call_raw::<GetNotifications>(request).await?;
    let list = response.all_bytes(1);
    let mut list: Vec<_> = list
        .filter_map(|bytes| SteamNotificationData::parse_from_bytes(bytes).ok())
        .filter(|entry| !entry.hidden())
        .map(|entry| notification(&entry))
        .collect();
    list.sort_by_key(|entry| std::cmp::Reverse(entry.time));
    Ok(Notifications {
        list,
        unread: response.number(6) as u32,
        gifts: response.number(3) as u32,
        friend_invites: response.number(5) as u32,
        confirmations: response.number(2) as u32,
    })
}

fn notification(entry: &SteamNotificationData) -> Notification {
    let body: serde_json::Value = serde_json::from_str(entry.body_data()).unwrap_or_default();
    let text = |keys: &[&str]| {
        let found = keys.iter().find_map(|key| match &body[*key] {
            serde_json::Value::String(text) if !text.is_empty() => Some(text.clone()),
            _ => None,
        });
        found.unwrap_or_default()
    };
    let number = |key: &str| {
        let value = &body[key];
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
    };
    let kind = entry.notification_type.map_or(0, |kind| kind.value());
    let title = match kind {
        2 => "A gift for you",
        3 => "New comment",
        4 => "New item in your inventory",
        5 => "Friend request",
        6 => "News from Steam",
        8 => "A game on your wishlist is on sale",
        9 => "New trade offer",
        10 => "General message",
        11 => "Help request answered",
        12 => "Asynchronous game: your turn",
        13 => "New chat message",
        14 => "Moderator message",
        15 | 16 | 22 | 23 | 24 => "Steam Families",
        _ => "Notification",
    };
    let own_title = text(&["title", "item_name", "name"]);
    Notification {
        id: entry.notification_id(),
        title: if own_title.is_empty() {
            title.to_owned()
        } else {
            own_title
        },
        text: crate::text::from_bbcode(&text(&["body", "text", "message", "description"])),
        app_id: ["appid", "app_id", "source_appid"]
            .into_iter()
            .find_map(number)
            .and_then(|id| u32::try_from(id).ok())
            .filter(|id| *id != 0),
        time: entry.timestamp().into(),
        read: entry.read(),
    }
}

/// Marks everything as read.
pub async fn mark_notifications_read(session: &CmSession) -> Result<()> {
    let request = Fields::default().with_number(4, true);
    session.call_raw::<MarkRead>(request).await?;
    Ok(())
}

// --- Points Shop --------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reward {
    pub id: u32,
    pub app_id: u32,
    pub name: String,
    pub description: String,
    pub cost: u64,
    pub picture: String,
    pub animated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rewards {
    pub items: Vec<Reward>,
    pub total: u32,
    pub next: Option<String>,
}

/// Kinds of items, by Steam's numbers.
pub const REWARD_KINDS: &[(u32, &str)] = &[
    (3, "Profile backgrounds"),
    (13, "Mini-profile backgrounds"),
    (14, "Avatar frames"),
    (15, "Animated avatars"),
    (4, "Emoticons"),
    (11, "Stickers"),
    (12, "Chat effects"),
    (8, "Game profiles"),
    (16, "Keyboards"),
];

/// Points that can be spent.
pub async fn points(session: &CmSession) -> Result<u64> {
    let request = Fields::default().with_fixed64(1, session.steam_id());
    let response = session.call_raw::<GetPoints>(request).await?;
    Ok(response.message(1).number(1))
}

pub async fn rewards(
    session: &CmSession,
    kind: Option<u32>,
    app_id: Option<u32>,
    cursor: Option<&str>,
) -> Result<Rewards> {
    const COUNT: u32 = 60;
    let mut request = Fields::default()
        .with_text(4, "english")
        .with_number(5, COUNT);
    if let Some(app_id) = app_id {
        request = request.with_number(1, app_id);
    }
    if let Some(kind) = kind {
        request = request.with_number(3, kind);
    }
    if let Some(cursor) = cursor {
        request = request.with_text(6, cursor);
    }
    let response = session.call_raw::<QueryRewards>(request).await?;
    let items = response.messages(1).map(|entry| {
        let data = entry.message(13);
        let app_id = entry.number(1) as u32;
        let file = [4, 5].map(|field| data.text(field));
        let file = file.into_iter().find(|file| !file.is_empty());
        let title = data.text(2);
        Reward {
            id: entry.number(2) as u32,
            app_id,
            name: if title.is_empty() {
                data.text(1)
            } else {
                title
            },
            description: data.text(3),
            cost: entry.number(6),
            picture: file.map_or_else(String::new, |file| {
                format!("{ITEM_PICTURES}/items/{app_id}/{file}")
            }),
            animated: data.flag(8),
        }
    });
    let items: Vec<_> = items.filter(|item| !item.name.is_empty()).collect();
    let next = response.text(4);
    Ok(Rewards {
        items,
        total: response.number(2) as u32,
        next: (!next.is_empty() && Some(next.as_str()) != cursor).then_some(next),
    })
}

// --- Steam Families -----------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Member {
    pub steam_id: u64,
    pub role: &'static str,
    pub joined: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SharedApp {
    pub id: u32,
    pub name: String,
    pub owners: Vec<u64>,
    /// Whether the game may be shared.
    pub available: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Family {
    pub name: String,
    pub members: Vec<Member>,
    pub free_spots: u32,
    pub apps: Vec<SharedApp>,
}

/// The family of the account, or `None` if it is in none.
pub async fn family(session: &CmSession) -> Result<Option<Family>> {
    let steam_id = session.steam_id();
    let request = CFamilyGroups_GetFamilyGroupForUser_Request {
        steamid: Some(steam_id),
        include_family_group_response: Some(true),
        ..Default::default()
    };
    let response = session.call(request).await?;
    if response.is_not_member_of_any_group() || response.family_groupid() == 0 {
        return Ok(None);
    }
    let group = &response.family_group;
    let members = group.members.iter().map(|member| Member {
        steam_id: member.steamid(),
        role: match member.role.map_or(0, |role| role.value()) {
            1 => "Adult",
            2 => "Child",
            _ => "Member",
        },
        joined: member.time_joined().into(),
    });
    let request = CFamilyGroups_GetSharedLibraryApps_Request {
        family_groupid: response.family_groupid,
        include_own: Some(false),
        include_excluded: Some(true),
        language: Some("english".to_owned()),
        steamid: Some(steam_id),
        ..Default::default()
    };
    let shared = session.call(request).await?;
    let apps = shared.apps.iter().map(|app| SharedApp {
        id: app.appid(),
        name: app.name().to_owned(),
        owners: app.owner_steamids.clone(),
        available: app.exclude_reason.is_none_or(|reason| reason.value() == 0),
    });
    let mut apps: Vec<_> = apps.collect();
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
    Ok(Some(Family {
        name: group.name().to_owned(),
        members: members.collect(),
        free_spots: group.free_spots(),
        apps,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_recognized() {
        let id = 76_561_197_960_265_729;
        for text in [
            "1",
            "76561197960265729",
            " https://steamcommunity.com/profiles/76561197960265729/ ",
        ] {
            assert_eq!(named(text), Some(Named::Id(id)), "{text}");
        }
        let custom = Some(Named::Custom("some_name".into()));
        assert_eq!(named("steamcommunity.com/id/some_name/"), custom);
        assert_eq!(named("some_name"), custom);
        for bad in [
            "",
            "0",
            "https://evil.example/x",
            "a b",
            "steamcommunity.com/app/1",
        ] {
            assert_eq!(named(bad), None, "{bad}");
        }
    }

    #[test]
    fn offers_get_their_items() {
        let answer = serde_json::json!({
            "trade_offers_received": [{
                "tradeofferid": "77", "accountid_other": 1, "message": "hi",
                "trade_offer_state": 2, "time_created": 5,
                "items_to_give": [{ "appid": 440, "assetid": "9", "classid": "5", "instanceid": "0", "amount": "1" }],
                "items_to_receive": [{ "appid": 440, "assetid": "8", "classid": "6", "instanceid": "0", "amount": "3" }],
            }],
            "descriptions": [{ "classid": "5", "instanceid": "0", "name": "Hat", "tradable": true }],
        });
        let offers = offers(&answer);
        assert_eq!(offers.len(), 1);
        assert_eq!(
            (offers[0].id, offers[0].state, offers[0].sent),
            (77, "Active", false)
        );
        assert_eq!(offers[0].partner, ACCOUNT_BASE + 1);
        assert_eq!(
            (offers[0].give[0].name.as_str(), offers[0].give[0].tradable),
            ("Hat", true)
        );
        let unknown = &offers[0].receive[0];
        assert_eq!((unknown.name.as_str(), unknown.amount), ("Unknown item", 3));
        assert!(super::offers(&serde_json::Value::Null).is_empty());
    }

    #[test]
    fn notifications_are_readable() {
        let entry = |body: &str| SteamNotificationData {
            notification_id: Some(1),
            body_data: Some(body.into()),
            timestamp: Some(9),
            ..Default::default()
        };
        let read = notification(&entry(
            r#"{"appid":"620","title":"Sale","body":"[b]Now[/b]"}"#,
        ));
        assert_eq!(
            (read.title.as_str(), read.text.as_str(), read.app_id),
            ("Sale", "Now", Some(620))
        );
        let read = notification(&entry("not json"));
        assert_eq!((read.title.as_str(), read.app_id), ("Notification", None));
    }
}
