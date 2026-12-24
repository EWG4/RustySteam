//! Everything the views display, and how events change it.

use crate::views::community::HubSection;
use crate::web::{WebPanel, WebRequest};
use anyhow::Result;
use rustysteam_app::backend::{
    Action, Answer, Browse, Command, DownloadStatus, DownloadUpdate, Event, Query, WebPage,
};
use rustysteam_app::logging::LogBuffer;
use rustysteam_app::settings::{Collection, HistoryEntry, Settings};
use rustysteam_app::storage::Storage;
use rustysteam_auth::{AuthEvent, GuardPrompt};
use rustysteam_friends::{ConnectionState, Conversation, Friend, FriendsEvent};
use rustysteam_library::account::{AccountInfo, Achievement, Playtime, Progress};
use rustysteam_library::components::Installer;
use rustysteam_library::managed::{GameState, RemovalPlan};
use rustysteam_library::{AppMetadata, Compatibility, LaunchOption, Library};
use rustysteam_store::{AppPage, Listing, NewsItem, StoreItem, Storefront, Tag};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_NOTICES: usize = 4;
/// Points of the speed graph.
const MAX_SAMPLES: usize = 120;
/// Recently played games whose announcements are fetched.
const NEWS_APPS: usize = 6;
const MAX_NEWS: usize = 200;
/// Answers about the community that are kept.
const MAX_ANSWERS: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Library,
    Store,
    Community,
    Downloads,
    Friends,
    Settings,
}

impl Tab {
    pub const ALL: [Self; 6] = [
        Self::Library,
        Self::Store,
        Self::Community,
        Self::Downloads,
        Self::Friends,
        Self::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Library => "Library",
            Self::Store => "Store",
            Self::Community => "Community",
            Self::Downloads => "Downloads",
            Self::Friends => "Friends",
            Self::Settings => "Settings",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|tab| tab.label().eq_ignore_ascii_case(name))
    }
}

/// Where the user is in the login process.
#[derive(Default)]
pub enum LoginStep {
    /// Looking for a stored login.
    #[default]
    Starting,
    SignedOut,
    /// A request is on its way.
    Busy,
    Qr {
        url: String,
        scanned: bool,
        /// When Steam has issued this code.
        since: f64,
    },
    Guard {
        prompt: GuardPrompt,
        rejected: bool,
    },
    SignedIn {
        account: String,
    },
}

/// Something fetched from the network.
#[derive(Clone)]
pub enum Remote<T> {
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> From<Result<T, String>> for Remote<T> {
    fn from(result: Result<T, String>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(error) => Self::Failed(error),
        }
    }
}

/// A window that has to be answered before anything else.
pub enum Dialog {
    Install {
        app_id: u32,
        /// Root of the chosen library.
        library: Option<PathBuf>,
    },
    Uninstall {
        plan: RemovalPlan,
        include_extra: bool,
    },
    /// The game cannot simply be started.
    NeedsSteam {
        app_id: u32,
    },
    LaunchOptions {
        app_id: u32,
        program: String,
        arguments: String,
    },
    /// Which version and which DLC to install.
    Versions {
        app_id: u32,
        branch: Option<String>,
        without_dlc: BTreeSet<u32>,
    },
    /// Installers of shared components.
    Components {
        app_id: u32,
    },
    NewCollection {
        app_id: u32,
        name: String,
    },
}

/// A game that can be played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub path: PathBuf,
    pub size: u64,
    /// Whether it is in a RustySteam library, not one of the official client.
    pub managed: bool,
}

