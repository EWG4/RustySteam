//! Friends and chat traffic of one session.

use crate::chat::ChatMessage;
use crate::reconnect::EndReason;
use crate::roster::{Friend, PersonaState, Roster};
use crate::supervisor::Outcome;
use futures_util::StreamExt;
use rustysteam_proto::messages::steammessages_clientserver_friends::{
    CMsgClientAddFriend, CMsgClientAddFriendResponse, CMsgClientChangeStatus,
    CMsgClientRemoveFriend, CMsgClientRequestFriendData,
};
use rustysteam_proto::messages::steammessages_friendmessages_steamclient::{
    CFriendMessages_GetRecentMessages_Request, CFriendMessages_IncomingMessage_Notification,
    CFriendMessages_SendMessage_Request,
};
use rustysteam_proto::{CmSession, ConnectionTrait, NetworkError, SessionStreams};
use std::fmt;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior, interval, interval_at, sleep};
use tracing::{debug, info, warn};

const PING_INTERVAL: Duration = Duration::from_secs(30);
/// Unanswered pings in a row after which the connection counts as broken.
const MAX_MISSED_PINGS: u32 = 2;
/// Presence changes arrive in bursts; the UI gets one combined update per interval.
const ROSTER_INTERVAL: Duration = Duration::from_millis(250);
const HISTORY_COUNT: u32 = 50;
/// Friends per persona request, and the pause between requests. Steam answers with a message
/// for each of them, and `steam-vent` drops messages once 16 are waiting.
const PERSONA_BATCH: usize = 10;
const PERSONA_PAUSE: Duration = Duration::from_millis(250);
/// How often, and how many times, details are requested again for friends without a name.
const PERSONA_RETRY: Duration = Duration::from_secs(6);
const PERSONA_RETRIES: u32 = 4;
/// Status, name, presence, last seen and game info, in Steam's `EClientPersonaStateFlag`.
const PERSONA_FIELDS: u32 = 1 | 2 | 16 | 64 | 256;
const ENTRY_TEXT: i32 = 1;
const ENTRY_TYPING: i32 = 2;

pub enum FriendsCommand {
    Send {
        friend: u64,
        text: String,
    },
    LoadHistory {
        friend: u64,
    },
    /// Tells the other side that a message is being written.
    Typing {
        friend: u64,
    },
    /// Sends a friend request.
    Add {
        person: u64,
    },
    /// Accepts a friend request.
    Accept {
        person: u64,
    },
    /// Ends a friendship, or declines or withdraws a request.
    Remove {
        person: u64,
    },
}

/// Leaves out the message text.
impl fmt::Debug for FriendsCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Send { .. } => "Send",
            Self::LoadHistory { .. } => "LoadHistory",
            Self::Typing { .. } => "Typing",
            Self::Add { .. } => "Add",
            Self::Accept { .. } => "Accept",
            Self::Remove { .. } => "Remove",
        })
    }
}

#[derive(Debug)]
pub enum FriendsEvent {
    /// The complete list, sorted for display.
    Roster(Vec<Friend>),
    /// A new message, received or successfully sent.
    Message(ChatMessage),
    /// Earlier messages, in no particular order.
    History(Vec<ChatMessage>),
    Typing {
        friend: u64,
    },
    SendFailed {
        friend: u64,
        text: String,
        reason: String,
    },
    /// The outcome of a friend request, to be shown to the user.
    Answer(String),
}

enum Done {
    Ping(bool),
    Event(FriendsEvent),
    Nothing,
}

