# Security policy

RustySteam handles logins to Steam accounts, so reports are welcome.

## Reporting a vulnerability

Please do not open a public issue. Use **Security > Report a vulnerability** on the GitHub page of this
repository. Describe what you did, what happened and which version you used. Never include tokens,
passwords or files from your credential store. You will get an answer as soon as possible; this is a
volunteer project without guaranteed response times.

Only the latest release is supported.

## What is in scope

- Credentials that are written to disk, logged or sent anywhere other than to Steam
- Files that are written or deleted outside a game's folder
- Manifests, chunks or web answers that lead to code execution or to a crash
- Addresses other than Steam's being opened from the interface

Circumventing DRM or anti-cheat software is not a goal of this project, and reports about "missing"
bypasses are not vulnerabilities. Problems in Steam itself belong to Valve.

## How credentials are kept

| What | Where |
| --- | --- |
| Password | In memory until it has been encrypted for Steam, then wiped |
| Refresh token | Credential store of the operating system, or memory only |
| Steam Guard machine token | Credential store of the operating system, or memory only |
| Token for Steam's website | In memory only, while it is used |
| Depot keys | In memory only |

To revoke a login, sign out in RustySteam and remove the device under *Steam Guard > Authorized
Devices* on Steam's website.

## Known advisories in dependencies

| Advisory | Why it is still there |
| --- | --- |
| [RUSTSEC-2024-0437](https://rustsec.org/advisories/RUSTSEC-2024-0437) (`protobuf` 3.5.1) | A crafted message can crash the program. `steam-vent` requires exactly this version. Such a message would have to come from Steam's servers or through an encrypted connection to them |
| [RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071) (`rsa` 0.9) | Concerns operations with a private key. RustySteam only encrypts with Steam's public key |

## Before you share anything

Settings, caches and libraries contain no credentials, but they can say who you are: the metadata cache
is named after your Steam ID, and paths can contain your user name. Read the text of **Copy
diagnostics** before you publish it.
