//! What Steam knows about the signed-in account: country, wallet, playtime and achievements.

use crate::error::Result;
use rustysteam_proto::messages::steammessages_clientserver_2::{
    CMsgClientRequestFreeLicense, CMsgClientRequestFreeLicenseResponse,
};
use rustysteam_proto::messages::steammessages_clientserver_userstats::{
    CMsgClientGetUserStats, CMsgClientGetUserStatsResponse,
};
use rustysteam_proto::messages::steammessages_player_steamclient::{
    CPlayer_GetAchievementsProgress_Request, CPlayer_GetOwnedGames_Request,
};
use rustysteam_proto::messages::steammessages_useraccount_steamclient::CUserAccount_GetClientWalletDetails_Request;
use rustysteam_proto::raw::Fields;
use rustysteam_proto::{CmSession, ConnectionTrait, ProtoError, methods};
use std::collections::HashMap;

methods! {
    GetGameAchievements = "Player.GetGameAchievements#1";
}

/// Apps per request for achievement progress.
const BATCH: usize = 100;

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
    /// Unix time, `None` while it is locked.
    pub unlocked: Option<u64>,
    /// The publisher does not want it to be described before it is unlocked.
    pub hidden: bool,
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

/// All achievements of an app: unlocked ones first, the latest at the top, then the others by
/// how common they are.
pub async fn achievements(session: &CmSession, app_id: u32) -> Result<Vec<Achievement>> {
    let request = Fields::default()
        .with_number(1, app_id)
        .with_text(2, "english");
    let stats = async {
        let request = CMsgClientGetUserStats {
            game_id: Some(app_id.into()),
            steam_id_for_user: Some(session.steam_id()),
            schema_local_version: Some(-1),
            ..Default::default()
        };
        let answer: CMsgClientGetUserStatsResponse = session
            .connection()
            .job(request)
            .await
            .map_err(ProtoError::from)?;
        Ok::<_, ProtoError>(answer)
    };
    let (list, stats) = tokio::join!(session.call_raw::<GetGameAchievements>(request), stats);
    let (list, stats): (_, CMsgClientGetUserStatsResponse) = (list?, stats?);
    let mut unlocked = HashMap::new();
    for block in &stats.achievement_blocks {
        for (bit, time) in (0..).zip(&block.unlock_time) {
            if *time > 0 {
                unlocked.insert(key(block.achievement_id(), bit), u64::from(*time));
            }
        }
    }
    let mut achievements: Vec<_> = list
        .messages(1)
        .map(|entry| achievement(app_id, &entry, &unlocked))
        .collect();
    achievements.sort_by(|a, b| {
        let share = |entry: &Achievement| entry.players_percent.parse().unwrap_or(0.0_f32);
        let common = || share(b).total_cmp(&share(a));
        b.unlocked.cmp(&a.unlocked).then_with(common)
    });
    Ok(achievements)
}

/// Achievements are bits of statistics.
fn key(statistic: u32, bit: u32) -> u64 {
    u64::from(statistic) << 8 | u64::from(bit)
}

fn achievement(app_id: u32, entry: &Fields, unlocked: &HashMap<u64, u64>) -> Achievement {
    let unlocked = unlocked.get(&entry.number(8)).copied();
    let icon = match entry.text(5) {
        gray if unlocked.is_none() && !gray.is_empty() => gray,
        _ => entry.text(4),
    };
    Achievement {
        name: entry.text(2),
        description: entry.text(3),
        icon: format!(
            "https://cdn.steamstatic.com/steamcommunity/public/images/apps/{app_id}/{icon}"
        ),
        players_percent: entry.text(7),
        unlocked,
        hidden: entry.flag(6),
    }
}

/// Adds a free app to the account. Returns whether Steam has granted it; it refuses apps that
/// cost something.
pub async fn add_free_app(session: &CmSession, app_id: u32) -> Result<bool> {
    let request = CMsgClientRequestFreeLicense {
        appids: vec![app_id],
        ..Default::default()
    };
    let answer: CMsgClientRequestFreeLicenseResponse = session
        .connection()
        .job(request)
        .await
        .map_err(ProtoError::from)?;
    Ok(answer.granted_appids.contains(&app_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn achievements_know_whether_they_are_unlocked() {
        let entry = |key: u32| {
            Fields::default()
                .with_text(2, "Name")
                .with_text(4, "color.jpg")
                .with_text(5, "gray.jpg")
                .with_text(7, "17.6")
                .with_number(8, key)
        };
        let unlocked = HashMap::from([(key(3, 17), 99)]);
        // 785 is bit 17 of statistic 3.
        let open = achievement(1, &entry(785), &unlocked);
        assert_eq!(open.unlocked, Some(99));
        assert!(open.icon.ends_with("/1/color.jpg"));
        let locked = achievement(1, &entry(784), &unlocked);
        assert_eq!(locked.unlocked, None);
        assert!(locked.icon.ends_with("/1/gray.jpg"));
    }
}
