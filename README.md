<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Mirror: Mirror a screen and cast between devices"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Mirror</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Mirror/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Mirror/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Mirror/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Mirror/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

Mirror a screen and cast between devices.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Mirror/releases/latest/download/Mirror-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Mirror/releases/latest/download/Mirror-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Mirror/releases/latest/download/Mirror-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Mirror/releases/latest/download/Mirror-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Mirror** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Mirror.exe`. Keep `rusty-mirror-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Mirror.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Mirror-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Mirror/releases/latest/download/SHA256SUMS.txt) from the same release.

## Using Mirror

Use **Share** and **Receive** for a live, encrypted picture between two Windows
PCs running Mirror. Use **Wireless display** for Windows' own Miracast controls.
These are separate connections. The Mirror link is one-way video only: no
microphone, system audio, camera, keyboard, mouse control or file transfer.
It is not an AirPlay, Chromecast or browser receiver.

### Start a private screen share

1. Put both PCs on a trusted network that allows direct connections. On the
   viewing PC, open **Receive**. Select the private IPv4 address on the network
   shared with the sender. **Refresh** lists local adapter addresses, not
   nearby devices. Choose **Create invitation**.
2. On the sending PC, open **Share > Choose window or display**. Select one
   source in the Windows Graphics Capture picker. Check its name. Choose a
   window rather than a display when possible: a display includes notifications,
   other apps and possibly Mirror itself. **Clear** removes the selection.
   Selecting a source does not start streaming.
3. Set the picture options. Enter the receiver's entire address, including the
   port, such as `192.168.1.24:51327`. Choose **Connect to compare codes**.
   The invitation accepts one connection and expires after two minutes if unused.
4. **Compare all six code groups on both screens**, in person or over an
   independent trusted call. Verify the person and the selected source. If
   anything differs, or an unexpected device connects, choose **Decline** or
   **Stop**. An address alone does not authenticate anyone.
5. Choose **Codes match · Accept screen** on the viewer and **Codes match ·
   Start sharing** on the sender. Both approvals are required within two
   minutes. Only then does Mirror start capturing. Keep the sender open and
   check the Sharing title, session strip and Windows capture indication.

### Picture, viewing and stop controls

- **Economy** fits within 960 × 540, **Balanced** within 1280 × 720, and
  **Sharp** within 1920 × 1080. Portrait sources use the rotated bounds. Smaller
  sources are not enlarged for transmission. **Save defaults** saves the preset,
  5–30 fps limit and cursor choice, not the source or destination.
- Mirror scales the selected source as it resizes, sends individual lossy JPEG
  frames and waits for each decoded frame's receipt. The fps setting is a
  ceiling, not a guarantee. Reduce resolution or frame rate on slow links.
  The counters show image payload, not total network traffic. A static or
  minimized source can leave the last frame visible; check its age.
- On the sender, turn off **Preview** to avoid a repeating image when sharing
  the display containing Mirror. **This does not pause sharing.** On the viewer,
  **Fit** shows the whole image; **Fill** crops to the window; **1:1** centers
  actual pixels. Double-click the image or press **F11** for fullscreen.
  **Esc** leaves fullscreen without disconnecting.
- Either person can choose **Stop** from any page or close Mirror. **Ctrl+Alt+X**
  works system-wide during the session if the strip says “anywhere”; otherwise
  focus Mirror first. Minimizing the Mirror sender also ends sharing. To change
  the source or quality, stop and start a new invitation. There is no automatic
  reconnection, saved trust or unattended access.

### Cast with Windows instead

Open **Wireless display > Open Cast** or press **Win+K**, select a compatible
display and follow its approval prompt. **Win+P** chooses Duplicate or Extend;
**Display settings** arranges screens. To receive Miracast on a supported PC,
open **Projection settings**, check **Projecting to this PC**, and use Windows'
optional Wireless Display feature and app. Require approval for each request.
Availability depends on Windows, Wi-Fi, display hardware and drivers. If the
Cast shortcut isn't recognized, use **Win+K**. Disconnect there too: Mirror's
**Stop**, encryption and pairing code do not apply to a Windows-managed cast.

### Permissions, limits and troubleshooting

- Use a current Windows 10 or 11 desktop with Windows Graphics Capture,
  Direct3D 11 and the Windows JPEG codec. Allow the Windows source picker and
  any required screen capture permission. Mirror never disables the Windows
  capture border or falls back to capturing another source.
- Restore hidden or minimized source windows. The input limit is 14 million
  pixels and 8192 pixels per side. Protected content, secure desktops, remote
  sessions or policy restrictions can produce blank frames or prevent capture.
  HDR colors may differ. If hiding the cursor is unsupported, enable **Include
  cursor**. Closing a source or losing the link ends the session.
- Check that the address and port still match the current invitation. Mirror
  listens on the selected private or link-local IPv4 address and a temporary
  TCP port, not every adapter. No DNS names, public internet relay, automatic
  discovery, network scans, port forwarding or firewall changes. Windows may
  prompt for inbound access. Only grant access on a trusted network if allowed.
  Guest Wi-Fi isolation, VPN routing and firewall policy can block a connection.

### Privacy and local data

The direct connection uses the `snow` library's Noise XX handshake
(`25519`, `ChaChaPoly`, `SHA256`) with fresh keys. The displayed code compares
96 bits of this session's handshake hash. **Skipping the comparison forfeits
peer verification.** Approvals and image records travel inside the encrypted
channel. Addresses, timing and traffic volume can still be visible on the
network. Share only with someone you trust: a viewer could record their screen.

Mirror does not write captured frames, session keys, addresses or source
selections to disk. It uses memory for capture, transport and display.
`%LOCALAPPDATA%\Rusty\Mirror.WinUI` holds `picture.json` if saved, `appearance`,
`worksets.txt` and a single-instance `session.lock`. Close Mirror before
removing local settings. No account, cloud service or file input is needed.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Mirror.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyMirror.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Mirror.exe` in the build output. Keep `rusty-mirror-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build

Use stable Rust with the MSVC toolchain, Visual Studio C++ build tools and the Windows SDK. Run `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings`.

For a native WinUI build, run `.\release.ps1 -Architecture x64` or `.\release.ps1 -Architecture arm64` with the corresponding Rust target and MSVC libraries installed. Run tests on the target architecture when cross-compiling.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
