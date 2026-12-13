# PTFEnhanced (`custom/`)

Keep fork-specific UI, EasyTier integration and packaging under `custom/`.
Use small hooks in shared crates where the presenter or decoder owns the data.

`crates/host/pf-vdisplay` and `crates/host/pf-driver-proto` are **never modified** so official signed UMDF2 drivers are reused untouched (Secure Boot stays ON).

## Components

- `custom/client-core`: Shared Rust core — `HostEntry` with ordered multi-address `Direct` / `EasyTier` endpoints sharing one pinned credential, sequential failover + per-address connect + immediate stop-on-auth-error, strict `no_tun = true` EasyTier TOML sanitizer with dynamic localhost UDP `[[port_forward]]`, on-demand startup + configurable warm keepalive, EasyTier MTU cap (`1200–1280` B), and codec policy.
- `custom/client-ui`: Shared Rust `egui` UI — PTFEnhanced dark theme, OS CJK fallback fonts, Hosts Launcher Home, Host Detail & Multi-Address List, Connecting Progress & Master-Password Pairing modals, EasyTier TOML Manager, Settings + Android 13+ sideload Accessibility onboarding, and In-Stream AssistiveTouch auto-dimming draggable edge dock + tabbed slide-over sidebar + Stats HUD.
- `custom/playback` applies gain after decoding and measures peaks for the visible meter.
  The fork enables `punktfunk-core/enhanced-playback` in its decoder builds.
  Android links the decoder and UI separately, so use `custom/packaging/build-android-apk.sh` to build both.
- `custom/client-win`: Single portable Windows/Desktop executable (`ptfenhanced-client.exe`, zero WinUI 3 / MSIX / WebView2 / JRE) built on SDL3 + Vulkan (`pf-presenter`) + hardware decode + WASAPI + double-buffered Vulkan `egui` overlay pass.
- `custom/client-android`: Thin Kotlin Android app (minSdk 29 / `arm64-v8a`) hosting zero-copy `SurfaceView` / `AMediaCodec` + `AAudio`, transparent on-demand `egui` overlay (`pf-custom-android-ui`), `ACTION_OPEN_DOCUMENT` `.toml` picker, `InputMethodManager` bridge, foreground-only `KeyCaptureService` (`AccessibilityService`), and Android 13+ restricted-settings onboarding.
- `custom/client-ios`: Thin UIKit + Metal iOS/iPadOS 17+ app (`arm64`, unsigned sideloadable `.ipa`) combining unified Rust staticlib (`pf-custom-ios-native`: `punktfunk-ffi` + Skia-free console stubs + `custom/client-ui` `PFG1` + strict `no-tun` EasyTier) with upstream `PunktfunkKit` (VideoToolbox/Metal, `AVAudioEngine`, `GCMouse` + `prefersPointerLocked`, `GCKeyboard`, `GamepadCapture`, `ClipboardSync`), CoreText system CJK font loading, and `UIDocumentPickerViewController` `.toml` import.
- `custom/host-updater`: Streamlined self-extracting Windows installer & overlay updater (`ptfenhanced-host-updater-win-x64-<ver>.exe`). On fresh machines or older upstream baselines, downloads and verifies the official signed Punktfunk installer (Ed25519 + SHA-256) first so signed drivers and tray stay current, then gracefully stops `PunktfunkHost` and `punktfunk-tray.exe`, atomically replaces `punktfunk-host.exe`, `punktfunk-capture-worker.exe`, and `web\.output` (with rollback on error), restarts both, and closes automatically.
- `custom/packaging`: Windows Host Inno Setup installer (`host-installer.iss`), portable Windows Client zip script (`package-win-client.ps1`), Android APK script (`build-android-apk.sh`), unsigned i(Pad)OS IPA script (`build-ios-ipa.sh`), and upstream sync dry-run verification (`upstream-sync-dry-run.sh`).

