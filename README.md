<h1 align="center">RustySteam</h1>

<p align="center">
  An unofficial, standalone desktop client for Steam, written in Rust with <a href="https://github.com/emilk/egui">egui</a>.<br>
  Your library, store browsing, downloads and chat, without the official client running.
</p>

> **Unofficial.** RustySteam is not affiliated with or endorsed by Valve Corporation. Steam and the
> Steam logo are trademarks of Valve Corporation. Valve does not support third-party clients and may
> restrict accounts that use them. Read the [Steam Subscriber Agreement][ssa] and decide for
> yourself; an account you do not depend on is the safer choice for trying this out.

## Why

- **Light.** One native window drawn by egui, without a Chromium or Node.js of its own. Between 100 and
  130 MB of memory in our measurements on Windows, more while one of Steam's own pages is open.
- **Standalone.** Login, library, downloads and chat talk to Steam directly. Games are installed into
  Steam's library folders, where Steam finds them too, or into a library of RustySteam's own.
- **Careful with your account.** Logins are kept only in the credential store of your system.
  Payments happen on Steam's website, in your own browser.
- **Honest about limits.** Games that need Steam or an anti-cheat service are labelled as such, and
  nothing is bypassed.

## Features

| | v0.1.0 |
| --- | --- |
| **Sign in** | QR code, or password with Steam Guard (app and e-mail). Optional "Remember me" |
| **Library** | Owned and installed games, search, filters, favorites, hidden games, notes, playtime, news |
| **Any game** | Programs from outside Steam in the same library, by button or by dragging them into the window |
| **Achievements** | All of a game's achievements, with the date you unlocked them and how rare they are |
| **Install** | Install, update, verify, continue and uninstall in one or more library folders |
| **Play** | Direct launch of games that do not need Steam, with launch options, playtime and desktop shortcuts (Windows) |
| **Store** | Featured, offers, categories, search, reviews, requirements, DLC, similar games, prices for your country |
| **Wishlist** | See and change it, and add free games to your account |
| **Downloads** | Queue, pause and resume, bandwidth limit, retries, automatic updates if you want them, SHA-1 of every file |
| **Friends** | Presence, one-to-one chat with history, profiles, friend requests by code or address |
| **Steam detection** | Optional: also lists games the official client has installed (read-only) |
| **Community** | Profile, notifications, inventory, trade offers, market search and prices, Points Shop |
| **Game hubs** | Workshop with subscriptions, guides, discussions, screenshots and artwork |
| **Groups** | Group chats: read and write |
| **Versions** | Public betas, choosing DLC, installers of shared components such as Visual C++ |
| **More** | Collections (also imported from Steam), Steam Family, cloud saves to copy, own screenshots |
| **Controls** | Ctrl+K finds any game, friend or page. Back and forward, right-click menus, F1 lists the shortcuts |
| **Looks** | Animations that can be turned off, six colours, five sizes |

## Screenshots

Taken with `--demo`, which shows sample data instead of an account. Game artwork belongs to its owners.

![Library](docs/library.jpg)

| | |
|---|---|
| ![Page of a game](docs/game.jpg) | ![Store](docs/store.jpg) |
| ![Downloads](docs/downloads.jpg) | ![Profile](docs/community.jpg) |


## Steam's own pages

Some things can only be done on Steam's website: editing your profile, selling on the market, answering
trade offers, spending points, posting, managing your family, or voice chat. Buttons for these open
Steam's page **inside the same window**. It is drawn by the browser component of your system (WebView2 on
Windows, WebKit on macOS), only exists while it is open, and frees its memory when you close it. On Linux
these pages open in your browser.

**Buying is different.** Checkout, cart and wallet always open in your own browser, so RustySteam never
handles payment details.

## Roadmap

- [x] Native screens for profile, inventory, market, points, notifications, hubs, guides, discussions and
      Workshop
- [x] Group chat, Steam Family, collections, cloud saves (reading), game betas, DLC choice, shared
      components
- [ ] Synchronizing cloud saves in both directions
- [ ] Betas that need a password
- [ ] Changes to the registry from install scripts
- [ ] Languages other than English

**Only in the official client:** the in-game overlay, and playing games from a Steam Family. Workshop items
are downloaded by the official client after you subscribe.

## Build and run

