<p align="center">
  <img src="images/banner-en.webp" width="100%" alt="LANSyncBox Lite">
</p>

<div align="center">

[![](https://img.shields.io/badge/-简体中文-555555?style=flat)](README.md) [![](https://img.shields.io/badge/-English-3b82f6?style=flat)](README_EN.md)

</div>

> [!NOTE]
> This project is a lightweight variant of LANSyncBox and is not interoperable with the full edition. It is currently under development and will support Windows, macOS and Linux. Issues and Pull Requests are welcome!

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/LisseldeE/LANSyncBox-Lite" alt="License"></a>
  <img src="https://img.shields.io/badge/platform-Windows-blue?logo=windows" alt="Platform">
</p>

<p align="center">
  <a href="https://lansyncbox.com">Official Website: lansyncbox.com</a>
</p>

<p align="center">
  <a href="#project-information">Project Info</a> |
  <a href="#system-support">Download</a> |
  <a href="#usage">Usage</a> |
  <a href="#sync-logic">Sync Logic</a> |
  <a href="#installation">Installation</a> |
  <a href="#open-source-license">License</a>
</p>

## Project Introduction

LANSyncBox Lite is a lightweight variant of LANSyncBox: a desktop tool focused on automated real-time LAN folder synchronization. It uses a "device pairing + sync item" model, stays in the background tray, supports two-way and mirror sync, encrypts all connections with TLS, and requires no public network or server.

Compared with the full edition, Lite drops rooms, delivery, chat, phone access and other multi-user collaboration features, keeping only the core folder sync pipeline for low resource usage, fast startup and simple setup.

## Screenshots

| Main Interface | Pairing Wizard |
| :---: | :---: |
| ![Main Interface](images/main-en.webp) | ![Pairing Wizard](images/wizard-en.webp) |

## Project Information

- **Project Name**: LANSyncBox Lite
- **Project Author**: Lisselde_E
- **License**: GNU General Public License v3.0
- **Official Website**: https://lansyncbox.com
- **Project Repository**: https://github.com/LisseldeE/LANSyncBox-Lite

## Core Features

- **Lightweight Background App**: tray resident, launch at startup (enabled by default); a setup wizard opens automatically on first launch (skippable), and later launches stay quiet; the flyout is pre-created and preloaded at startup so the first click shows immediately
- **Device Pairing**: automatic LAN UDP discovery with a one-time 4-digit verification code; a temporary session token is issued after pairing for on-demand reconnection
- **Two-way Sync**: reconciliation based on logical file IDs, covering add, modify, delete, rename and empty folders
- **Mirror Sync**: one-way sync in a chosen direction, using the source side as the source of truth and removing extra files on the target
- **Real-time + Fallback**: filesystem watcher with 300ms debounce, plus a 3-second periodic scan as fallback
- **Transient File Protection**: common temp files are filtered out and files are hashed only after they stabilize; received files are written to `.lsblite_*.part` and atomically renamed after SHA-256 verification
- **Secure Transport**: TLS with self-signed certificates and TOFU fingerprint pinning; the 4-digit code is valid only for the current pairing session and never falls back to plaintext
- **System Notifications**: sends "Sync enabled" when a sync connection is established and "Sync paused" when it disconnects; clicking the notification opens the main flyout
- **Chinese / English**: UI and system notifications switch between Simplified Chinese and English in real time
- **Online Update**: check for updates inside the About view, read release notes, view download progress with SHA-256 verification, and install silently
- **Single Instance**: launching again brings up the existing instance instead of creating another background process

## System Support

<div align="center">

| Operating System | x64 | ARM64 |
| :--- | :---: | :---: |
| Windows | ✅ | ❌ |

</div>

Windows x64 is supported now; Linux / macOS support is in development and will be added later.

## Download

This project is still in development and no installer is available yet; releases will be published on [GitHub Releases](https://github.com/LisseldeE/LANSyncBox-Lite/releases) later. Lite uses a different protocol and ports from the full LANSyncBox edition, so the two cannot pair or sync with each other.

## Usage

### Pair and Create a Sync Item

1. On the computer creating the connection, click "Add sync item" → "Create connection"; a 4-digit verification code appears
2. On the other computer, click "Add sync item" → "Join connection", select the target from the LAN device list and enter the code
3. Choose a sync mode: two-way sync, or mirror sync with a direction
4. Choose the local folder, then choose the sync/mirror folder on the target device; both devices move to the confirmation view, where clicking "Finish" on either device writes the sync item on both and starts syncing

### Daily Use

- Click the tray icon to open the flyout and check each sync item's status: Synced / Syncing / Disconnected / Sync error / Disabled
- Sync items can be paused / enabled and deleted; deletion is applied on both devices and never deletes files in either folder
- Settings let you adjust launch at startup, language and system notifications
- The About view shows version info, checks for updates, and opens the Terms and Privacy Policy

## Sync Logic

### Triggers and Reconciliation

| Mechanism | Description |
| :--- | :--- |
| **Triggers** | Filesystem watcher + 300ms debounce, plus a default 3-second periodic scan fallback; falls back to periodic scanning if the watcher fails |
| **Endpoint Roles** | The endpoint with the smaller device ID connects to the peer and starts reconciliation; the other endpoint responds passively through its sync service |
| **Transport** | TLS + length-prefixed JSON frames + raw byte stream; supports list, upload, download, delete, rename and ID adoption |
| **Integrity Check** | The receiver writes to a `.lsblite_*.part` temp file, verifies SHA-256, then atomically renames it; on startup only its own temp leftovers are swept |
| **Transient Filtering** | Ignores `~$*`, `*.tmp`, `*.part`, `*.swp`, `*.swx`, `.DS_Store`, `Thumbs.db`, `desktop.ini`, etc.; files still being saved are deferred until stable |
| **Empty Folders** | Empty folders participate as directory markers with a trailing `/`; non-empty folders are created implicitly by their files |
| **Sync Item Deletion** | Deleting on one side notifies the target to remove it too; if the target is offline, a deletion tombstone is kept until it comes online |

### Two-way Sync (Logical File ID Model)

| Scenario | Handling |
| :--- | :--- |
| **New File** | Gets a UUID logical ID; content change at the same path is treated as a new file, and the old ID (with its old path/hash) becomes a tombstone |
| **Deletion** | A tombstone carries id + path + hash; the target deletes only on a three-way match; mismatches or changed disk content are skipped until the next round |
| **Rename / Move** | Same ID, same hash, different path is treated as a rename; the path is decided by timestamp, with ties going to the lexicographically smaller path |
| **First-sync Merge** | Same path, same hash, same name with different IDs is treated as the same file; the owner ID is decided by change time, with ties broken deterministically by ID order |
| **Conflict** | Different content at the same path is a conflict: the local version is copied as `name (conflict-timestamp).ext` (new ID) and uploaded, then the remote version overwrites the original file |

### Mirror Sync

- One-way sync in the chosen direction, using the source as the source of truth
- Extra files on the target are removed according to mirror rules; confirm the direction before enabling
- Mirror mode keeps path + hash semantics and does not use logical-ID tombstones

## Change Log

See [Changelog](CHANGELOG.md).

## Tech Stack

- Rust (`lite-core` core sync library / `lite-app` Tauri shell)
- Tauri 2 (tray and flyout)
- SQLite (one local state database per sync item)
- Native HTML / CSS / JavaScript frontend
- TLS (self-signed certificates + TOFU fingerprint pinning)

## Installation

### System Requirements

- Windows 10 or later (64-bit)

### Installation Methods

- No installer is available during development; once released, run `LANSyncBoxLite_Setup.exe` to install
- Default install directory: `C:\Program Files\LANSyncBoxLite`
- Config directory: `~/.lansyncboxlite` (config, state databases, TLS identity, logs and update cache)
- The installer also ships `LICENSE`

## Open Source License

This project is licensed under the GNU General Public License v3.0. See [LICENSE](LICENSE) for details.

## Terms & Privacy Policy

- [Terms of Service](EULA.md)
- [Privacy Policy](privacy_policy.md)

This project does not collect any user data; files are transferred only within your local network.

## Commercial Cooperation

This project is open-sourced under GPL-3.0. If you need to use it in a closed-source commercial scenario, or need custom development and technical support, feel free to contact:

**Contact**: Lisselde.E@outlook.com

## Feedback

**Public testing in progress — if you find issues or have new ideas, feel free to reach out!**

- QQ Group: 1074184946
- Email: Lisselde.E@outlook.com

Issues and Pull Requests are welcome!

## Support Me

If you find this tool useful, consider sponsoring development on Afdian. Thank you!

<a href="https://ifdian.net/a/lisseldee">
  <img src="https://img.shields.io/badge/Afdian-Sponsor-018E96?style=for-the-badge" alt="Sponsor">
</a>