## Stream sidebar

Quick opens the keyboard or desktop window controls and manages View only, the microphone and clipboard.
Input holds shortcuts, touch and mouse modes. Video holds display selection and live quality.
Stats shows the active route, connection details and performance overlay controls.
Each tab scrolls separately. Hide and Disconnect stay visible.

## Network recap

Turn on **Record sessions** in Hosts → Network recap or in the Stats tab.
Recording starts with the next stream or from that point in a live stream.
Turning it off saves the partial session. Disconnecting or switching displays ends a recording.
The statistics overlay can stay hidden.

Open Hosts → Network recap to choose a recording by its UTC start time.
Select a chart position or event to inspect the rate, round-trip time, frame loss,
frame rate, decode time, scale and target bitrate. When readings share a chart column,
the light blue band shows the lowest and highest rates. Select either edge or step
through readings with Earlier and Later. Latest follows a live stream.
FEC repairs count video fragments recovered in each interval.
A repaired frame does not count as lost.
Use Export CSV to save a copy.
Delete removes the selected local recording after confirmation.

- A latency spike rises at least 30 ms and 50% above the moving baseline.
- A loss spike starts at 2% frame loss and clears below 1%.
- A scale drop is at least three percentage points. Automatic bitrate cuts carry the
  controller's reason when the target falls.
- A retry or unexpected disconnect marks the last measurement before the interruption.
- Video stalls when two consecutive windows receive frames but the display or
  decoder reports no output. A quiet desktop alone does not count.

The client keeps the five latest recordings locally. Each sample uses 29 bytes,
about 102 KiB per hour at one sample per second. After 86,400 samples, older windows
merge in pairs and retain event types and peak latency and loss. Reports contain
times and measurements only. The CSV leaves unavailable target, latency and scale
fields blank. Exported copies stay where you saved them.

## Stream audio

In Quick, switch Stream audio off or adjust the slider from 0 to 100%.
The setting applies to this app until you quit. Muting keeps the slider value.
The bars show the last 1.2 seconds of local Opus or PCM playback, after volume adjustment.
System volume, the host's speakers and the microphone stay independent.

## PC keyboard

Choose PC keyboard in Quick or Input. The 87-key layout scrolls sideways on narrow screens.
Select one or more modifiers, then a key. Send taps just the selected modifiers.
Clear and Hide discard any pending modifiers. The host's layout determines the characters.
On Android and iOS, System keyboard still opens the normal text input method.

## Android keyboard access

Android's accessibility settings can enable keyboard capture on their own.
The optional Shizuku path requires Shizuku 13 or later and an explicit grant.
It can restart an enabled service once per disconnection while the app has focus.
Stopping recovery leaves the Android service unchanged. Disabling the service also stops recovery.

Only a focused, interactive stream filters keys. The service does not read screen content.

## Migrating from Official Punktfunk Windows Host

