# Punktfunk Custom Fork (`custom/`)

All custom client, UI, EasyTier (`no-tun`), and packaging code lives strictly under `custom/` to guarantee conflict-free upstream merges from `https://git.unom.io/unom/punktfunk`.

`crates/host/pf-vdisplay` and `crates/host/pf-driver-proto` are **never modified** so official signed UMDF2 drivers are reused untouched (Secure Boot stays ON).

## Components

- `custom/client-core`: Shared Rust core — `HostEntry` with ordered multi-address `Direct` / `EasyTier` endpoints sharing one pinned credential, sequential failover + per-address connect + immediate stop-on-auth-error, strict `no_tun = true` EasyTier TOML sanitizer with dynamic localhost UDP `[[port_forward]]`, on-demand startup + configurable warm keepalive, EasyTier MTU cap (`1200–1280` B), and codec policy.
- `custom/client-ui`: Shared Rust `egui` UI — RelayDeck dark theme, OS CJK fallback fonts, Hosts Launcher Home, Host Detail & Multi-Address List, Connecting Progress & Master-Password Pairing modals, EasyTier TOML Manager, Settings + Android 13+ sideload Accessibility onboarding, and In-Stream AssistiveTouch auto-dimming draggable edge dock + 280dp icon+text Slide-Over Sidebar + Stats HUD.
- `custom/client-win`: Single portable Windows/Desktop executable (`relaydeck-client.exe`, zero WinUI 3 / MSIX / WebView2 / JRE) built on SDL3 + Vulkan (`pf-presenter`) + hardware decode + WASAPI + double-buffered Vulkan `egui` overlay pass.
- `custom/client-android`: Thin Kotlin Android app (minSdk 29 / `arm64-v8a`) hosting zero-copy `SurfaceView` / `AMediaCodec` + `AAudio`, transparent on-demand `egui` overlay (`pf-custom-android-ui`), `ACTION_OPEN_DOCUMENT` `.toml` picker, `InputMethodManager` bridge, foreground-only `KeyCaptureService` (`AccessibilityService`), and Android 13+ restricted-settings onboarding.
- `custom/packaging`: Windows Host Inno Setup installer (`host-installer.iss`), portable Windows Client zip script (`package-win-client.ps1`), Android APK script (`build-android-apk.sh`), and upstream sync dry-run verification (`upstream-sync-dry-run.sh`).

## Host CLI & Master Password Pairing

```bash
# Configure host master password (stored as Argon2id verifier — never plaintext)
punktfunk-host set-master-password --password "<your-password>" --max-ttl-secs 604800 --web-pin on

# Revoke all paired client credentials explicitly
punktfunk-host revoke-all-credentials
```

## Build & Verification

```bash
# Core protocol, DRS, and custom client unit/headless-UI tests
cargo test -p punktfunk-core --features quic --lib -- drs master_pair pake registry reject
cargo test -p pf-custom-client-core -p pf-custom-client-ui -p pf-custom-android-ui

# Host master-password, limiter, and API tests
cargo test -p punktfunk-host --lib -- master_password access

# Verify zero conflicts in custom/ when merging newer upstream commits
./custom/packaging/upstream-sync-dry-run.sh upstream/main
```
