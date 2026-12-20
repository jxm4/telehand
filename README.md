<p align="center"><img src="assets/logo.svg" width="88" alt=""></p>
<h1 align="center">Telehand</h1>
<p align="center">Use your Windows PC's mouse and keyboard on an iPad, iPhone, Mac or another PC.<br>Over Bluetooth, with nothing to install on the other device.</p>
<p align="center">
  <a href="https://github.com/jxm4/telehand/actions/workflows/ci.yml"><img src="https://github.com/jxm4/telehand/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/jxm4/telehand/releases/latest"><img src="https://img.shields.io/github/v/release/jxm4/telehand" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-blue" alt="MIT licence"></a>
</p>

![The Telehand window](docs/window.png)

To the other device, your PC looks like an ordinary Bluetooth mouse and keyboard.

- **Switch** with a keyboard shortcut, a mouse side button, the screen edge, the taskbar bubble or the window.
- **See** where the mouse and keyboard are: the taskbar bubble slides over to the device's colour, icon and name.
- **Make it yours**: give each device a name, one of 18 icons and one of 12 colours. They show only on your PC.
- **Connect several devices** and go from one to the next.
- **Copy and paste** text both ways.
- **Hear** the device on the PC's speakers. It pauses when you start playing something on the PC.

![The Devices page](docs/devices.png)

Windows 11, with a Bluetooth adapter that supports the peripheral role. No driver or administrator rights.

## Install

Download the zip from the [latest release](https://github.com/jxm4/telehand/releases/latest), unzip it somewhere
permanent and run `telehand.exe`. The program isn't code-signed, so Windows may show a warning the first time.

Or build it yourself with [Rust](https://rustup.rs) and the Visual Studio C++ build tools, in PowerShell:

```powershell
.\install.ps1
```

`.\install.ps1 -Uninstall` removes it. Settings and the log are in `%LOCALAPPDATA%\Telehand`.

Then open Bluetooth settings on the device and connect to your PC. For sound, the device must also be paired with
the PC for audio; if it is listed twice, connect both.

## Use

| While controlling the device | |
| --- | --- |
| Ctrl+Alt+B (you can change it) | Back to the PC |
| Ctrl+Alt+N | On to the next connected device, and after the last one back to the PC. Works from the PC too |
| Ctrl+Alt+V | Type the PC's copied text. US keyboard layout; characters such as emoji are left out. Pressing a key stops it |
| Ctrl+Alt+C | Copy the selection to the PC (iPad and iPhone, see below) |

**Screen edge:** push the pointer firmly against the edge you chose to go over. To come back, push it the same way past
the opposite side of the device. The device never reports where its pointer is, so Telehand estimates it.

**Options for each device.** On the *Devices* page, pick a device and open *Options*: connect, mouse, keyboard, sound,
Ctrl as Cmd, reverse scrolling and pointer speed are set for each one.

**The pointer doesn't appear on an iPhone** until AssistiveTouch is on: *Settings > Accessibility > Touch > AssistiveTouch*.
An iPad needs nothing.

**If a device is connected but ignores the mouse and keyboard,** press *Reconnect* on the Home page, or turn the
device's Bluetooth off and on in its Settings.

**If the PC's own Bluetooth keyboard lags,** leave *Keep this PC's Bluetooth keyboard fast* on (*Devices > This PC*). It works
while Telehand is running.

**If the pointer lags,** turn off *Sound* for the devices you don't listen to. Sound, mouse and keyboard all share one
Bluetooth radio.

**Copying from an iPad or iPhone** needs a small shortcut in Apple's Shortcuts app. On the *Copy and
paste* page, turn on *Receive copied text* and follow the steps. The text travels unencrypted over your local network to
an address containing a secret key, so use this on networks you trust. It is off until you turn it on.

## Safety

Control returns to the PC by itself if the device disconnects, sending fails, another window comes to the front, the
PC's pointer moves, or Windows shows a secure screen (lock, administrator prompt, Ctrl+Alt+Del). The log never
contains what you type or copy.

## Limits

- Restarting Telehand or Windows can mean pairing the device again.
- Input from remapping tools such as AutoHotkey or PowerToys stays on the PC.
- The window is drawn by Telehand itself. It works with the keyboard alone, but screen readers can't read it yet.
- The bubble uses the taskbar in a way Windows doesn't officially support, so a Windows update could break it.

## Code

| File | What it does |
| --- | --- |
| `src/main.rs` | Window, tray icon, switching, copy and paste |
| `src/capture.rs` | Decides what the PC sees and what is forwarded; the input hooks |
| `src/hid.rs` | Report layouts and key tables. Changing `REPORT_MAP` can mean pairing devices again |
| `src/ble.rs` | The Bluetooth service, connected devices and sending |
| `src/view.rs` | Draws the window's pages and says what can be clicked |
| `src/icons.rs` | The device icons, and a device's name, icon and colour |
| `src/bubble.rs` | The taskbar bubble |
| `src/audio.rs` | The device's sound, and pausing it |
| `src/clip.rs` | Clipboard, typing text, and receiving it over the network |
| `src/draw.rs`, `src/store.rs` | Anti-aliased drawing; settings and log |

Telehand uses the Anthropic Sans font if it is installed on the PC, and Segoe UI otherwise. The font is not included.

See [CONTRIBUTING.md](CONTRIBUTING.md) to build and test it, [SECURITY.md](SECURITY.md) to report a vulnerability, and
[CHANGELOG.md](CHANGELOG.md) for what's new.

## Licence

[MIT](LICENSE). Telehand isn't affiliated with Apple, Microsoft or Anthropic; their product names are their trademarks.