/// Handles the session until it is lost or ended.
pub async fn run(
    session: &CmSession,
    mut streams: SessionStreams,
    persona: &mut watch::Receiver<PersonaState>,
    commands: &mut mpsc::Receiver<FriendsCommand>,
    events: &mpsc::Sender<FriendsEvent>,
) -> Outcome {
    info!("signed in");
    let initial = *persona.borrow_and_update();
    if let Err(error) = set_persona(session, initial).await {
        warn!(%error, "could not set the online status");
        return Outcome::Lost;
    }
    let mut roster = Roster::default();
    let mut roster_changed = false;
    // Requests run beside the loop, so a slow answer does not hold up incoming messages.
    let mut requests = JoinSet::new();
    let mut missed_pings = 0;
    let mut persona_open = true;
    let mut commands_open = true;
    let mut ping = interval(PING_INTERVAL);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut retry = interval_at(Instant::now() + PERSONA_RETRY, PERSONA_RETRY);
    retry.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut retries = PERSONA_RETRIES;
    let mut publish = interval(ROSTER_INTERVAL);
    publish.set_missed_tick_behavior(MissedTickBehavior::Delay);

    loop {
        let event = tokio::select! {
            Some(code) = streams.logged_off.next() => return logged_off(code),
            Some(list) = streams.friends_list.next() => {
                let unknown = roster.apply_list(&list);
                debug!(new = unknown.len(), "friends list received");
                roster_changed = true;
                if !unknown.is_empty() {
                    let session = session.clone();
                    requests.spawn(async move {
                        if let Err(error) = request_personas(&session, unknown).await {
                            warn!(%error, "could not request friend details");
                        }
                        Done::Nothing
                    });
                }
                None
            }
            Some(update) = streams.persona_states.next() => {
                roster_changed |= roster.apply_personas(&update);
                None
            }
            Some(message) = streams.incoming_chat.next() => incoming(&message),
            _ = retry.tick(), if retries > 0 => {
                let unnamed = roster.unnamed();
                if !unnamed.is_empty() {
                    retries -= 1;
                    debug!(count = unnamed.len(), "requesting missing friend details again");
                    let session = session.clone();
                    requests.spawn(async move {
                        if let Err(error) = request_personas(&session, unnamed).await {
                            warn!(%error, "could not request friend details");
                        }
                        Done::Nothing
                    });
                }
                None
            }
            _ = publish.tick(), if roster_changed => {
                roster_changed = false;
                Some(FriendsEvent::Roster(roster.sorted()))
            }
            command = commands.recv(), if commands_open => {
                match command {
                    Some(command) => {
                        requests.spawn(execute(session.clone(), command));
                    }
                    None => commands_open = false,
                }
                None
            }
            changed = persona.changed(), if persona_open => {
                persona_open = changed.is_ok();
                let state = *persona.borrow_and_update();
                let session = session.clone();
                requests.spawn(async move {
                    if let Err(error) = set_persona(&session, state).await {
                        warn!(%error, "could not set the online status");
                    }
                    Done::Nothing
                });
                None
            }
            _ = ping.tick() => {
                let session = session.clone();
                requests.spawn(async move {
                    let answer = session.ping().await;
                    if let Err(error) = &answer {
                        warn!(%error, "Steam did not answer");
                    }
                    Done::Ping(answer.is_ok())
                });
                None
            }
            Some(done) = requests.join_next() => match done {
                Ok(Done::Ping(true)) => {
                    missed_pings = 0;
                    None
                }
                Ok(Done::Ping(false)) => {
                    missed_pings += 1;
                    if missed_pings >= MAX_MISSED_PINGS {
                        warn!("the connection is dead");
                        return Outcome::Lost;
                    }
                    None
                }
                Ok(Done::Event(event)) => Some(event),
                Ok(Done::Nothing) => None,
                Err(error) => {
                    warn!(%error, "a request task failed");
                    None
                }
            },
        };
        if let Some(event) = event
            && events.send(event).await.is_err()
        {
            debug!("nobody is listening for friends events");
        }
    }
}

