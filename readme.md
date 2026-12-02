<div align="center">

<img src="docs/brand/header.png" alt="trivm" width="600" />

**Test desktop apps on macOS, Linux and Windows VMs on Apple silicon, driven from the terminal by coding agents**

[<img src="https://badges.ws/github/release/vladkens/trivm" alt="version" />](https://github.com/vladkens/trivm/releases)
[<img src="https://badges.ws/github/license/vladkens/trivm" alt="license" />](https://github.com/vladkens/trivm/blob/main/LICENSE)
[<img src="https://badges.ws/badge/-/buy%20me%20a%20coffee/ff813f?icon=buymeacoffee&label" alt="donate" />](https://buymeacoffee.com/vladkens)

</div>

trivm runs macOS, Linux and Windows in VMs on your Mac and lets a coding agent test your desktop
app in all three from the terminal: copy it in, start it, click its buttons by name, type, take
screenshots and check what happened. Each system installs with one command and no clicks, from its
vendor's own images, and runs in the background; `trivm open` shows it in a window when you want
to look.

```sh
brew install vladkens/tap/trivm
trivm create ubuntu-24.04          # Ubuntu with Xfce, ready in about 3 minutes
trivm ui ubuntu-24.04              # its windows and buttons, by name
trivm shot ubuntu-24.04 shot.png   # a screenshot, for the agent to look at
```

## 🌟 Features

- 🖥️ macOS 15, 26 and 27; Ubuntu, Debian and Fedora with their desktops; Windows 11
- 📦 Each system from its vendor's own images, pinned by SHA-256, set up with no clicks
- 🖱️ Buttons by name on all three systems, Wayland too: click `Settings`, not a pixel
- 🔐 macOS permissions (Accessibility, Screen Recording...) for your app, with no clicks
- 🎙️ A microphone in the guest fed from an audio file, for voice and dictation apps
- ⌨️ Screenshots, clicks, typing and keys held down, as for a hold-to-talk hotkey
- 🧪 Throwaway clones made in a second, for a clean system in every test
- 🦀 One binary in Rust: no UTM, no AppleScript

Requires a Mac with Apple silicon on macOS 27; Windows guests also need
`brew install qemu swtpm wimlib`.

## 📥 Installation

```sh
brew install vladkens/tap/trivm
```

Or from the sources:

```sh
cargo install --git https://github.com/vladkens/trivm
```

trivm signs itself ad hoc with the virtualization entitlement the first time it runs a VM.

## 🚀 Usage

```sh
trivm create macos-27        # downloads 25 GB once, installs, starts: about 20 minutes
trivm create ubuntu-24.04    # about 3 minutes
trivm create windows-11      # about 25 minutes
trivm list

trivm cp ./MyApp.dmg macos-27:/tmp/
trivm exec macos-27 'hdiutil attach /tmp/MyApp.dmg && cp -R /Volumes/MyApp/MyApp.app /Applications/'
trivm exec macos-27 'desktop /Applications/MyApp.app'   # on the desktop, not in SSH

trivm shot macos-27 shot.png
trivm click macos-27 800 450
trivm type macos-27 'hello'
trivm key macos-27 cmd+q

trivm os grant macos-27 /Applications/MyApp.app   # macOS permissions, no Allow clicked
trivm ui macos-27 --app MyApp                     # its windows and buttons, by name
trivm click macos-27 --name Settings

trivm run macos-27 -- sh test.sh   # on a throwaway clone, its name in TRIVM_VM
trivm open macos-27
trivm stop macos-27
```

`trivm --help` lists the systems and all commands, with enough detail for an agent to work from it.
The guest's user is `user`, password `1234`, with sudo (an administrator on Windows).

## 🖥️ Systems

- `macos-27`, `macos-26`, `macos-15`: from Apple's restore images, 25 GB downloaded once
- `ubuntu-24.04` and `fedora-45` with Xfce, `debian-13` with GNOME, `ubuntu-22.04` with KDE
- `ubuntu-26.04-gnome` and `ubuntu-26.04-kde`: GNOME and KDE Plasma on Wayland
- `ubuntu-24.04-cinnamon`: Linux Mint 22.3's desktop on Ubuntu 24.04
- `windows-11`: installed unattended from Microsoft's image

macOS 27 is up in about 20 minutes, Ubuntu in about 3, Windows in about 25. Mint has no arm64
build, so its Cinnamon is built in the VM at the first `create` (about 20 minutes) and kept.
`ui` and `click --name` work on all of them but `ubuntu-22.04`.

## ⚖️ Compared to Lume, Tart and Lima

[Lume](https://cua.ai/docs/lume) and [Tart](https://tart.run) run macOS and Linux VMs on Apple
silicon too: Lume for AI agents, with an HTTP API, MCP and ready images; Tart for CI, with images
in an OCI registry. [Lima](https://lima-vm.io) runs Linux VMs, and macOS ones since 2.1. trivm is
made for testing desktop apps:

- Windows 11 too, beside macOS and Linux, each with one command
- Clicks by an element's name on all three systems, Wayland too
- macOS permissions with no clicks, a microphone fed from a file, throwaway clones

It has no ready images (each `create` installs the system from its vendor's installer) and no API
or MCP server, and it needs macOS 27 on the Mac.

## ⚙️ How it works

- macOS and Linux run on Apple's Virtualization.framework, Windows on QEMU with HVF
- Commands and files go over SSH; the screen goes through the VM's display, past the guest
- Buttons by name come from the guest's accessibility tree: AX, AT-SPI or UI Automation
- `desktop` starts a program in the desktop's session: launchd, systemd or a scheduled task
- macOS permissions go into the guest's TCC database, SIP turned off from recoveryOS first
- Clones are APFS clones of a stopped VM's disk, shared until written

Files, by the XDG Base Directory spec: each VM's settings in `~/.config/trivm/<vm>.conf`, its
disks in `~/.local/share/trivm`, downloads in `~/.cache/trivm`, logs and sockets in
`~/.local/state/trivm`.

## 🤖 How it's made

trivm is built with AI agents following [agents.md](agents.md): I choose what to build, review the
changes and test them on real VMs. Before agents, I wrote software by hand for years
([macmon](https://github.com/vladkens/macmon), [twscrape](https://github.com/vladkens/twscrape),
[ecloop](https://github.com/vladkens/ecloop)).

## 🤝 Contributing

Pull requests are welcome, including ones made with agents: point yours at [agents.md](agents.md).

## 📝 License

Distributed under the [MIT License](LICENSE).
