Done: 2026-12-06

# Sharp Linux screens and the screen picked from the display

A Linux VM draws at 2x by default, as macOS does, and `create` picks a VM's screen from the Mac's main display, so `open`'s window shows it a pixel for a pixel: sharp text on Retina, no flags. Done when, on this Mac (a 4K display "like 1920×1080", the Dock shown), a Linux VM with no `screen` comes up at 1600×900 points on a 3200×1800 scanout with its desktop at scale 2, GTK and Qt apps both drawn at it, `shot` 1600×900 and `shot --full` 3200×1800 with sharp text, `ui` and `click --name` in points; each Linux desktop takes scale 1 and 2 from the config at `start`; and a real `create` writes the picked `screen` key.

## Decisions

- Linux takes `@1` and `@2`, and 2 when left out, as macOS: VZ's virtio-gpu gives Linux no density, so the scanout is the points times the scale in pixels and `start` sets the desktop's scale to the screen's. Widths a multiple of 8 pixels (CVT), so of 4 points at 2x. Windows stays at 1x, as #15 decided.
- The scale is set at each `start`, once the desktop is up, from the VM's config, not by the install's seed: clones and VMs made before follow a `screen` changed in the config, and a VM with no key, as all VMs made before, takes the new default 1600x900@2. Each desktop keeps the scale in its own settings, so a start at the same scale changes nothing; the first start at a new scale shows the old one for a moment.
- Xfce: `xsettings`' `/Gdk/WindowScalingFactor` (GTK at the scale), `/Gdk/UnscaledDPI` at 96 (or GTK's fonts double), `/Xft/DPI` at 96 times the scale (xfsettingsd puts it in X's resources, which Qt 6 and X's cursors take their scale from), and xfwm4's theme `Default-xhdpi` at 2x, `Default` at 1x, unless the person chose another. All at once, but Qt apps already running.
- GNOME: `org.gnome.desktop.interface scaling-factor`, which GNOME on X11 takes at once and on Wayland at the next login (mutter's default for a monitor with no saved config). On Wayland the monitor's scale now too, by `gdctl set` as a temporary setting: a persistent one has GNOME Shell revert it in 20 seconds unless someone clicks Keep Changes.
- Plasma on Wayland: `kscreen-doctor output.<name>.scale.<s>`, at once, kept in `kwinoutputconfig.json`, no confirmation.
- Plasma on X11 (`ubuntu-22.04`, Plasma 5.24): `kdeglobals`' `ScaleFactor` and `ScreenScaleFactors`, and `kcmfonts`' `forceFontDPI`, which only a login reads: `start` logs in again when it changed them, the old session gone first. plasmashell scales itself by the fonts' DPI, but a panel's thickness is kept in pixels: Plasma's script scales it by the new scale over the old before the session ends, so a VM's first login at 1x leaves no thin panel.
- Cinnamon: `org.cinnamon.desktop.interface scaling-factor`, which Muffin takes only at a login: `start` logs in again when Muffin's scale (`GetCurrentState`'s `legacy-ui-scaling-factor`) differs.
- Hyprland: `hyprctl keyword monitor ,preferred,auto,<s>` over the seed's scale 1, until Hyprland reads its config again (`hyprctl reload`); the seed stays as it is, as VMs made before have it.
- `ui` on X11: agent-desktop's frames (AT-SPI) are already in points for GTK 3 and Qt 6; X's own (`xwininfo`, `_NET_FRAME_EXTENTS`), which `click --name` matches windows with, are pixels, divided by the scale and cut as GDK cuts them. On Wayland all are in points.
- `create` without `--screen` picks the screen and writes it as the `screen` key, so the VM keeps its size whatever display starts it later: the display's scale (Windows at 1), and the largest of 1280x720, 1280x800, 1440x900, 1600x900, 1680x1050, 1920x1080 and 1920x1200 that `open`'s window shows unshrunk, of the display's shape (16:9 or 16:10, by its whole size) when one of that shape fits. No display (none from SSH with no session, off the main thread): the system's default, 1600x900@2, Windows 1920x1080. Not above 1920x1200: GNOME's llvmpipe already costs 3× 1x's on a drag at 3840×2160.
- `open`'s window shrinks the screen to fit the display's visible area less its title bar, not 90% of the visible area: with the Dock shown this Mac has 968 points of height, 871 at 90%, so 1600x900 was shown at 97%, blurred, and the pick would give 1280x720. One function, `Screen::fit`, for `open` and the pick.

## Tasks

- [x] 1. Linux `@2` and the 1600x900@2 default; `ui`'s X frames in points.
- [x] 2. The scale at `start` for Xfce, GNOME on X11 and Wayland, Cinnamon, Plasma on X11 and Wayland, Hyprland.
- [x] 3. The screen picked at `create`; `open`'s window to its room.
- [x] 4. Help and readme; unit tests for the parsing, the pick and the X frames.
- [x] 5. The proof on this Mac, each desktop, llvmpipe's cost measured.

## Checks

- `make check`, `make test`.
- Each desktop on this Mac, in folders of its own: started at 1x and 2x, shots read, `ui` and `click --name` where trivm supports them.

## Result

- Each desktop started at 1x and 2x from the config, shot (1600×900) and full shot (3200×1800, sharp at 2x) read: Xfce (`ubuntu-24.04`, and `fedora-45` at 2x), GNOME on Wayland (`ubuntu-26.04-gnome`), GNOME on X11 (`debian-13`), Cinnamon, Plasma on Wayland (`ubuntu-26.04-kde`), Plasma on X11 (`ubuntu-22.04`, its panel 44 pixels at 1x, 88 at 2x), Hyprland. `ui` and `click --name` at 2x on all but Plasma on X11, which `ui` doesn't support; Qt (Ladybird) at 2x on Xfce and Hyprland.
- A clone with no `screen` key comes up 1600x900@2. Real `create`s of `debian-13`, `ubuntu-24.04-cinnamon`, `ubuntu-22.04` and `fedora-45` printed `screen 1600x900@2, from the display` and wrote it.
- Start: the same as at 1x where the scale stays (Xfce 8–9 s, GNOME 17–18 s, Plasma on X11 11 s); a change adds a login on Cinnamon and Plasma on X11 (14–16 s).
- llvmpipe, guest CPU of 4 cores: idle 0–0.3% at either scale. Dragging a window: Xfce 1.5% at 1x and 2x; GNOME on Wayland 7% at 1920×1080, 15% at 3200×1800, 22% at 3840×2160.
- Not checked: Windows with a picked screen (unit-tested; 1600x900 on Windows proven in #15); a display at 1x or 16:10 for real (unit-tested); Hyprland's scale after `hyprctl reload`, which goes back to the seed's 1 until the next start.
