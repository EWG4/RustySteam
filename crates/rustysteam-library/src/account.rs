//! What Steam knows about the signed-in account: country, wallet, playtime and achievements.

use crate::error::Result;
use rustysteam_proto::messages::steammessages_player_steamclient::{
    CPlayer_GetAchievementsProgress_Request, CPlayer_GetOwnedGames_Request,
    CPlayer_GetTopAchievementsForGames_Request,
};
use rustysteam_proto::messages::steammessages_useraccount_steamclient::CUserAccount_GetClientWalletDetails_Request;
use rustysteam_proto::{CmSession, ConnectionTrait, ProtoError};
use std::collections::HashMap;

/// Apps per request for achievement progress.
const BATCH: usize = 100;
/// Steam only returns the rarest ones, and not more than this.
const TOP_ACHIEVEMENTS: u32 = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountInfo {
    /// Two letters. Determines the currency of the shop.
    pub country: Option<String>,
    /// Formatted balance; `None` without a wallet.
    pub wallet: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Playtime {
    pub minutes: u32,
    pub minutes_two_weeks: u32,
    /// Unix time, 0 if never played.
    pub last_played: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub unlocked: u32,
    pub total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Achievement {
    pub name: String,
    pub description: String,
    /// Address of the picture.
    pub icon: String,
    /// Share of players who have it, as text.
    pub players_percent: String,
}

pub async fn account_info(session: &CmSession) -> Result<AccountInfo> {
    let request = CUserAccount_GetClientWalletDetails_Request {
        include_formatted_balance: Some(true),
        ..Default::default()
    };
    let wallet = session
        .connection()
        .service_method(request)
        .await
        .map_err(ProtoError::from)?;
    let text = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
    Ok(AccountInfo {
        // A wallet keeps its currency when its owner travels.
        country: text(wallet.wallet_country_code()).or_else(|| text(wallet.user_country_code())),
        wallet: text(wallet.formatted_balance()).filter(|_| wallet.has_wallet()),
    })
}

pub async fn playtimes(session: &CmSession) -> Result<HashMap<u32, Playtime>> {
    let request = CPlayer_GetOwnedGames_Request {
        steamid: Some(session.steam_id()),
        include_played_free_games: Some(true),
        include_free_sub: Some(true),
        skip_unvetted_apps: Some(false),
        ..Default::default()
    };
    let games = session
        .connection()
        .service_method(request)
        .await
        .map_err(ProtoError::from)?
        .games;
    let minutes = |value: i32| u32::try_from(value).unwrap_or_default();
    Ok(games
        .iter()
        .filter_map(|game| {
            let playtime = Playtime {
                minutes: minutes(game.playtime_forever()),
                minutes_two_weeks: minutes(game.playtime_2weeks()),
                last_played: game.rtime_last_played().into(),
            };
            Some((u32::try_from(game.appid()).ok()?, playtime))
        })
        .collect())
}

/// Achievement progress of the given apps. Apps without achievements are left out.
pub async fn achievement_progress(
    session: &CmSession,
    app_ids: &[u32],
) -> Result<HashMap<u32, Progress>> {
    let mut result = HashMap::new();
    for batch in app_ids.chunks(BATCH) {
        let request = CPlayer_GetAchievementsProgress_Request {
            steamid: Some(session.steam_id()),
            language: Some("english".to_owned()),
            appids: batch.to_vec(),
            include_unvetted_apps: Some(true),
            ..Default::default()
        };
        let response = session
            .connection()
            .service_method(request)
            .await
            .map_err(ProtoError::from)?;
        for entry in response.achievement_progress {
            if entry.total() > 0 {
                let progress = Progress {
                    unlocked: entry.unlocked(),
                    total: entry.total(),
                };
                result.insert(entry.appid(), progress);
            }
        }
    }
    Ok(result)
}

/// The rarest achievements the account has unlocked in an app.
pub async fn top_achievements(session: &CmSession, app_id: u32) -> Result<Vec<Achievement>> {
    let request = CPlayer_GetTopAchievementsForGames_Request {
        steamid: Some(session.steam_id()),
        language: Some("english".to_owned()),
        max_achievements: Some(TOP_ACHIEVEMENTS),
        appids: vec![app_id],
        ..Default::default()
    };
    let response = session
        .connection()
        .service_method(request)
        .await
        .map_err(ProtoError::from)?;
    let achievements = response
        .games
        .into_iter()
        .flat_map(|game| game.achievements);
    Ok(achievements
        .map(|entry| Achievement {
            name: entry.name().to_owned(),
            description: entry.desc().to_owned(),
            icon: format!(
                "https://cdn.steamstatic.com/steamcommunity/public/images/apps/{app_id}/{}",
                entry.icon()
            ),
            players_percent: entry.player_percent_unlocked().to_owned(),
        })
        .collect())
}