Because `pf-vdisplay` and `pf-driver-proto` are byte-for-byte untouched and all persistent state (`%ProgramData%\punktfunk\`) uses the exact same schema, migrating from an existing official Punktfunk Windows host is a non-destructive in-place binary swap. Your installed signed virtual display driver (with Secure Boot ON), host TLS fingerprint, `host.env`, settings, and already-paired clients (`native-clients.json`) are all preserved.

### Recommended: One-Click All-in-One Installer & Updater

1. Download and run **`ptfenhanced-host-updater-win-x64-<ver>.exe`** from GitHub Releases.
   - On a **fresh machine** or when an **older upstream baseline** (e.g. `0.48.0` → `0.49.0`) is installed, it automatically downloads and verifies the official signed Punktfunk installer (Ed25519 + SHA-256) and runs it silently first so signed `pf-vdisplay`/gamepad drivers and `punktfunk-tray.exe` stay current with Secure Boot ON.
   - When the matching upstream baseline is already installed, it skips straight to the fast PTFEnhanced overlay swap (`punktfunk-host.exe`, `punktfunk-capture-worker.exe`, and `web\.output`).
   - Pass `--skip-upstream` for overlay-only mode, `--force-upstream` to reinstall official drivers/tray, or `--upstream-installer <path>` to use a local official setup EXE.
2. For future upgrades, open the Host Web Panel → **Host** → **Check for update** to download, SHA-256 verify, and apply newer PTFEnhanced releases in one click.

### Manual PowerShell Replacement

Run the following steps in an **Administrator PowerShell**:

```powershell
$InstallDir = "C:\Program Files\Punktfunk"
$DataDir    = "$env:ProgramData\punktfunk"
$BackupDir  = "$env:ProgramData\punktfunk-backup-$(Get-Date -Format yyyyMMdd-HHmmss)"

# 1. Stop the existing PunktfunkHost Windows service and tray app
& "$InstallDir\punktfunk-host.exe" service stop
& "$InstallDir\punktfunk-tray.exe" --quit
Get-Process punktfunk-tray, punktfunk-capture-worker -ErrorAction SilentlyContinue | Stop-Process -Force

# 2. Back up the official binaries and host state
New-Item -ItemType Directory -Path $BackupDir | Out-Null
Copy-Item "$InstallDir\punktfunk-host.exe", "$InstallDir\punktfunk-capture-worker.exe" $BackupDir -ErrorAction SilentlyContinue
Copy-Item $DataDir "$BackupDir\data" -Recurse

# 3. Copy PTFEnhanced host binaries into C:\Program Files\Punktfunk
Copy-Item ".\punktfunk-host.exe" "$InstallDir\punktfunk-host.exe" -Force
Copy-Item ".\punktfunk-capture-worker.exe" "$InstallDir\punktfunk-capture-worker.exe" -Force

# 4. Restart the service and tray (official pf-vdisplay driver stays installed & untouched)
& "$InstallDir\punktfunk-host.exe" service start
& "$InstallDir\punktfunk-host.exe" tray start
& "$InstallDir\punktfunk-host.exe" service status

# 5. Enable Client-Side Master Password Pairing (stored as Argon2id verifier, never plaintext)
& "$InstallDir\punktfunk-host.exe" set-master-password --stdin --max-ttl-secs 604800 --web-pin on
```

Notes:
- **Existing clients stay paired:** Your host TLS certificate (`native-cert.pem`/`native-key.pem`) and `native-clients.json` under `%ProgramData%\punktfunk\` remain unchanged.
- **In-app updates:** PTFEnhanced host and Android update checks read the static non-API `ptfenhanced-release.json` release asset first, fall back to `github.com/66Leo66/PTFEnhanced/releases/latest` + `SHA256SUMS.txt`, then the GitHub API, and finally public GitHub download mirrors (override with `PTF_ENHANCED_GITHUB_MIRRORS` or `none` on the host) to avoid `api.github.com` HTTP 403 rate limits. Downloads always verify SHA-256 before applying.
- **Rollback:** Stop `PunktfunkHost`, copy `punktfunk-host.exe` and `punktfunk-capture-worker.exe` back from `$BackupDir`, and start `PunktfunkHost` again.

## Host CLI & Master Password Pairing

When a native device's credential expires on schedule, the current stream can
finish. The next connection needs renewed access. In the web console, **Expire now**
ends the device's active streams immediately and keeps the pairing record.
Unpairing also removes the record.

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
cargo test -p pf-custom-client-core -p pf-custom-client-ui -p pf-custom-playback -p pf-custom-android-ui

# Host pairing, stream expiry and API tests
cargo test -p punktfunk-host -- --test-threads=1 master_password message_ids mgmt::tests::routes native_pairing native::tests::access_

# Verify zero conflicts in custom/ when merging newer upstream commits
./custom/packaging/upstream-sync-dry-run.sh upstream/main
```
