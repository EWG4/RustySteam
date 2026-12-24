//! Keeps a session open for as long as the user wants to be signed in.

use crate::reconnect::{ConnectionState, EndReason, ReconnectMachine, Signal};
use crate::roster::PersonaState;
use crate::service::{self, FriendsCommand, FriendsEvent};
use rustysteam_proto::session::discover_servers;
use rustysteam_proto::{CmSession, Logon, ServerList, SessionStreams};
use std::future::Future;
use tokio::sync::{mpsc, watch};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// How an attempt or a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Worth trying again.
    Lost,
    Ended(EndReason),
}

/// Opens sessions and runs them. A trait so that [`supervise`] can be tested without Steam.
pub trait Connector: Send {
    type Session: Send;

    fn connect(&mut self) -> impl Future<Output = Result<Self::Session, Outcome>> + Send;

    /// Runs until the session is over.
    fn serve(&mut self, session: Self::Session) -> impl Future<Output = Outcome> + Send;
}

/// Connects, and connects again whenever the session is lost, until `cancel` fires or Steam
/// ends the login for good. `state` always reflects the current [`ConnectionState`].
pub async fn supervise<C: Connector>(
    mut connector: C,
    state: watch::Sender<ConnectionState>,
    cancel: CancellationToken,
) {
    let run = async {
        let mut machine = ReconnectMachine::default();
        let mut session = None;
        let mut current = machine.signal(Signal::Start);
        loop {
            state.send_replace(current);
            let signal = match current {
                ConnectionState::Connecting { attempt } => {
                    info!(attempt, "connecting to Steam");
                    match connector.connect().await {
                        Ok(opened) => {
                            session = Some(opened);
                            Signal::Connected
                        }
                        Err(outcome) => outcome.into(),
                    }
                }
                ConnectionState::Online => match session.take() {
                    Some(session) => connector.serve(session).await.into(),
                    None => Signal::Lost,
                },
                ConnectionState::Backoff { attempt, delay } => {
                    info!(attempt, ?delay, "waiting before the next attempt");
                    sleep(delay).await;
                    Signal::RetryDue
                }
                ConnectionState::Offline | ConnectionState::Ended(_) => return,
            };
            current = machine.signal(signal);
        }
    };
    tokio::select! {
        _ = cancel.cancelled() => {
            state.send_replace(ConnectionState::Offline);
        }
        () = run => {}
    }
}

impl From<Outcome> for Signal {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Lost => Signal::Lost,
            Outcome::Ended(reason) => Signal::Ended(reason),
        }
    }
}

/// [`Connector`] for real Steam sessions.
pub struct SteamConnector<T> {
    account: String,
    token: T,
    servers: Option<ServerList>,
    session: watch::Sender<Option<CmSession>>,
    persona: watch::Receiver<PersonaState>,
    commands: mpsc::Receiver<FriendsCommand>,
    events: mpsc::Sender<FriendsEvent>,
}

impl<T: Fn() -> String + Send> SteamConnector<T> {
    /// `token` returns the refresh token; it is called for each attempt so that the secret
    /// does not have to be kept here. `session` receives the open session, for other users of
    /// the connection such as downloads.
    pub fn new(
        account: String,
        token: T,
        session: watch::Sender<Option<CmSession>>,
        persona: watch::Receiver<PersonaState>,
        commands: mpsc::Receiver<FriendsCommand>,
        events: mpsc::Sender<FriendsEvent>,
    ) -> Self {
        Self {
            account,
            token,
            servers: None,
            session,
            persona,
            commands,
            events,
        }
    }

    async fn open(&mut self) -> rustysteam_proto::Result<(CmSession, SessionStreams)> {
        let servers = match &self.servers {
            // Hands out a different server on each use.
            Some(servers) => servers,
            None => self.servers.insert(discover_servers().await?),
        };
        let token = (self.token)();
        let logon = Logon::RefreshToken {
            account: &self.account,
            token: &token,
        };
        CmSession::connect(servers, logon).await
    }
}

impl<T: Fn() -> String + Send> Connector for SteamConnector<T> {
    type Session = (CmSession, SessionStreams);

    async fn connect(&mut self) -> Result<Self::Session, Outcome> {
        self.open().await.map_err(|error| {
            warn!(%error, "could not connect");
            if error.is_auth_rejection() {
                Outcome::Ended(EndReason::Rejected)
            } else {
                Outcome::Lost
            }
        })
    }

    async fn serve(&mut self, (session, streams): Self::Session) -> Outcome {
        self.session.send_replace(Some(session.clone()));
        let outcome = service::run(
            &session,
            streams,
            &mut self.persona,
            &mut self.commands,
            &self.events,
        )
        .await;
        self.session.send_replace(None);
        outcome
    }
}

/// Other tasks must not keep using a session nobody looks after any more.
impl<T> Drop for SteamConnector<T> {
    fn drop(&mut self) {
        self.session.send_replace(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    /// Plays back what each connection attempt and each session ends with.
    struct Script {
        connects: VecDeque<Result<(), Outcome>>,
        sessions: VecDeque<Outcome>,
        log: Arc<Mutex<Vec<&'static str>>>,
    }

    impl Connector for Script {
        type Session = ();

        async fn connect(&mut self) -> Result<(), Outcome> {
            self.log.lock().unwrap().push("connect");
            match self.connects.pop_front() {
                Some(result) => result,
                None => std::future::pending().await,
            }
        }

        async fn serve(&mut self, (): ()) -> Outcome {
            self.log.lock().unwrap().push("serve");
            match self.sessions.pop_front() {
                Some(outcome) => outcome,
                None => std::future::pending().await,
            }
        }
    }

    type Log = Arc<Mutex<Vec<&'static str>>>;

    fn script(connects: Vec<Result<(), Outcome>>, sessions: Vec<Outcome>) -> (Script, Log) {
        let log = Log::default();
        let script = Script {
            connects: connects.into(),
            sessions: sessions.into(),
            log: Arc::clone(&log),
        };
        (script, log)
    }

    #[tokio::test(start_paused = true)]
    async fn reconnects_until_the_login_is_rejected() {
        let rejected = Outcome::Ended(EndReason::Rejected);
        let (script, log) = script(
            vec![
                Err(Outcome::Lost),
                Ok(()),
                Err(Outcome::Lost),
                Err(rejected),
            ],
            vec![Outcome::Lost],
        );
        let (tx, rx) = watch::channel(ConnectionState::default());
        supervise(script, tx, CancellationToken::new()).await;
        assert_eq!(*rx.borrow(), ConnectionState::Ended(EndReason::Rejected));
        let log = log.lock().unwrap();
        assert_eq!(*log, ["connect", "connect", "serve", "connect", "connect"]);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_ends_an_open_session() {
        let (script, _) = script(vec![Ok(())], vec![]);
        let (tx, mut rx) = watch::channel(ConnectionState::default());
        let cancel = CancellationToken::new();
        let task = tokio::spawn(supervise(script, tx, cancel.clone()));
        rx.wait_for(|state| *state == ConnectionState::Online)
            .await
            .unwrap();
        cancel.cancel();
        task.await.unwrap();
        assert_eq!(*rx.borrow(), ConnectionState::Offline);
    }
}
