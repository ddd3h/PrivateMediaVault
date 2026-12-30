<p align="center">
  <img src="docs/images/logo.png" width="144" alt="Private Media Vault app icon">
</p>

<h1 align="center">Private Media Vault</h1>

<p align="center">
  <strong>Your private media library. Offline. Encrypted. Yours.</strong><br>
  A local-only photo and video manager for macOS, built in Rust.
</p>

<p align="center">
  <strong>macOS 12+ · Apple Silicon · Rust 2021 · MIT</strong>
</p>

Private Media Vault keeps your photos and videos in an encrypted library on your Mac.
There is no cloud account, no telemetry, and no playback or search history. The app opens
a library only after you provide its password (or mount its volume), and the library locks
back down with a single action.

The v0.2.0 codebase is a Rust rewrite built with [egui](https://github.com/emilk/egui).
The original Electron version is kept in the git history.

---

## Screenshots

<p align="center">
  <img src="docs/images/home.png" width="900" alt="Private Media Vault library view"><br>
  <em>Library view — search, categories, tags, ratings and thumbnails.</em>
</p>

<p align="center">
  <img src="docs/images/unlock.png" width="520" alt="Private Media Vault unlock screen"><br>
  <em>Unlock screen — open a `.pmvault` file, an encrypted folder, or a legacy library.</em>
</p>

> The application UI is currently in Japanese. Screenshots reflect that.

---

## Features

- **Encrypted media libraries** — single-file `.pmvault` containers or encrypted folders.
- **Crash-safe import** — a durable job queue resumes interrupted imports and never leaves
  half-written media visible in the library.
- **Fast local search** — title, filename, memo, tags and categories, plus field filters:
  `tag:travel`, `category:Nature`, `type:video`, `favorite:true`,
  `width:>=1920`, `rating:>=4`, `date:2025..2026`.
- **Organize** — categories, tags, favorites, star ratings and memos; drag media onto
  categories; batch edit tags, categories and ratings.
- **Video playback** — play/pause, seek, keyboard shortcuts and fullscreen through VLC.app or
  a downloaded libVLC. Video plays at its source resolution (4K and above); frames are converted
  from YUV to RGB on the GPU. Press `I` to show the resolution and frame rate. Capture the
  current frame as a custom thumbnail. Import stores the original file unchanged.
- **Image viewer** — zoom, pan, rotate, fullscreen, and previous/next navigation.
- **Thumbnails** — generated for images and videos (video thumbnails use libVLC), with
  resolution badges and lazy loading.
- **Locking** — stop playback, close the database, clear caches and Recent Documents,
  unmount legacy volumes, then return to the unlock screen. An active import continues in
  the background with its progress shown at the bottom of the lock screen (file name
  masked as `***`).
- **Library migration** — import a v0.1.0 folder library, or convert between all three
  library formats.
- **Automatic updates** — Sparkle 2.10.1 checks signed releases from GitHub; automatic checks
  can be disabled in Settings.
- **Phone access on the local network** — while an encrypted library is unlocked, a
  password-protected HTTPS site serves the video list, category and search filters, and
  browser playback on the local network. A phone button in the top bar opens a popup with
  the URL and a QR code. The site stops when the library locks or the app quits.
- **Light and dark themes** — the dark theme is the default.

---

## Privacy and security

Privacy is the main feature, not an add-on.

- **Local only.** Media, thumbnails, metadata, search indexes and passwords never leave
  the Mac or your local network. There is no account, sync service, analytics or crash
  reporting.
- **Local-network HTTPS site.** While an encrypted library is unlocked, a local HTTPS server
  lets a phone on the same local network browse videos and play them. It requires the
  library password; the password is verified against the library and never stored. Login
  sessions and throttling counters live only in memory, and no access log is kept. The
  server stops when the library locks or the app quits. Plain (unencrypted) folder libraries
  are not published. The self-signed certificate (`lan-cert.der`, `lan-key.der`) is generated
  locally and kept in the app's Application Support folder; on first visit the phone shows a
  certificate warning to accept. The connection is encrypted, but the certificate is not
  issued by a public CA.
- **No history by design.** The database has no play history, search history, recent-items
  table or access log. Locking also removes the app's macOS Recent Documents entries.
- **Passwords are never stored.** An encrypted folder stores a random master key wrapped by
  an Argon2id key derived from your password. Changing the password only re-wraps that key;
  media is not re-encrypted.
- **Settings stay on the internal SSD.** Window bounds, theme and other UI preferences live
  in `~/Library/Application Support/private-media-vault/settings.json`. Media and databases
  live in the library you choose.
- **The app makes no outbound network request except the updater.** Sparkle contacts GitHub
  Releases for signed update feeds and downloads. It does not send media, passwords,
  search terms or library paths. `cargo run` builds do not enable the updater. The local
  HTTPS site only accepts connections from the local network and does not contact any
  external service.

The distributed app is ad-hoc signed and **not notarized** by Apple. On first launch macOS
may require right-click → **Open**. The source is available so you can build it yourself.

> **Legacy plain-folder libraries are not encrypted.** Use that format only on an encrypted
> volume. The two encrypted formats are recommended for new libraries.

---

## Library formats

Private Media Vault can open three layouts. New libraries should use one of the encrypted
formats.

| Format | On disk | Encryption | Good for |
| --- | --- | --- | --- |
| **Single file** (`.pmvault`) | One SQLCipher database; media stored as encrypted 1 MiB chunks | SQLCipher | Portable libraries, hiding file names and per-file sizes |
| **Encrypted folder** | `vault.pmv` + `library.db` + `blobs/` | SQLCipher + XChaCha20-Poly1305 | Large libraries and incremental backups |
| **Plain folder** (legacy) | `vault.db` + `media/` + `thumbnails/` | None | Reading v0.1.0 libraries on an encrypted volume |

### Encrypted-folder key hierarchy

Single-file `.pmvault` libraries use SQLCipher's built-in password key derivation. The
Argon2id and random-master-key hierarchy below applies to the encrypted-folder format.

```mermaid
flowchart LR
    PW["Password"] --> KDF["Argon2id<br/>64 MiB · 3 iterations"]
    KDF --> KEK["Key-encryption key"]
    KEK -->|"XChaCha20-Poly1305"| MK["Random master key<br/>vault.pmv"]
    MK -->|"HKDF-SHA256"| DBKEY["SQLCipher database key"]
    MK -->|"HKDF-SHA256, per-file salt"| BLOBKEY["Per-file blob keys"]
    DBKEY --> DB["library.db<br/>SQLCipher"]
    BLOBKEY --> BLOB["blobs/<br/>XChaCha20-Poly1305"]
```

Each encrypted-folder blob has a 32-byte header (magic, version, salt) followed by 1 MiB
chunks sealed with XChaCha20-Poly1305. The chunk index is part of the nonce and the final
chunk is marked in the AAD, so truncation or reordering is detected.

---

## Architecture

```mermaid
flowchart TB
    subgraph App [macOS application]
        UI["vault-app<br/>egui UI · menus · settings"]
        Core["vault-core<br/>libraries · DB · import · search"]
        Player["vault-player<br/>libVLC wrapper"]
        Web["vault-web<br/>local HTTPS site"]
        Updater["Updater<br/>Sparkle bridge"]
    end

    UI --> Core
    UI --> Player
    UI --> Web
    UI --> Updater
    Player --> VLC["VLC<br/>/Applications/VLC.app or downloaded libVLC"]
    Phone["Phone browser"] -.->|"HTTPS + library password"| Web

    Core --> Container["Single-file .pmvault"]
    Core --> Vault["Encrypted folder"]
    Core --> Plain["Legacy plain folder"]

    Updater -.->|"signed appcast"| GitHub["GitHub Releases"]
```

| Crate | Responsibility |
| --- | --- |
| `vault-core` | Encryption, SQLCipher schema, media import queue, search, migrations, library formats |
| `vault-player` | Rust wrapper around libVLC for video playback and frame capture |
| `vault-web` | Local-network HTTPS site for the video list, thumbnails and ranged video streaming |
| `vault-app` | egui application, unlock flow, library UI, settings, macOS menu and updater |

The core has no GUI dependencies and is covered by integration tests. Library operations
are serialized where SQLCipher global settings are involved, so conversions cannot race
against a connection being opened elsewhere.

---

## Crash-safe imports

Importing a large folder is treated as a recoverable job, not a single long copy.

```mermaid
flowchart TD
    A["Select files / folders"] --> B["Write every supported item to import_queue<br/>synchronous=FULL"]
    B --> C["Mark item as importing"]
    C --> D["Write to staging<br/>folder/vault: temp + fsync + rename<br/>container: encrypted blob + complete flag"]
    D --> E["One DB transaction:<br/>media row + tags + index + dequeue"]
    E --> F{"Success?"}
    F -->|yes| G["Item appears in the library"]
    F -->|no| H["Remove partial data<br/>keep failed item + reason"]
    H --> I["Retry from the bottom bar"]

    B -.->|"app crash / power loss"| J["Next unlock: recover()"]
    J --> K["Delete stale temp files<br/>and incomplete blobs"]
    K --> L["Resume pending items<br/>completed items are not duplicated"]
```

- A batch is recorded in `import_queue` before any file is touched.
- Folder and encrypted-folder media are written to a temp file, fsynced and atomically
  renamed. Container media uses SQLCipher transactions and a `complete` flag.
- The media row, tags, search index update and queue deletion commit in **one transaction**.
- On the next unlock, stale temp files and incomplete blobs are removed, unless an import is
  still running in the same session. Items that were
  mid-import are resumed automatically; files that completed are not imported again.
- If the source disappeared (for example, an external drive was unplugged) or the disk was
  full, the item is kept as failed and can be retried later.
- Password changes, optimization and format conversion are blocked while an import is
  running. Locking is allowed: the library locks and the local-network site stops, while the
  import finishes in its worker thread. The lock screen keeps showing the import progress at
  the bottom with the file name masked as `***`. Closing the app is safe.
- Source files are never modified.

---

## Lock sequence

Locking follows a fixed order so keys and caches do not outlive the open library:

```mermaid
flowchart LR
    L1["1 · Stop playback"] --> L2["2 · Close database"]
    L2 --> L3["3 · Clear caches"]
    L3 --> L4["4 · Clear Recent Documents"]
    L4 --> L5["5 · Unmount legacy volume<br/>(if mounted)"]
    L5 --> L6["6 · Show unlock screen"]
```

Encrypted libraries are not mounted as volumes; only the legacy plain-folder format uses a
mount point.

---

## Requirements

- macOS 12 Monterey or later
- Apple Silicon (arm64)
- Video playback uses [VLC](https://www.videolan.org/vlc/) at `/Applications/VLC.app` if installed; otherwise the app offers to download libVLC 3.0.24 from this project's GitHub releases, verified by SHA-256
- Rust stable and Xcode Command Line Tools to build from source
- Python 3.12 only for packaging and release scripts

The core is UI-independent and tested on its own. The application, updater and packaging
target macOS; the core itself is Unix-oriented and is not a Windows or mobile library.

---

## Build and run

```bash
git clone https://github.com/ddd3h/PrivateMediaVault.git
cd PrivateMediaVault
cargo run -p vault-app
```

Useful commands:

```bash
# Run the test suite
cargo test --workspace --locked

# Packaging/release script tests
python3 -m unittest discover -s scripts/tests

# Release binary
cargo build --release -p vault-app --locked
```

The development binary does not start Sparkle. See [docs/releases.md](docs/releases.md)
for the macOS packaging, signing and Sparkle update workflow.

---

## Using the app

1. **Create or open a library.** Choose a `.pmvault` file, an encrypted folder, or a legacy
   folder. Creating an encrypted library asks for a password of at least 8 characters.
   Password fields switch the keyboard to Latin input while you type in them, so a Japanese
   input mode does not get in the way.
2. **Import media.** Use the import button or drag files/folders onto the window. Images and
   videos are copied into the library; with an encrypted format they are stored encrypted.
3. **Organize.** Assign categories, tags, ratings and favorites. Drag selected media onto a
   category, or use the batch-edit dialog.
4. **Search.** Type free text or field filters such as `tag:travel type:video width:>=1920`.
5. **View.** Click a video to play it through VLC, or an image to open the viewer. Press
   `F` to toggle fullscreen; `Esc` exits fullscreen or returns to the library.
6. **Watch on a phone (optional).** With an encrypted library unlocked, press the phone
   button in the top bar to show the URL and QR code in a popup. Scan the QR code with the
   phone (same local network), accept the self-signed certificate warning on first visit, and
   sign in with the library password.
   The site lists only videos and supports in-browser playback and seeking. The menu button
   (☰) opens a sidebar with search and the category list; search accepts the same field
   filters as the app and covers all videos. Search text is part of the page address, so it
   can stay in the phone browser's history. Allow incoming connections if macOS asks about
   the firewall.
7. **Lock.** Use the lock button or `⌘L`. Playback stops, the local HTTPS site stops its DB
   connections, the database closes, caches and Recent Documents are cleared, and the unlock
   screen returns. If an import is running it keeps going, with its progress bar at the
   bottom of the lock screen and the file name hidden as `***`.

The runtime UI is Japanese; this README is in English.

---

## Repository layout

```text
crates/
  vault-core/     Encryption, database, import queue, search, migrations
  vault-player/   libVLC wrapper for video playback
  vault-web/      Local-network HTTPS site (login, video list, thumbnails, range streaming)
  vault-app/      egui UI, unlock flow, settings, macOS menu, updater
resources/
  icons/          Source app icon and generated icon set
  bin/            Reserved for optional bundled helper binaries
scripts/
  package-macos.py, Sparkle download/validation helpers
docs/
  releases.md     Packaging and update instructions
  images/         README screenshots and logo
```

There is no JavaScript runtime or Electron dependency in the application. The local
network HTTPS server is implemented in Rust (`vault-web`) only while a library is unlocked.

---

## Tests

The core test suite covers:

- creating, opening and searching all three library formats
- wrong-password rejection
- plaintext leakage checks inside encrypted libraries
- chunk tamper, truncation and seek behavior
- import round trips, interrupted-import resume and failed-import retry
- closing and reopening a library while an import is still writing to it
- library migration and conversion
- SQLCipher page-size handling around format conversion
- password verification against all three library formats
- local HTTPS site authentication, throttling, video-only listing, category and search
  filters, byte-range streaming and certificate persistence

Run it with:

```bash
cargo test --workspace --locked
```

The macOS release workflow additionally runs the Python packaging tests, builds the app and
publishes DMG/ZIP artifacts plus a signed Sparkle `appcast.xml`.

---

## Releases and updates

- Version: `0.2.15`
- Update framework: Sparkle 2.10.1
- Distribution: GitHub Releases
- The update feed and archives are signed with an Ed25519 key; the private key is kept in
  GitHub Actions secrets and never shipped.
- Automatic update checks run at launch and hourly. They can be disabled in Settings.
- The app is ad-hoc signed, not notarized. If macOS blocks the first launch, right-click the
  app and choose **Open**.

See [docs/releases.md](docs/releases.md) for the full release process.

---

## Limitations

- macOS is the supported platform; there is no iOS, Windows or Linux release.
- The phone site is read-only and serves videos only.
  Playback depends on the phone browser's codecs (for example MP4/MOV H.264/HEVC usually
  play in Safari; MKV/AVI/WMV generally do not); media is not transcoded.
- The phone site uses a self-signed certificate; the first visit requires accepting a
  certificate warning. If the Mac's LAN IP changes, the certificate is regenerated and the
  phone must accept the warning again. Plain folder libraries are not published because
  they have no password.
- Video playback uses a local VLC installation or the libVLC download offered by the app. The rest of the app still works without it.
- The UI is currently Japanese.
- AI tagging, OCR, face recognition, vector search and other Phase 2/3 features are not
  implemented yet.
- No cloud sync is provided by design. Back up the library file or folder yourself.

---

## Contributing

Issues and pull requests are welcome. Because a vault contains private media, never attach a
real `.pmvault` file, library folder, password or personal media to an issue. Use synthetic
data when reporting a bug. Please run `cargo test --workspace --locked` before opening a pull
request. Report security problems privately through GitHub's security advisory feature.

---

## License

MIT. See [`Cargo.toml`](Cargo.toml).
