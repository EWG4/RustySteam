<h1 align="center">RustySteam</h1>

<p align="center">
  An unofficial, standalone desktop client for Steam, written in Rust with <a href="https://github.com/emilk/egui">egui</a>.<br>
  Your library, store browsing, downloads and chat, without the official client running.
</p>

<!-- Screenshot or GIF goes here. Take it with `rustysteam --demo`, which shows no personal data. -->

> **Unofficial.** RustySteam is not affiliated with or endorsed by Valve Corporation. Steam and the
> Steam logo are trademarks of Valve Corporation. Valve does not support third-party clients and may
> restrict accounts that use them. Read the [Steam Subscriber Agreement][ssa] and decide for
> yourself; an account you do not depend on is the safer choice for trying this out.

## Why

- **No browser inside.** One native window drawn by egui. No Chromium, no web view, no Node.js.
- **Standalone.** Login, library, downloads and chat talk to Steam directly. Games are installed into
  RustySteam's own library, and the official client never has to run or restart for that.
- **Careful with your account.** Logins are kept only in the credential store of your system.
  Payments happen on Steam's website, in your own browser.
- **Honest about limits.** Games that need Steam or an anti-cheat service are labelled as such, and
  nothing is bypassed.

## Features

| | v0.1.0 |
| --- | --- |
| **Sign in** | QR code, or password with Steam Guard (app and e-mail). Optional "Remember me" |
| **Library** | Owned and installed games, search, filters, favorites, sorting, playtime, achievements, news |
| **Install** | Install, update, verify, continue and uninstall in one or more library folders |
| **Play** | Direct launch of games that do not need Steam, with launch options and playtime |
| **Store** | Featured, offers, categories, search, wishlist, prices for your country |
| **Downloads** | Queue, pause and resume, bandwidth limit, retries, speed graph, SHA-1 of every file |
| **Friends** | Presence, one-to-one chat with history, automatic reconnection |
| **Steam detection** | Optional: also lists games the official client has installed (read-only) |

## Roadmap

**Native screens for the community.** In v0.1.0 these pages open in your default browser. The plan is to
bring all of them into RustySteam as native egui screens, without embedding a browser:

- [ ] Profile and badges
- [ ] Inventory and trading
- [ ] Community Market
- [ ] Points Shop
- [ ] Notifications
- [ ] Community hubs, guides and discussions
- [ ] Workshop

**Buying stays on Steam's website.** Checkout, cart and wallet will always open in your browser, so
RustySteam never handles payment details.

**Also planned or not covered yet:**

- [ ] Steam Cloud saves
- [ ] In-game overlay
- [ ] Voice and group chat
- [ ] Steam Families
- [ ] Screenshot manager
- [ ] Steam collections
- [ ] Game betas, and choosing DLC one by one
- [ ] Install scripts and shared redistributables, such as Visual C++ and DirectX
- [ ] Languages other than English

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

Every library is a folder named `RustySteamLibrary`:

```text
RustySteamLibrary/
  rustysteam_library.json   what is installed
  files/<app>.json          files and checksums of each game
  games/<folder>/           the games
```

- The index is replaced atomically, and a backup is kept.
- Uninstalling deletes only files that RustySteam has installed, after showing the exact folder and
  size. Saves, settings and mods in the folder are kept unless you tick a box.
- Before anything is deleted, the folder is resolved and must be a real folder directly below `games`.
  Links and `..` are refused.
- Verifying compares every file with its checksum and downloads only the damaged pieces again. If
  there is a newer build, it is installed at the same time.

## Security

- **Passwords** are encrypted with Steam's public key, sent once and never stored.
- **Refresh tokens** are stored only in the Windows Credential Manager, the macOS Keychain or the Linux
  Secret Service. Without one of these they stay in memory: there is no plaintext fallback.
- **Logs** contain no credentials: secret types do not print their content, and every line is scrubbed
  as well.
- **Payments:** RustySteam never sees them. It opens Steam's website without passing on any login.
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
| `rustysteam-store` | Public store data and the picture cache |

Decryption, decompression, hashing and file access run on blocking worker threads, at most one
CPU-heavy job per core. The two sides exchange messages through bounded channels, and textures are
dropped when they have not been visible for a while.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Licensed under the [MIT License](LICENSE).

[ssa]: https://store.steampowered.com/subscriber_agreement/