You need [Rust](https://rustup.rs) 1.95 or newer and a C compiler.

```sh
cargo run --release
```

On Debian or Ubuntu, first install:

```sh
sudo apt-get install build-essential pkg-config libxkbcommon-dev libwayland-dev libgl1-mesa-dev
```

`rustysteam --demo` shows the interface with sample data and without an account. `--help` lists the
other options. Development takes place on Windows; Linux and macOS are compiled and tested by CI but
have seen little real use. The tray icon is available on Windows and macOS.

## Which games can be played?

| Label | Meaning |
| --- | --- |
| **Direct launch** | Nothing was found that needs Steam. RustySteam starts the game itself. |
| **Requires Steam** | The game contains Steamworks or Steam's DRM. RustySteam starts it while the official client is open and signed in. |
| **Requires Steam · *anti-cheat*** | VAC, Easy Anti-Cheat, BattlEye and the like. RustySteam does not start these. |

Many games on Steam use Steamworks. RustySteam tells such a game its app ID, like the official client
does, and the game's own unmodified Steamworks library connects to the running client, which checks
that you own the game. Without the client these games do not start, and RustySteam does not work around
that. The check looks at files and at what the publisher declares, and can be wrong in both directions.

## Libraries

In one of Steam's own library folders, games go to `steamapps/common`, like Steam's:

- RustySteam writes the `appmanifest` file by which Steam recognizes the game. Steam only reads it when
  it starts, so RustySteam closes Steam and starts it again after installing or removing a game there.
- That waits while a game or a download is running, and does not happen if Steam would ask you to sign in
  again. You can turn it off in the settings.
- RustySteam's own index is in `steamapps/rustysteam`. While Steam is updating a game, RustySteam leaves
  it alone.

Any other folder gets a library that is independent of Steam, named `RustySteamLibrary`:

```text
RustySteamLibrary/
  rustysteam_library.json   what is installed
  files/<app>.json          files and checksums of each game
  games/<folder>/           the games
```

- The index is replaced atomically, and a backup is kept.
- Uninstalling deletes only files that RustySteam has installed, after showing the exact folder and
  size. Saves, settings and mods in the folder are kept unless you tick a box.
- Before anything is deleted, the folder is resolved and must be a real folder directly below
  `games` or `common`. Links and `..` are refused.
- Verifying compares every file with its checksum and downloads only the damaged pieces again. If
  there is a newer build, it is installed at the same time.

## Security

- **Passwords** are encrypted with Steam's public key, sent once and never stored.
- **Refresh tokens** are stored only in the Windows Credential Manager, the macOS Keychain or the Linux
  Secret Service. Without one of these they stay in memory: there is no plaintext fallback.
- **Logs** contain no credentials: secret types do not print their content, and every line is scrubbed
  as well.
- **Payments:** RustySteam never sees them. It opens Steam's website without passing on any login.
- **Steam's pages in the window** are signed in with a short-lived token that comes over the connection to
  Steam. They keep nothing after they are closed and have no access to the application.
- **Downloads:** everything received is treated as untrusted. Sizes are limited, checksums are verified
  and paths cannot leave the game's folder.

See [SECURITY.md](SECURITY.md) for reporting a vulnerability.

## Legal boundaries

RustySteam contains no Valve code, SDK files, binaries or artwork, and accesses only what your own
account is entitled to. **Out of scope, and not accepted as contributions:** circumventing DRM,
emulating Steamworks, evading anti-cheat software, sharing or importing depot keys, and any other
access to content without a license.

## Architecture

| Crate | Purpose |
| --- | --- |
| `rustysteam-ui` | The egui window. Never waits for anything |
| `rustysteam-app` | The engine behind it: one actor on a tokio runtime, commands in, events out |
| `rustysteam-proto` | Connection to Steam, messages, KeyValues, redaction |
| `rustysteam-auth` | Login flows, tokens, credential store |
| `rustysteam-library` | Managed libraries, launching, metadata, reading the official client's files |
| `rustysteam-cdn` | Manifests, content servers, decryption, verification, resuming |
| `rustysteam-friends` | Presence, chat, reconnection |
| `rustysteam-community` | Profile, inventory, market, points, workshop, discussions, groups, cloud |
| `rustysteam-store` | Public store data and the picture cache |

Decryption, decompression, hashing and file access run on blocking worker threads, at most one
CPU-heavy job per core. The two sides exchange messages through bounded channels, and textures are
dropped when they have not been visible for a while.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Licensed under the [MIT License](LICENSE).

[ssa]: https://store.steampowered.com/subscriber_agreement/
