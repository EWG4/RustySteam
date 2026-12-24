//! The friends list and everybody's presence.

use rustysteam_proto::messages::steammessages_clientserver_friends::{
    CMsgClientFriendsList, CMsgClientPersonaState, cmsg_client_persona_state,
};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PersonaState {
    #[default]
    Offline,
    Online,
    Busy,
    Away,
    Snooze,
    LookingToTrade,
    LookingToPlay,
    Invisible,
}

impl PersonaState {
    const ALL: [Self; 8] = [
        Self::Offline,
        Self::Online,
        Self::Busy,
        Self::Away,
        Self::Snooze,
        Self::LookingToTrade,
        Self::LookingToPlay,
        Self::Invisible,
    ];

    /// Unknown values count as online: Steam only reports a state for people who are.
    pub fn from_code(code: u32) -> Self {
        usize::try_from(code)
            .ok()
            .and_then(|index| Self::ALL.get(index).copied())
            .unwrap_or(Self::Online)
    }

    pub fn code(self) -> u32 {
        self as u32
    }

    pub fn is_online(self) -> bool {
        !matches!(self, Self::Offline | Self::Invisible)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Offline => "Offline",
            Self::Online => "Online",
            Self::Busy => "Busy",
            Self::Away => "Away",
            Self::Snooze => "Snooze",
            Self::LookingToTrade => "Looking to trade",
            Self::LookingToPlay => "Looking to play",
            Self::Invisible => "Invisible",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relationship {
    Friend,
    /// They want to be friends.
    RequestReceived,
    /// We asked and they have not answered.
    RequestSent,
}

impl Relationship {
    fn from_code(code: u32) -> Option<Self> {
        match code {
            2 => Some(Self::RequestReceived),
            3 => Some(Self::Friend),
            4 => Some(Self::RequestSent),
            // None, blocked, ignored, suggested.
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Friend {
    pub steam_id: u64,
    pub relationship: Relationship,
    /// Empty until Steam has sent the persona.
    pub name: String,
    pub state: PersonaState,
    /// 0 when not in a game.
    pub game_id: u64,
    /// Only set by Steam for non-Steam games and some others.
    pub game_name: String,
    /// Hash that names the avatar on Steam's picture servers.
    pub avatar: Option<String>,
}

impl Friend {
    fn new(steam_id: u64, relationship: Relationship) -> Self {
        Self {
            steam_id,
            relationship,
            name: String::new(),
            state: PersonaState::Offline,
            game_id: 0,
            game_name: String::new(),
            avatar: None,
        }
    }

    pub fn display_name(&self) -> String {
        if self.name.is_empty() {
            self.steam_id.to_string()
        } else {
            self.name.clone()
        }
    }

    pub fn is_in_game(&self) -> bool {
        self.game_id != 0
    }

    /// Presence updates only carry the fields that changed.
    fn update(&mut self, update: &cmsg_client_persona_state::Friend) {
        if let Some(name) = &update.player_name {
            self.name.clone_from(name);
        }
        if let Some(state) = update.persona_state {
            self.state = PersonaState::from_code(state);
        }
        match (update.gameid, update.game_played_app_id) {
            (Some(id), _) => self.game_id = id,
            (None, Some(id)) => self.game_id = id.into(),
            (None, None) => {}
        }
        if let Some(name) = &update.game_name {
            self.game_name.clone_from(name);
        }
        if let Some(hash) = &update.avatar_hash {
            let is_set = hash.len() == 20 && hash.iter().any(|byte| *byte != 0);
            self.avatar = is_set.then(|| hash.iter().map(|byte| format!("{byte:02x}")).collect());
        }
        if !self.state.is_online() {
            self.game_id = 0;
        }
        if self.game_id == 0 {
            self.game_name.clear();
        }
    }
}

/// Clans and chat rooms appear in the same lists; people have account type 1.
fn is_person(steam_id: u64) -> bool {
    (steam_id >> 52) & 0xF == 1
}

#[derive(Debug, Default)]
pub struct Roster {
    friends: HashMap<u64, Friend>,
}

impl Roster {
    /// Applies a full or incremental list. Returns the people whose persona is not known yet.
    pub fn apply_list(&mut self, list: &CMsgClientFriendsList) -> Vec<u64> {
        if !list.bincremental() {
            let listed: HashMap<u64, ()> =
                list.friends.iter().map(|f| (f.ulfriendid(), ())).collect();
            self.friends.retain(|id, _| listed.contains_key(id));
        }
        let mut unknown = Vec::new();
        for entry in &list.friends {
            let id = entry.ulfriendid();
            if !is_person(id) {
                continue;
            }
            match Relationship::from_code(entry.efriendrelationship()) {
                Some(relationship) => {
                    let friend = self.friends.entry(id).or_insert_with(|| {
                        unknown.push(id);
                        Friend::new(id, relationship)
                    });
                    friend.relationship = relationship;
                }
                None => {
                    self.friends.remove(&id);
                }
            }
        }
        unknown
    }

    /// Applies presence updates. Returns whether anything visible changed.
    pub fn apply_personas(&mut self, message: &CMsgClientPersonaState) -> bool {
        let mut changed = false;
        for update in &message.friends {
            // Steam also reports ourselves and people we merely share a server with.
            if let Some(friend) = self.friends.get_mut(&update.friendid()) {
                let before = friend.clone();
                friend.update(update);
                changed |= *friend != before;
            }
        }
        changed
    }

    /// People whose details have not arrived.
    pub fn unnamed(&self) -> Vec<u64> {
        let unnamed = self
            .friends
            .values()
            .filter(|friend| friend.name.is_empty());
        unnamed.map(|friend| friend.steam_id).collect()
    }

    /// Requests first, then people in game, online, offline; by name within each group.
    pub fn sorted(&self) -> Vec<Friend> {
        let mut friends: Vec<_> = self.friends.values().cloned().collect();
        friends.sort_by_cached_key(|friend| {
            let group = match friend.relationship {
                Relationship::RequestReceived => 0,
                Relationship::RequestSent => 4,
                Relationship::Friend if friend.is_in_game() => 1,
                Relationship::Friend if friend.state.is_online() => 2,
                Relationship::Friend => 3,
            };
            (group, friend.name.to_lowercase(), friend.steam_id)
        });
        friends
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustysteam_proto::messages::steammessages_clientserver_friends::cmsg_client_friends_list;

    const ALICE: u64 = 76561197960265729;
    const BOB: u64 = 76561197960265730;
    const CLAN: u64 = 103582791429521409;

    fn list(incremental: bool, entries: &[(u64, u32)]) -> CMsgClientFriendsList {
        CMsgClientFriendsList {
            bincremental: Some(incremental),
            friends: entries
                .iter()
                .map(|(id, relationship)| cmsg_client_friends_list::Friend {
                    ulfriendid: Some(*id),
                    efriendrelationship: Some(*relationship),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn persona(update: cmsg_client_persona_state::Friend) -> CMsgClientPersonaState {
        CMsgClientPersonaState {
            friends: vec![update],
            ..Default::default()
        }
    }

    #[test]
    fn lists_are_merged_or_replaced() {
        let mut roster = Roster::default();
        assert_eq!(
            roster.apply_list(&list(false, &[(ALICE, 3), (CLAN, 3)])),
            [ALICE]
        );
        assert_eq!(roster.apply_list(&list(true, &[(BOB, 2)])), [BOB]);
        assert_eq!(roster.unnamed().len(), 2);
        let order: Vec<_> = roster.sorted().iter().map(|f| f.steam_id).collect();
        assert_eq!(order, [BOB, ALICE], "requests come first");

        assert!(roster.apply_list(&list(true, &[(ALICE, 0)])).is_empty());
        assert_eq!(roster.sorted().len(), 1);
        roster.apply_list(&list(false, &[]));
        assert!(roster.sorted().is_empty());
    }

    #[test]
    fn partial_updates_keep_other_fields() {
        let mut roster = Roster::default();
        roster.apply_list(&list(false, &[(ALICE, 3)]));
        assert!(
            roster.apply_personas(&persona(cmsg_client_persona_state::Friend {
                friendid: Some(ALICE),
                player_name: Some("Alice".into()),
                persona_state: Some(1),
                gameid: Some(440),
                avatar_hash: Some(vec![0xAB; 20]),
                ..Default::default()
            }))
        );
        let away = persona(cmsg_client_persona_state::Friend {
            friendid: Some(ALICE),
            persona_state: Some(3),
            ..Default::default()
        });
        assert!(roster.apply_personas(&away));
        assert!(!roster.apply_personas(&away), "nothing new");
        let alice = &roster.sorted()[0];
        assert_eq!(
            (alice.name.as_str(), alice.state),
            ("Alice", PersonaState::Away)
        );
        assert!(alice.is_in_game());
        assert!(roster.unnamed().is_empty());
        assert_eq!(alice.avatar, Some("ab".repeat(20)));

        roster.apply_personas(&persona(cmsg_client_persona_state::Friend {
            friendid: Some(ALICE),
            persona_state: Some(0),
            ..Default::default()
        }));
        assert!(!roster.sorted()[0].is_in_game());
    }

    #[test]
    fn strangers_are_ignored() {
        let mut roster = Roster::default();
        assert!(
            !roster.apply_personas(&persona(cmsg_client_persona_state::Friend {
                friendid: Some(BOB),
                persona_state: Some(1),
                ..Default::default()
            }))
        );
        assert!(roster.sorted().is_empty());
    }

    #[test]
    fn state_codes_round_trip() {
        for state in PersonaState::ALL {
            assert_eq!(PersonaState::from_code(state.code()), state);
        }
        assert_eq!(PersonaState::from_code(1000), PersonaState::Online);
    }
}