pub struct State {
    pub settings: Settings,
    pub settings_changed: bool,
    pub logs: LogBuffer,
    pub login: LoginStep,
    pub login_error: Option<String>,
    pub remembers_login: bool,
    /// The store is being used without an account.
    pub guest: bool,
    pub connection: ConnectionState,
    pub account: AccountInfo,
    /// Games of the official client.
    pub library: Library,
    /// Games of RustySteam.
    pub storage: Storage,
    pub owned: Vec<AppMetadata>,
    pub playtimes: HashMap<u32, Playtime>,
    pub progress: HashMap<u32, Progress>,
    pub achievements: HashMap<u32, Vec<Achievement>>,
    pub news: Vec<NewsItem>,
    news_requested: HashSet<u32>,
    pub compatibility: HashMap<u32, Compatibility>,
    pub running: BTreeSet<u32>,
    /// Artwork of games the account does not own.
    pub listings: HashMap<u32, Listing>,
    /// Counts changes to what the library shows.
    pub library_revision: u64,
    pub downloads: Vec<DownloadUpdate>,
    /// Network and disk speed over time.
    pub speeds: HashMap<u32, VecDeque<(u64, u64)>>,
    pub friends: Vec<Friend>,
    pub conversations: HashMap<u64, Conversation>,
    pub open_chat: Option<u64>,
    /// People whose history has been requested.
    pub history_loaded: HashSet<u64>,
    /// Messages that could not be sent, to be put back into the input box.
    pub unsent: HashMap<u64, String>,
    pub typing: HashMap<u64, f64>,
    /// `None` until the store is opened.
    pub storefront: Option<Remote<Storefront>>,
    /// The last search term and what it found.
    pub search: Option<(String, Remote<Vec<StoreItem>>)>,
    pub categories: Vec<Tag>,
    pub browse: Option<(Browse, Remote<Vec<StoreItem>>)>,
    pub wishlist: Option<Remote<Vec<StoreItem>>>,
    pub store_pages: HashMap<u32, Remote<Box<AppPage>>>,
    /// The app whose page is open.
    pub open_app: Option<u32>,
    pub go_to: Option<Tab>,
    /// A page to be shown inside the window.
    pub web: Option<WebRequest>,
    pub answers: HashMap<Query, Remote<Rc<Answer>>>,
    /// The game and section to open in the community.
    pub hub: Option<(u32, HubSection)>,
    /// Installers of shared components, by game.
    pub installers: HashMap<u32, Vec<Installer>>,
    pub dialog: Option<Dialog>,
    /// Messages and when each was first shown.
    pub notices: VecDeque<(String, Option<f64>)>,
    outbox: Vec<Command>,
}

impl State {
    pub fn new(settings: Settings, logs: LogBuffer) -> Self {
        Self {
            settings,
            settings_changed: false,
            logs,
            login: LoginStep::default(),
            login_error: None,
            remembers_login: true,
            guest: false,
            connection: ConnectionState::Offline,
            account: AccountInfo::default(),
            library: Library::default(),
            storage: Storage::default(),
            owned: Vec::new(),
            playtimes: HashMap::new(),
            progress: HashMap::new(),
            achievements: HashMap::new(),
            news: Vec::new(),
            news_requested: HashSet::new(),
            compatibility: HashMap::new(),
            running: BTreeSet::new(),
            listings: HashMap::new(),
            library_revision: 0,
            downloads: Vec::new(),
            speeds: HashMap::new(),
            friends: Vec::new(),
            conversations: HashMap::new(),
            open_chat: None,
            history_loaded: HashSet::new(),
            unsent: HashMap::new(),
            typing: HashMap::new(),
            storefront: None,
            search: None,
            categories: Vec::new(),
            browse: None,
            wishlist: None,
            store_pages: HashMap::new(),
            open_app: None,
            go_to: None,
            web: None,
            answers: HashMap::new(),
            hub: None,
            installers: HashMap::new(),
            dialog: None,
            notices: VecDeque::new(),
            outbox: Vec::new(),
        }
    }

    /// Queues a command for the backend.
    pub fn send(&mut self, command: Command) {
        self.outbox.push(command);
    }