/// Decides what a `LoggedOff` message means for the session.
fn logged_off(code: i32) -> Outcome {
    warn!(code, "Steam ended the session");
    match code {
        // InvalidPassword, AccessDenied, Banned, Revoked, Expired, AccountDisabled
        5 | 15 | 17 | 26 | 27 | 43 => Outcome::Ended(EndReason::Rejected),
        // LoggedInElsewhere, LogonSessionReplaced
        6 | 34 => Outcome::Ended(EndReason::Replaced),
        _ => Outcome::Lost,
    }
}

fn incoming(message: &CFriendMessages_IncomingMessage_Notification) -> Option<FriendsEvent> {
    let friend = message.steamid_friend();
    match message.chat_entry_type() {
        ENTRY_TEXT => {
            let plain = message.message_no_bbcode();
            let text = if plain.is_empty() {
                message.message()
            } else {
                plain
            };
            Some(FriendsEvent::Message(ChatMessage {
                friend,
                // Sent by ourselves from another client.
                outgoing: message.local_echo(),
                text: text.to_owned(),
                timestamp: message.rtime32_server_timestamp(),
                ordinal: message.ordinal(),
            }))
        }
        ENTRY_TYPING if !message.local_echo() => Some(FriendsEvent::Typing { friend }),
        _ => None,
    }
}

async fn execute(session: CmSession, command: FriendsCommand) -> Done {
    match command {
        FriendsCommand::Send { friend, text } => {
            Done::Event(match send(&session, friend, &text).await {
                Ok(message) => FriendsEvent::Message(message),
                Err(error) => FriendsEvent::SendFailed {
                    friend,
                    text,
                    reason: error.to_string(),
                },
            })
        }
        FriendsCommand::LoadHistory { friend } => match history(&session, friend).await {
            Ok(messages) => Done::Event(FriendsEvent::History(messages)),
            Err(error) => {
                warn!(%error, "could not load the chat history");
                Done::Nothing
            }
        },
        FriendsCommand::Typing { friend } => {
            let request = CFriendMessages_SendMessage_Request {
                steamid: Some(friend),
                chat_entry_type: Some(ENTRY_TYPING),
                ..Default::default()
            };
            if let Err(error) = session.connection().service_method(request).await {
                debug!(%error, "could not tell that somebody is typing");
            }
            Done::Nothing
        }
        FriendsCommand::Add { person } | FriendsCommand::Accept { person } => {
            let accepted = matches!(command, FriendsCommand::Accept { .. });
            let request = CMsgClientAddFriend {
                steamid_to_add: Some(person),
                ..Default::default()
            };
            let answer: Result<CMsgClientAddFriendResponse, _> =
                session.connection().job(request).await;
            Done::Event(FriendsEvent::Answer(match answer {
                Ok(answer) if accepted && answer.eresult() == 1 => {
                    format!("You and {} are friends now", answer.persona_name_added())
                }
                Ok(answer) => added(answer.eresult(), answer.persona_name_added()),
                Err(error) => format!("The friend request failed: {error}"),
            }))
        }
        FriendsCommand::Remove { person } => {
            let request = CMsgClientRemoveFriend {
                friendid: Some(person),
                ..Default::default()
            };
            // Steam answers with a new friends list.
            match session.connection().send(request).await {
                Ok(()) => Done::Nothing,
                Err(error) => {
                    Done::Event(FriendsEvent::Answer(format!("That did not work: {error}")))
                }
            }
        }
    }
}

/// What Steam's answer to a friend request means.
fn added(code: i32, name: &str) -> String {
    let name = if name.is_empty() { "This person" } else { name };
    match code {
        1 => format!("Friend request sent to {name}"),
        14 | 29 => format!("{name} is your friend already, or was asked before"),
        15 => "Your account cannot send friend requests yet, or was blocked".to_owned(),
        25 => "Your friends list is full".to_owned(),
        40 => format!("{name} has blocked you"),
        84 => "Too many requests. Try again later".to_owned(),
        code => format!("Steam has refused the friend request (code {code})"),
    }
}

