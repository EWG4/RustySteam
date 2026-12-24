//! Group chats. Voice is not covered.

use crate::account::steam_id;
use crate::error::Result;
use crate::text::from_bbcode;
use rustysteam_proto::CmSession;
use rustysteam_proto::messages::steammessages_chat_steamclient::{
    CChatRoom_GetMessageHistory_Request, CChatRoom_GetMyChatRoomGroups_Request,
    CChatRoom_SendChatMessage_Request,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Room {
    pub id: u64,
    pub name: String,
    pub voice: bool,
    pub last_message: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Group {
    pub id: u64,
    pub name: String,
    pub tagline: String,
    pub online: u32,
    /// Some of the members, for groups without a name.
    pub members: Vec<u64>,
    /// Hexadecimal SHA-1 of the picture.
    pub avatar: Option<String>,
    pub rooms: Vec<Room>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct GroupMessage {
    pub sender: u64,
    pub time: u64,
    pub ordinal: u32,
    pub text: String,
}

/// Messages are private, so they are not printed.
impl std::fmt::Debug for GroupMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroupMessage").finish_non_exhaustive()
    }
}

pub async fn groups(session: &CmSession) -> Result<Vec<Group>> {
    let request = CChatRoom_GetMyChatRoomGroups_Request::default();
    let response = session.call(request).await?;
    let groups = response.chat_room_groups.iter().map(|pair| {
        let group = &pair.group_summary;
        let avatar = group.chat_group_avatar_sha();
        let known = avatar.iter().any(|byte| *byte != 0);
        let mut rooms: Vec<_> = group.chat_rooms.iter().collect();
        rooms.sort_by_key(|room| room.sort_order());
        Group {
            id: group.chat_group_id(),
            name: group.chat_group_name().to_owned(),
            tagline: group.chat_group_tagline().to_owned(),
            online: group.active_member_count(),
            members: group.top_members.iter().copied().map(steam_id).collect(),
            avatar: known.then(|| avatar.iter().map(|byte| format!("{byte:02x}")).collect()),
            rooms: rooms
                .into_iter()
                .map(|room| Room {
                    id: room.chat_id(),
                    name: match room.chat_name() {
                        "" => "Main".to_owned(),
                        name => name.to_owned(),
                    },
                    voice: room.voice_allowed(),
                    last_message: room.time_last_message().into(),
                })
                .collect(),
        }
    });
    Ok(groups.collect())
}

/// The latest messages of a room, oldest first.
pub async fn history(session: &CmSession, group: u64, room: u64) -> Result<Vec<GroupMessage>> {
    const COUNT: u32 = 100;
    let request = CChatRoom_GetMessageHistory_Request {
        chat_group_id: Some(group),
        chat_id: Some(room),
        max_count: Some(COUNT),
        ..Default::default()
    };
    let response = session.call(request).await?;
    let messages = response.messages.iter();
    let mut messages: Vec<_> = messages
        .filter(|message| !message.deleted() && !message.message().is_empty())
        .map(|message| GroupMessage {
            sender: steam_id(message.sender()),
            time: message.server_timestamp().into(),
            ordinal: message.ordinal(),
            text: from_bbcode(message.message()),
        })
        .collect();
    messages.sort_by_key(|message| (message.time, message.ordinal));
    Ok(messages)
}

pub async fn send(session: &CmSession, group: u64, room: u64, text: &str) -> Result<()> {
    let request = CChatRoom_SendChatMessage_Request {
        chat_group_id: Some(group),
        chat_id: Some(room),
        message: Some(text.to_owned()),
        echo_to_sender: Some(true),
        ..Default::default()
    };
    session.call(request).await?;
    Ok(())
}
