## v0.2.0 – 2026-12-03

### Features

- Added `ubuntu-26.04-hyprland`, Ubuntu 26.04 with the Hyprland compositor on Wayland and its portal, logged in by itself; `ui` and `click --name` there take the windows from Hyprland (#30)
- Added `scroll` to turn the mouse wheel at a point on Windows and Linux, and the `insert` key on Windows (#34)

### Fixes

- Fixed `exec` hanging when the command left a program running in the guest, such as `wl-copy` serving the clipboard: it now returns when the command ends, with its exit code (#27)
- Fixed `exec` on Linux running outside the desktop's session: commands now get its environment (`WAYLAND_DISPLAY`, `XDG_SESSION_TYPE`, the session's D-Bus), so Wayland tools work and apps no longer fall back to X11 on Wayland (#28)
- Fixed `exec` on Windows failing when Defender flagged a command as a downloader, such as `echo Invoke-WebRequest https`: scripts are now passed through stdin, with no length limit (#31)
- Fixed macOS VMs reopening apps such as System Settings at the next login after `stop` (#32)
- Fixed dragging in GTK 3 apps such as Thunar, which scrolled the view instead, on new Linux VMs on X11 (#36)

**Full Changelog**: https://github.com/vladkens/trivm/compare/v0.1.0...v0.2.0

---

## v0.1.0 – 2026-12-02

### Features

- Added `trivm create`, which installs a system into a VM unattended and starts it: macOS 27, 26 and 15 and Linux on Virtualization.framework, Windows 11 on QEMU, each from its vendor's own images pinned by SHA-256 (#1, #3, #6)
- Added Linux with a desktop: Ubuntu 24.04 with Xfce, Ubuntu 22.04 with KDE Plasma, Debian 13 with GNOME, Fedora 45 with Xfce, Ubuntu 26.04 with GNOME or KDE on Wayland, and Ubuntu 24.04 with Linux Mint's Cinnamon (#1, #6, #13, #17)
- Added `start`, `stop`, `list`, `delete` and `open`: VMs run in the background, and `open` shows one in a window (#1, #19)
- Added `--cpus`, `--memory`, `--disk` and `--screen` to size a VM, its CPUs and memory checked against the Mac (#1, #10, #15, #20)
- Added `exec`, `ssh`, `cp` and `ip` over SSH, and `desktop <program>` to start a program on the guest's desktop rather than in SSH, its output logged in the guest (#1, #9, #23)
- Added `shot`, `click`, `move`, `type` and `key` to see and drive the screen from the host, `shot --full` at Retina pixels, and `key --down` and `--up` to hold keys (#1, #11, #15, #23)
- Added `ui` and `click --name`: the windows and buttons on the screen, tray menus too, listed and clicked by name on macOS, Linux on X11 and Wayland, and Windows; `--wait` waits for an app's window (#5, #12, #17, #23)
- Added `clone` and `run`: clones of a stopped VM made in a second, and a command run against a throwaway clone (#2)
- Added `os grant` and `os sip`: macOS permissions such as Accessibility, Screen Recording and Microphone given to an app with no clicks (#4)
- Added `mic`, a microphone in the guest fed from an audio file on the host (#16, #18)
- Added macOS guests that never lock or start a screen saver, their clones too (#14)
- Added installation with Homebrew: `brew install vladkens/tap/trivm` (#22)

**Full Changelog**: https://github.com/vladkens/trivm/commits/v0.1.0