    pub fn take_commands(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.outbox)
    }

    /// Opens one of Steam's pages: inside the window, or in the user's browser if something can
    /// be bought there.
    pub fn open_web(&mut self, page: WebPage) {
        if page.is_payment() || !WebPanel::SUPPORTED {
            self.send(Command::OpenWeb(page));
        } else {
            self.send(Command::PrepareWeb(page));
        }
    }

    /// The answer to a question about the community. It is asked if that has not happened yet.
    pub fn ask(&mut self, query: &Query) -> Remote<Rc<Answer>> {
        if let Some(answer) = self.answers.get(query) {
            return answer.clone();
        }
        if query.is_public() || self.connection == ConnectionState::Online {
            if self.answers.len() >= MAX_ANSWERS {
                self.answers
                    .retain(|_, answer| matches!(answer, Remote::Loading));
            }
            self.answers.insert(query.clone(), Remote::Loading);
            self.send(Command::Community(query.clone()));
        }
        Remote::Loading
    }

    /// Asks again. What is known stays visible until the new answer is there.
    pub fn ask_again(&mut self, query: &Query) {
        if query.is_public() || self.connection == ConnectionState::Online {
            self.send(Command::Community(query.clone()));
        }
    }

    /// Copies the collections of the official client as soon as they are known.
    pub fn import_collections(&mut self) {
        self.answers.remove(&Query::Collections);
        self.ask(&Query::Collections);
        self.notice("Looking for your collections at Steam");
    }

    fn add_collections(&mut self, found: &[rustysteam_community::cloud::Collection]) {
        for collection in found {
            let own = &mut self.settings.collections;
            match own.iter_mut().find(|known| known.name == collection.name) {
                Some(known) => known.apps.extend(&collection.apps),
                None => own.push(Collection {
                    name: collection.name.clone(),
                    apps: collection.apps.iter().copied().collect(),
                }),
            }
        }
        self.settings_changed = true;
        self.library_revision += 1;
        self.notice(match found.len() {
            0 => "Steam knows no collections of yours".to_owned(),
            count => format!("{count} collections copied from Steam"),
        });
    }

    pub fn act(&mut self, action: Action) {
        self.send(Command::CommunityAction(action));
    }

    /// Fetches the names of games that the account does not own.
    pub fn look_up_names(&mut self, mut apps: Vec<u32>) {
        apps.retain(|id| self.owned_app(*id).is_none() && !self.listings.contains_key(id));
        apps.sort_unstable();
        apps.dedup();
        if !apps.is_empty() {
            self.send(Command::LoadListings(apps));
        }
    }

    /// Shows what the community has about a game.
    pub fn show_hub(&mut self, app_id: u32, section: HubSection) {
        self.hub = Some((app_id, section));
        self.go_to = Some(Tab::Community);
    }

    pub fn unread_notifications(&self) -> usize {
        match self.answers.get(&Query::Notifications) {
            Some(Remote::Ready(answer)) => match answer.as_ref() {
                Answer::Notifications(found) => found.unread as usize,
                _ => 0,
            },
            _ => 0,
        }
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        if self.notices.iter().any(|(shown, _)| *shown == text) {
            return;
        }
        if self.notices.len() == MAX_NOTICES {
            self.notices.pop_front();
        }
        self.notices.push_back((text, None));
    }

    pub fn is_signed_in(&self) -> bool {
        matches!(self.login, LoginStep::SignedIn { .. })
    }

    pub fn unread_messages(&self) -> usize {
        self.conversations.values().map(|chat| chat.unread).sum()
    }

    pub fn owned_app(&self, app_id: u32) -> Option<&AppMetadata> {
        self.owned.iter().find(|app| app.id == app_id)
    }

    pub fn name_of(&self, app_id: u32) -> String {
        let owned = self.owned_app(app_id).map(|app| app.name.clone());
        owned
            .or_else(|| Some(self.storage.games.get(&app_id)?.game.name.clone()))
            .or_else(|| Some(self.library.app(app_id)?.manifest.name.clone()))
            .or_else(|| Some(self.listings.get(&app_id)?.item.name.clone()))
            .or_else(|| match self.store_pages.get(&app_id)? {
                Remote::Ready(page) => Some(page.name.clone()),
                _ => None,
            })
            .unwrap_or_else(|| format!("App {app_id}"))
    }

    /// Where a game is installed. RustySteam's own copy comes first.
    pub fn installed(&self, app_id: u32) -> Option<Installed> {
        if let Some(local) = self.storage.installed(app_id) {
            return Some(Installed {
                path: local.path.clone(),
                size: local.game.size,
                managed: true,
            });
        }
        let app = self.library.app(app_id)?;
        app.manifest.is_installed().then(|| Installed {
            path: app.install_path.clone(),
            size: app.manifest.size_on_disk,
            managed: false,
        })
    }

    /// Whether an installation was interrupted.
    pub fn is_incomplete(&self, app_id: u32) -> bool {
        let local = self.storage.games.get(&app_id);
        local.is_some_and(|local| local.game.state == GameState::Incomplete)
    }

    pub fn has_update(&self, app_id: u32) -> bool {
        let installed = self.storage.installed(app_id);
        let Some((local, app)) = installed.zip(self.owned_app(app_id)) else {
            return false;
        };
        let branch = self.settings.branches.get(&app_id);
        let current = match branch {
            Some(name) => {
                let found = app.branches.iter().find(|branch| branch.name == *name);
                found.map(|branch| branch.build_id)
            }
            None => app.build_id,
        };
        local.game.branch.as_ref() != branch
            || current.is_some_and(|build| build != local.game.build_id)
    }

    pub fn active_download(&self, app_id: u32) -> Option<&DownloadUpdate> {
        self.downloads
            .iter()
            .find(|item| item.app_id == app_id && item.status.is_active())
    }

    /// What the game needs. `None` if that is not known before it is installed.
    pub fn needs(&self, app_id: u32) -> Option<Compatibility> {
        if let Some(found) = self.compatibility.get(&app_id) {
            return Some(found.clone());
        }
        let vac = self.owned_app(app_id).is_some_and(|app| app.uses_vac);
        vac.then(|| Compatibility::AntiCheat("Valve Anti-Cheat".to_owned()))
    }

    /// The program to start: the user's choice, else the publisher's.
    pub fn launch_option(&self, app_id: u32) -> Option<LaunchOption> {
        if let Some(program) = self.settings.programs.get(&app_id) {
            return Some(LaunchOption {
                executable: program.clone(),
                arguments: String::new(),
                working_dir: String::new(),
                description: String::new(),
            });
        }
        let managed = self.storage.games.get(&app_id);
        managed
            .and_then(|local| local.game.launch.first())
            .or_else(|| self.owned_app(app_id)?.launch.first())
            .cloned()
    }

    /// Starts a game, or explains why that is not possible.
    pub fn play(&mut self, app_id: u32) {
        let Some(installed) = self.installed(app_id) else {
            return;
        };
        match self.needs(app_id) {
            Some(Compatibility::Steam(_) | Compatibility::AntiCheat(_)) if !installed.managed => {
                self.send(Command::PlayInSteam(app_id));
            }
            Some(Compatibility::AntiCheat(_)) => self.dialog = Some(Dialog::NeedsSteam { app_id }),
            // With Steamworks, the backend makes sure that the official client is running.
            Some(Compatibility::Steam(_) | Compatibility::Direct) | None => self.start(app_id),
        }
    }

    /// Starts a game's own program.
    fn start(&mut self, app_id: u32) {
        let Some(installed) = self.installed(app_id) else {
            return;
        };
        let Some(option) = self.launch_option(app_id) else {
            self.notice("The publisher does not say which program to start. Choose it here.");
            self.edit_launch_options(app_id);
            return;
        };
        let managed = self.storage.games.get(&app_id);
        let uses_vac = managed.is_some_and(|local| local.game.uses_vac)
            || self.owned_app(app_id).is_some_and(|app| app.uses_vac);
        let arguments = self.settings.launch_options.get(&app_id);
        self.send(Command::Play {
            app_id,
            folder: installed.path,
            option,
            arguments: arguments.cloned().unwrap_or_default(),
            uses_vac,
        });
    }

    pub fn edit_launch_options(&mut self, app_id: u32) {
        let program = self.settings.programs.get(&app_id).cloned();
        let arguments = self.settings.launch_options.get(&app_id).cloned();
        self.dialog = Some(Dialog::LaunchOptions {
            app_id,
            program: program.unwrap_or_default(),
            arguments: arguments.unwrap_or_default(),
        });
    }

    pub fn ask_where_to_install(&mut self, app_id: u32) {
        let preferred = self.settings.default_library.as_deref();
        let library = self.storage.library_for(app_id, preferred);
        let library = library.map(|library| library.root.clone());
        self.dialog = Some(Dialog::Install { app_id, library });
    }

    /// Installs, continues, updates or repairs a game.
    pub fn download(&mut self, app_id: u32, library: Option<PathBuf>) {
        let preferred = library.or_else(|| self.settings.default_library.clone());
        let library = self.storage.library_for(app_id, preferred.as_deref());
        let Some(library) = library.map(|library| library.root.clone()) else {
            self.notice("There is no library folder. Add one in the settings.");
            return;
        };
        self.send(Command::Download {
            app_id,
            name: self.name_of(app_id),
            library,
            language: self.settings.language.clone(),
            branch: self.settings.branches.get(&app_id).cloned(),
            without_dlc: self
                .settings
                .without_dlc
                .get(&app_id)
                .cloned()
                .unwrap_or_default(),
            with_components: self.settings.with_components,
        });
        self.go_to = Some(Tab::Downloads);
    }

    pub fn load_storefront(&mut self) {
        self.storefront = Some(Remote::Loading);
        self.send(Command::LoadStorefront);
    }

    pub fn browse(&mut self, query: Browse) {
        if query == Browse::default() {
            self.browse = None;
        } else if self
            .browse
            .as_ref()
            .is_none_or(|(shown, _)| *shown != query)
        {
            self.browse = Some((query, Remote::Loading));
            self.send(Command::Browse(query));
        }
    }

    pub fn refresh_licenses(&mut self) {
        self.send(Command::ScanLibrary);
        self.send(Command::RefreshOwned);
        self.notice("Looking for new games on your account");
    }

    /// Opens the page of an app and fetches what the store knows about it.
    pub fn show_app(&mut self, app_id: u32) {
        self.open_app = Some(app_id);
        if !matches!(
            self.store_pages.get(&app_id),
            Some(Remote::Loading | Remote::Ready(_))
        ) {
            self.store_pages.insert(app_id, Remote::Loading);
            self.send(Command::LoadStorePage(app_id));
        }
        self.request_news(vec![app_id]);
        if self.progress.contains_key(&app_id) && !self.achievements.contains_key(&app_id) {
            self.send(Command::LoadAchievements(app_id));
        }
    }

    fn request_news(&mut self, mut apps: Vec<u32>) {
        apps.retain(|app| self.news_requested.insert(*app));
        if !apps.is_empty() {
            self.send(Command::LoadNews(apps));
        }
    }

    pub fn apply(&mut self, event: Event, now: f64) {
        match event {
            Event::Ready { remembers_login } => {
                self.remembers_login = remembers_login;
                if matches!(self.login, LoginStep::Starting) {
                    self.login = LoginStep::SignedOut;
                }
            }
            Event::Auth(event) => self.apply_auth(event, now),
            Event::LoginFailed(error) => {
                self.login = LoginStep::SignedOut;
                self.login_error = Some(error);
            }
            Event::SignedIn { account } => {
                self.login = LoginStep::SignedIn { account };
                self.login_error = None;
                self.guest = false;
            }
            Event::SignedOut => self.forget_account(),
            Event::Connection(connection) => {
                self.connection = connection;
                if connection == ConnectionState::Online {
                    self.ask(&Query::Notifications);
                } else {
                    // Messages may be missed until the next session.
                    self.history_loaded.clear();
                }
            }
            Event::Library(library) => {
                let apps = library.apps.iter().map(|app| app.manifest.app_id);
                let unknown: Vec<_> = apps
                    .filter(|id| self.owned_app(*id).is_none() && !self.listings.contains_key(id))
                    .collect();
                if !unknown.is_empty() {
                    // Newer games keep their artwork in places only the store knows.
                    self.send(Command::LoadListings(unknown));
                }
                self.library = library;
                self.library_revision += 1;
            }
            Event::Storage(storage) => {
                self.storage = storage;
                self.library_revision += 1;
            }
            Event::Compatibility(found) => {
                self.compatibility = found;
                self.library_revision += 1;
            }
            Event::SteamNotReady { app_id } => {
                self.dialog = Some(Dialog::NeedsSteam { app_id });
            }
            Event::Running(running) => self.running = running,
            Event::Queue(order) => self.sort_downloads(&order),
            Event::RemovalPlan(plan) => {
                self.dialog = Some(Dialog::Uninstall {
                    plan,
                    include_extra: false,
                });
            }
            Event::Uninstalled { app_id, removed } => {
                let name = self.name_of(app_id);
                self.downloads.retain(|item| item.app_id != app_id);
                self.notice(match removed.kept {
                    0 => format!("{name} was uninstalled"),
                    kept => format!("{name} was uninstalled. {kept} files added later were kept"),
                });
            }
            Event::Owned(owned) => {
                self.owned = owned;
                self.library_revision += 1;
            }
            Event::Playtimes(playtimes) => {
                let mut recent: Vec<_> = playtimes
                    .iter()
                    .filter(|(_, played)| played.last_played > 0)
                    .map(|(id, played)| (std::cmp::Reverse(played.last_played), *id))
                    .collect();
                recent.sort_unstable();
                self.request_news(recent.iter().take(NEWS_APPS).map(|(_, id)| *id).collect());
                self.playtimes = playtimes;
                self.library_revision += 1;
            }
            Event::Progress(progress) => self.progress = progress,
            Event::Achievements {
                app_id,
                achievements,
            } => {
                self.achievements.insert(app_id, achievements);
            }
            Event::News(news) => {
                self.news.extend(news);
                self.news
                    .sort_by(|a, b| b.time.cmp(&a.time).then_with(|| a.url.cmp(&b.url)));
                self.news.dedup_by(|a, b| a.url == b.url);
                self.news.truncate(MAX_NEWS);
            }
            Event::Listings(listings) => {
                self.listings.extend(
                    listings
                        .into_iter()
                        .map(|listing| (listing.item.id, listing)),
                );
                self.library_revision += 1;
            }
            Event::Account(account) => {
                if self.account.country != account.country {
                    // Prices are in another currency now.
                    self.store_pages.clear();
                    self.browse = None;
                    if self.storefront.is_some() {
                        self.load_storefront();
                    }
                }
                self.account = account;
            }
            Event::Friends(event) => self.apply_friends(event, now),
            Event::Download(update) => self.apply_download(update),
            Event::Storefront(result) => self.storefront = Some(result.into()),
            Event::Categories(categories) => self.categories = categories,
            Event::BrowseResults { query, result } => {
                if let Some((shown, results)) = &mut self.browse
                    && *shown == query
                {
                    *results = result.into();
                }
            }
            Event::Wishlist(result) => self.wishlist = Some(result.into()),
            Event::SearchResults { term, result } => {
                // Answers can arrive out of order while the user is typing.
                if let Some((current, results)) = &mut self.search
                    && *current == term
                {
                    *results = result.into();
                }
            }
            Event::StorePage { app_id, result } => {
                self.store_pages.insert(app_id, result.into());
            }
            Event::Notice(text) => self.notice(text),
            Event::Community { query, result } => {
                if let Ok(Answer::Notifications(found)) = &result {
                    let apps = found.list.iter().filter_map(|entry| entry.app_id);
                    self.look_up_names(apps.collect());
                }
                match &result {
                    Ok(Answer::Collections(found)) => self.add_collections(found),
                    Err(error) if query == Query::Collections => self.notice(error.clone()),
                    _ => {}
                }
                self.answers.insert(query, result.map(Rc::new).into());
            }
            Event::Web { url, login } => self.web = Some(WebRequest { url, login }),
            Event::Installers { app_id, installers } => {
                if installers.is_empty() && matches!(self.dialog, Some(Dialog::Components { .. })) {
                    self.dialog = None;
                    self.notice("This game brings no additional components");
                }
                self.installers.insert(app_id, installers);
            }
        }
    }

    fn forget_account(&mut self) {
        self.login = LoginStep::SignedOut;
        self.connection = ConnectionState::Offline;
        self.account = AccountInfo::default();
        self.owned.clear();
        self.playtimes.clear();
        self.progress.clear();
        self.achievements.clear();
        self.news.clear();
        self.news_requested.clear();
        self.wishlist = None;
        self.answers.clear();
        self.web = None;
        self.open_app = None;
        self.library_revision += 1;
        self.friends.clear();
        self.conversations.clear();
        self.history_loaded.clear();
        self.unsent.clear();
        self.open_chat = None;
    }

    fn apply_auth(&mut self, event: AuthEvent, now: f64) {
        self.login = match event {
            AuthEvent::QrChallenge(url) => LoginStep::Qr {
                url,
                scanned: false,
                since: now,
            },
            AuthEvent::GuardRequired(prompt) => LoginStep::Guard {
                prompt,
                rejected: false,
            },
            AuthEvent::QrScanned => {
                if let LoginStep::Qr { scanned, .. } = &mut self.login {
                    *scanned = true;
                }
                return;
            }
            AuthEvent::GuardRejected => {
                if let LoginStep::Guard { rejected, .. } = &mut self.login {
                    *rejected = true;
                }
                return;
            }
        };
    }

    fn apply_friends(&mut self, event: FriendsEvent, now: f64) {
        match event {
            FriendsEvent::Roster(friends) => self.friends = friends,
            FriendsEvent::Message(message) => {
                let friend = message.friend;
                let incoming = !message.outgoing;
                self.typing.remove(&friend);
                let chat = self.conversations.entry(friend).or_default();
                if chat.insert(message) && incoming && self.open_chat != Some(friend) {
                    chat.unread += 1;
                }
            }
            FriendsEvent::History(messages) => {
                for message in messages {
                    self.conversations
                        .entry(message.friend)
                        .or_default()
                        .insert(message);
                }
            }
            FriendsEvent::Typing { friend } => {
                self.typing.insert(friend, now);
            }
            FriendsEvent::SendFailed {
                friend,
                text,
                reason,
            } => {
                self.unsent.insert(friend, text);
                self.notice(format!("Message not sent: {reason}"));
            }
        }
    }

    fn apply_download(&mut self, update: DownloadUpdate) {
        let app_id = update.app_id;
        let samples = self.speeds.entry(app_id).or_default();
        if samples.len() == MAX_SAMPLES {
            samples.pop_front();
        }
        samples.push_back((update.progress.speed, update.progress.disk_speed));
        if matches!(update.status, DownloadStatus::Finished { .. }) {
            self.speeds.remove(&app_id);
            self.settings.remember_download(HistoryEntry {
                app_id,
                name: update.name.clone(),
                size: update.progress.bytes_total,
                finished_at: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            });
            self.settings_changed = true;
        }
        let known = self
            .downloads
            .iter_mut()
            .find(|download| download.app_id == app_id);
        match known {
            Some(download) => *download = update,
            None => self.downloads.push(update),
        }
    }

    /// Active downloads in the order in which they run, then the others.
    fn sort_downloads(&mut self, order: &[u32]) {
        self.downloads.sort_by_key(|item| {
            let place = order.iter().position(|app_id| *app_id == item.app_id);
            place.unwrap_or(usize::MAX)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustysteam_app::storage::{LibraryInfo, LocalGame};
    use rustysteam_cdn::Progress;
    use rustysteam_friends::ChatMessage;
    use rustysteam_library::{AppInfo, ManagedGame};

    fn state() -> State {
        State::new(Settings::default(), LogBuffer::default())
    }

    fn message(friend: u64, outgoing: bool, timestamp: u32) -> Event {
        Event::Friends(FriendsEvent::Message(ChatMessage {
            friend,
            outgoing,
            text: "hi".into(),
            timestamp,
            ordinal: 0,
        }))
    }

    fn download(app_id: u32, status: DownloadStatus) -> Event {
        Event::Download(DownloadUpdate {
            app_id,
            name: "App".into(),
            build_id: None,
            depot_id: None,
            status,
            progress: Progress::default(),
        })
    }

    /// A state with game 7 owned in build 2 and installed in build 1.
    fn with_game(launch: &str) -> State {
        let mut state = state();
        let text = br#""appinfo" { "common" { "name" "Game" "type" "Game" }
            "depots" { "branches" { "public" { "buildid" "2" } } } }"#;
        let info = AppInfo::from_buffer(7, 0, text).unwrap();
        state.apply(Event::Owned(vec![AppMetadata::from_app_info(&info)]), 0.0);
        let launch = (!launch.is_empty()).then(|| LaunchOption {
            executable: launch.into(),
            arguments: String::new(),
            working_dir: String::new(),
            description: String::new(),
        });
        let game = ManagedGame {
            name: "Game".into(),
            install_dir: "Game".into(),
            state: GameState::Installed,
            build_id: 1,
            size: 5,
            depots: Vec::new(),
            language: String::new(),
            installed_at: 0,
            last_played: 0,
            seconds_played: 0,
            launch: launch.into_iter().collect(),
            uses_vac: false,
            branch: None,
            shared_depots: Default::default(),
            without_dlc: Default::default(),
        };
        let mut storage = Storage::default();
        storage.libraries.push(LibraryInfo {
            root: "lib".into(),
            free: 1,
        });
        let (path, library) = ("lib/games/Game".into(), "lib".into());
        storage.games.insert(
            7,
            LocalGame {
                game,
                path,
                library,
            },
        );
        state.apply(Event::Storage(storage), 0.0);
        state
    }

    #[test]
    fn only_unseen_incoming_messages_are_unread() {
        let mut state = state();
        state.apply(message(1, false, 1), 0.0);
        state.apply(message(1, false, 1), 0.0);
        state.apply(message(1, true, 2), 0.0);
        assert_eq!(state.unread_messages(), 1);
        state.open_chat = Some(2);
        state.apply(message(2, false, 3), 0.0);
        assert_eq!(state.unread_messages(), 1);
    }

    #[test]
    fn signing_out_clears_personal_data() {
        let mut state = state();
        let account = "a".into();
        state.apply(Event::SignedIn { account }, 0.0);
        state.apply(message(1, false, 1), 0.0);
        state.apply(Event::SignedOut, 0.0);
        assert!(!state.is_signed_in());
        assert!(state.conversations.is_empty());
    }

    #[test]
    fn games_start_directly_only_if_they_can() {
        let mut state = with_game("game.exe");
        assert!(state.has_update(7));
        state.play(7);
        assert!(matches!(state.take_commands()[..], [Command::Play { .. }]));
        let needs = |needs| Event::Compatibility(HashMap::from([(7, needs)]));
        let steamworks = Compatibility::Steam("steam_api64.dll".into());
        state.apply(needs(steamworks), 0.0);
        state.play(7);
        assert!(matches!(state.take_commands()[..], [Command::Play { .. }]));
        assert!(state.dialog.is_none());
        state.apply(Event::SteamNotReady { app_id: 7 }, 0.0);
        assert!(matches!(
            state.dialog.take(),
            Some(Dialog::NeedsSteam { .. })
        ));
        state.apply(needs(Compatibility::AntiCheat("X".into())), 0.0);
        state.play(7);
        assert!(state.take_commands().is_empty());
        assert!(matches!(state.dialog, Some(Dialog::NeedsSteam { .. })));

        let mut state = with_game("");
        state.play(7);
        assert!(state.take_commands().is_empty(), "no program is known");
        assert!(matches!(state.dialog, Some(Dialog::LaunchOptions { .. })));
        state.settings.programs.insert(7, "own.exe".into());
        assert_eq!(state.launch_option(7).unwrap().executable, "own.exe");
    }

    #[test]
    fn downloads_are_sorted_and_remembered() {
        let mut state = state();
        for app_id in [1, 2, 3] {
            state.apply(download(app_id, DownloadStatus::Waiting), 0.0);
        }
        state.apply(Event::Queue(vec![1, 3, 2]), 0.0);
        let order: Vec<_> = state.downloads.iter().map(|item| item.app_id).collect();
        assert_eq!(order, [1, 3, 2]);
        let path = "x".into();
        state.apply(download(1, DownloadStatus::Finished { path }), 0.0);
        assert_eq!(state.settings.history[0].app_id, 1);
        assert!(state.settings_changed);
        let removed = Default::default();
        state.apply(Event::Uninstalled { app_id: 1, removed }, 0.0);
        assert_eq!(state.downloads.len(), 2);
    }

    #[test]
    fn community_answers_are_asked_for_once() {
        let mut state = state();
        assert!(matches!(state.ask(&Query::Profile), Remote::Loading));
        assert!(state.take_commands().is_empty(), "not connected");
        state.apply(Event::Connection(ConnectionState::Online), 0.0);
        state.take_commands();
        state.ask(&Query::Profile);
        state.ask(&Query::Profile);
        assert_eq!(state.take_commands().len(), 1);
        let result = Ok(Answer::Points(5));
        let query = Query::Profile;
        state.apply(Event::Community { query, result }, 0.0);
        assert!(matches!(state.ask(&Query::Profile), Remote::Ready(_)));
        state.apply(Event::SignedOut, 0.0);
        assert!(state.answers.is_empty(), "personal answers are forgotten");
    }

    #[test]
    fn collections_from_steam_are_merged() {
        let mut state = state();
        state.settings.collections = vec![Collection {
            name: "Co-op".into(),
            apps: [1].into(),
        }];
        let found = |name: &str| rustysteam_community::cloud::Collection {
            name: name.into(),
            apps: vec![2],
        };
        let result = Ok(Answer::Collections(vec![found("Co-op"), found("New")]));
        let query = Query::Collections;
        state.apply(Event::Community { query, result }, 0.0);
        let sizes = state.settings.collections.iter();
        let sizes: Vec<_> = sizes.map(|collection| collection.apps.len()).collect();
        assert_eq!(sizes, [2, 1]);
        assert!(state.settings_changed);
    }

    #[test]
    fn payments_always_leave_the_window() {
        let mut state = state();
        for page in [WebPage::Cart, WebPage::Wallet, WebPage::App(1)] {
            state.open_web(page);
        }
        let commands = state.take_commands();
        assert!(
            commands
                .iter()
                .all(|command| matches!(command, Command::OpenWeb(_)))
        );
    }

    #[test]
    fn late_search_results_are_dropped() {
        let mut state = state();
        state.search = Some(("portal".into(), Remote::Loading));
        let results = |term: &str| Event::SearchResults {
            term: term.into(),
            result: Ok(Vec::new()),
        };
        state.apply(results("port"), 0.0);
        assert!(matches!(state.search, Some((_, Remote::Loading))));
        state.apply(results("portal"), 0.0);
        assert!(matches!(state.search, Some((_, Remote::Ready(_)))));
    }

    #[test]
    fn failed_store_pages_are_requested_again() {
        let mut state = state();
        let pages = |state: &mut State| {
            let commands = state.take_commands().into_iter();
            commands
                .filter(|command| matches!(command, Command::LoadStorePage(1)))
                .count()
        };
        state.show_app(1);
        state.show_app(1);
        assert_eq!(pages(&mut state), 1);
        let result = Err("no".into());
        state.apply(Event::StorePage { app_id: 1, result }, 0.0);
        state.show_app(1);
        assert_eq!(pages(&mut state), 1);
    }

    #[test]
    fn login_steps_follow_events() {
        let mut state = state();
        let remembers_login = true;
        state.apply(Event::Ready { remembers_login }, 0.0);
        assert!(matches!(state.login, LoginStep::SignedOut));
        state.apply(Event::Auth(AuthEvent::QrChallenge("u".into())), 0.0);
        state.apply(Event::Auth(AuthEvent::QrScanned), 0.0);
        assert!(matches!(state.login, LoginStep::Qr { scanned: true, .. }));
        state.apply(Event::LoginFailed("no".into()), 0.0);
        assert!(matches!(state.login, LoginStep::SignedOut));
        assert_eq!(state.login_error.as_deref(), Some("no"));
    }
}
