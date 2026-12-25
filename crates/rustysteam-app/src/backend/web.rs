//! Steam's own web pages for everything RustySteam does not do itself. Those for payments open in
//! the user's browser, without any login data; the others can be shown inside the window.

use rustysteam_community::{forum, market};

/// Pages that can be opened. Addresses are built here, never taken from outside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebPage {
    /// Store page of an app, where it can be bought.
    App(u32),
    Hub(u32),
    Guides(u32),
    Discussions(u32),
    Workshop(u32),
    /// An announcement, by the address that came with it.
    News(String),
    Cart,
    Points,
    Wallet,
    Market,
    Notifications,
    Profile,
    /// The profile of somebody else.
    Person(u64),
    Inventory,
    Badges,
    Community,
    WorkshopHome,
    MarketItem {
        app_id: u32,
        hash_name: String,
    },
    /// An item of the Points Shop.
    Reward {
        app_id: u32,
        id: u32,
    },
    /// A published file.
    File(u64),
    /// A topic in the discussions, by its path.
    Topic(String),
    TradeOffers,
    /// Group chat with voice.
    Chat,
    Family,
    Cloud,
    Screenshots,
    /// Where logins can be revoked.
    Devices,
}

impl WebPage {
    /// A page that needs nothing but its name.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "profile" => Self::Profile,
            "badges" => Self::Badges,
            "inventory" => Self::Inventory,
            "trades" => Self::TradeOffers,
            "market" => Self::Market,
            "points" => Self::Points,
            "notifications" => Self::Notifications,
            "chat" => Self::Chat,
            "family" => Self::Family,
            "cloud" => Self::Cloud,
            "community" => Self::Community,
            _ => return None,
        })
    }

    /// Whether money can be spent there. These always open in the user's own browser.
    pub fn is_payment(&self) -> bool {
        matches!(self, Self::App(_) | Self::Cart | Self::Wallet)
    }

    /// `None` for pages of the account when nobody is signed in, and for foreign addresses.
    pub fn url(&self, steam_id: Option<u64>) -> Option<String> {
        const STORE: &str = "https://store.steampowered.com";
        const COMMUNITY: &str = "https://steamcommunity.com";
        let own = |path: &str| Some(format!("{COMMUNITY}/profiles/{}/{path}", steam_id?));
        Some(match self {
            Self::App(id) => format!("{STORE}/app/{id}/"),
            Self::Hub(id) => format!("{COMMUNITY}/app/{id}"),
            Self::Guides(id) => format!("{COMMUNITY}/app/{id}/guides/"),
            Self::Discussions(id) => format!("{COMMUNITY}/app/{id}/discussions/"),
            Self::Workshop(id) => format!("{COMMUNITY}/app/{id}/workshop/"),
            Self::News(url) => {
                if !url.starts_with("https://store.steampowered.com/news/") {
                    return None;
                }
                url.clone()
            }
            Self::Cart => format!("{STORE}/cart/"),
            Self::Points => format!("{STORE}/points/shop/"),
            Self::Wallet => format!("{STORE}/account/"),
            Self::Market => format!("{COMMUNITY}/market/"),
            Self::MarketItem { app_id, hash_name } => {
                format!("{COMMUNITY}/market/{}", market::path(*app_id, hash_name))
            }
            Self::Reward { app_id, id } => format!("{STORE}/points/shop/app/{app_id}/reward/{id}"),
            Self::File(id) => format!("{COMMUNITY}/sharedfiles/filedetails/?id={id}"),
            Self::Topic(path) => {
                if !forum::is_topic_path(path) {
                    return None;
                }
                format!("{COMMUNITY}{path}")
            }
            Self::Chat => format!("{COMMUNITY}/chat/"),
            Self::Family => format!("{STORE}/account/familymanagement"),
            Self::Cloud => format!("{STORE}/account/remotestorage"),
            Self::Person(id) => format!("{COMMUNITY}/profiles/{id}/"),
            Self::TradeOffers => return own("tradeoffers/"),
            Self::Screenshots => return own("screenshots/"),
            Self::Community => format!("{COMMUNITY}/"),
            Self::WorkshopHome => format!("{COMMUNITY}/workshop/"),
            Self::Devices => format!("{STORE}/account/authorizeddevices"),
            Self::Notifications => return own("notifications/"),
            Self::Profile => return own(""),
            Self::Inventory => return own("inventory/"),
            Self::Badges => return own("badges/"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_stay_on_steam() {
        let url = |page: WebPage| page.url(Some(7));
        assert_eq!(
            url(WebPage::App(620)).as_deref(),
            Some("https://store.steampowered.com/app/620/")
        );
        assert_eq!(
            url(WebPage::Inventory).as_deref(),
            Some("https://steamcommunity.com/profiles/7/inventory/")
        );
        assert_eq!(WebPage::Inventory.url(None), None);
        for address in [
            "https://evil.example/",
            "https://store.steampowered.com.evil.example/news/",
        ] {
            assert_eq!(url(WebPage::News(address.into())), None);
        }
    }
}
