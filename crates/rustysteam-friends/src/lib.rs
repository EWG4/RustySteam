//! Friends, presence and chat, and keeping the session alive.
//!
//! * [`roster`]: who is on the friends list and what they are doing.
//! * [`chat`]: messages and conversations.
//! * [`reconnect`]: the state machine that decides when to connect again.
//! * [`supervisor`]: drives that state machine with real connections.
//! * [`service`]: exchanges friends and chat messages during one session.

pub mod chat;
pub mod reconnect;
pub mod roster;
pub mod service;
pub mod supervisor;

pub use chat::{ChatMessage, Conversation};
pub use reconnect::{ConnectionState, EndReason, ReconnectMachine};
pub use roster::{Friend, PersonaState, Relationship, Roster};
pub use service::{FriendsCommand, FriendsEvent};
pub use supervisor::{SteamConnector, supervise};