async fn send(session: &CmSession, friend: u64, text: &str) -> Result<ChatMessage, NetworkError> {
    let response = session
        .connection()
        .service_method(CFriendMessages_SendMessage_Request {
            steamid: Some(friend),
            chat_entry_type: Some(ENTRY_TEXT),
            message: Some(text.to_owned()),
            contains_bbcode: Some(false),
            ..Default::default()
        })
        .await?;
    // Set when Steam's filter has changed the message.
    let sent = Some(response.modified_message()).filter(|modified| !modified.is_empty());
    Ok(ChatMessage {
        friend,
        outgoing: true,
        text: sent.unwrap_or(text).to_owned(),
        timestamp: response.server_timestamp(),
        ordinal: response.ordinal(),
    })
}

async fn history(session: &CmSession, friend: u64) -> Result<Vec<ChatMessage>, NetworkError> {
    let own_id = session.steam_id();
    let response = session
        .connection()
        .service_method(CFriendMessages_GetRecentMessages_Request {
            steamid1: Some(own_id),
            steamid2: Some(friend),
            count: Some(HISTORY_COUNT),
            bbcode_format: Some(false),
            ..Default::default()
        })
        .await?;
    // Messages name the author by account ID, the lower half of the Steam ID.
    let own_account = own_id as u32;
    Ok(response
        .messages
        .iter()
        .map(|message| ChatMessage {
            friend,
            outgoing: message.accountid() == own_account,
            text: message.message().to_owned(),
            timestamp: message.timestamp(),
            ordinal: message.ordinal(),
        })
        .collect())
}

async fn set_persona(session: &CmSession, state: PersonaState) -> Result<(), NetworkError> {
    session
        .connection()
        .send(CMsgClientChangeStatus {
            persona_state: Some(state.code()),
            persona_set_by_user: Some(true),
            ..Default::default()
        })
        .await
}

async fn request_personas(session: &CmSession, friends: Vec<u64>) -> Result<(), NetworkError> {
    for (index, batch) in friends.chunks(PERSONA_BATCH).enumerate() {
        if index > 0 {
            sleep(PERSONA_PAUSE).await;
        }
        let request = CMsgClientRequestFriendData {
            persona_state_requested: Some(PERSONA_FIELDS),
            friends: batch.to_vec(),
            ..Default::default()
        };
        session.connection().send(request).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(kind: i32) -> CFriendMessages_IncomingMessage_Notification {
        CFriendMessages_IncomingMessage_Notification {
            steamid_friend: Some(7),
            chat_entry_type: Some(kind),
            message: Some("[b]hi[/b]".into()),
            message_no_bbcode: Some("hi".into()),
            rtime32_server_timestamp: Some(9),
            ..Default::default()
        }
    }

    #[test]
    fn notifications_become_events() {
        match incoming(&notification(ENTRY_TEXT)) {
            Some(FriendsEvent::Message(message)) => {
                assert_eq!((message.friend, message.timestamp), (7, 9));
                assert_eq!(message.text, "hi");
                assert!(!message.outgoing);
            }
            other => panic!("{other:?}"),
        }
        let typing = incoming(&notification(ENTRY_TYPING));
        assert!(matches!(typing, Some(FriendsEvent::Typing { friend: 7 })));
        assert!(incoming(&notification(99)).is_none());
    }

    #[test]
    fn answers_to_friend_requests_are_explained() {
        assert_eq!(added(1, "Ann"), "Friend request sent to Ann");
        assert!(added(25, "").contains("full"));
        assert!(added(999, "").contains("999"));
    }

    #[test]
    fn logoff_codes_are_classified() {
        assert_eq!(logged_off(6), Outcome::Ended(EndReason::Replaced));
        assert_eq!(logged_off(27), Outcome::Ended(EndReason::Rejected));
        for code in [2, 20, 48, 9999] {
            assert_eq!(logged_off(code), Outcome::Lost);
        }
    }
}
