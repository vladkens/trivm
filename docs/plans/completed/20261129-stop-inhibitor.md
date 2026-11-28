Done: 2026-11-29

# stop past a shutdown inhibitor

On `ubuntu-26.04-gnome` with GNOME Text Editor holding unsaved text, `trivm stop` took 2 minutes and
ended in a kill: gnome-session holds a `shutdown` block inhibitor for it, and `sudo -n systemctl
poweroff` is refused ("Operation denied due to active block inhibitor"). `stop` threw the error
away and waited its full 120 s silently. Cinnamon once took 91 s, its daemons ignoring SIGTERM until
systemd's 90 s, with nothing said meanwhile. Done when, on a fresh `ubuntu-26.04-gnome` VM with the
editor holding unsaved text, `stop` takes seconds and `start` brings the VM back.

## Decisions

- `systemctl poweroff -i`: `stop` is the person's power-off, past the desktop's inhibitors, as a
  shutdown from the host would be; it ends the guest's apps, as the kill after 2 minutes did, but
  through systemd. `-i` is in every systemd trivm's systems have (22.04's 249 on), the short form
  of `--check-inhibitors=no` since 256.
- A failed shutdown command is acted on at once: its error is said, and the VM's power button is
  pressed, as for a guest whose SSH doesn't answer (macOS's Shut Down clicked), within the same 2
  minutes. ssh's own exit 255 isn't a failure: the guest going down may close the connection under
  it. Windows gets the power button anyway, so its command's result stays unread.
- A long stop is said: after 20 s that it waits, at most 2 minutes; at 2 minutes that it stops the
  VM at once.

## Tasks

- [x] 1. `stop`: `poweroff -i`, the command's failure read while waiting, the power button then;
  the lines while it waits.
- [x] 2. The proof on a fresh `ubuntu-26.04-gnome`: the editor with unsaved text, main's `stop`
  and this one's timed, `start` after; a failing command.

## Checks

- `make check`, `make test`.
- On this Mac, a scratch VM: `exec 'desktop gnome-text-editor'`, text typed, `systemd-inhibit
  --list`, `time trivm stop`, `trivm start`, a shot read; sudo broken in the guest, then `stop`.

## Result

On this Mac, a fresh scratch `ubuntu-26.04-gnome` (systemd 259) made by `create`:

- GNOME Text Editor started with `desktop` and text typed in it: gnome-session's `shutdown` block
  inhibitor, "user session inhibited", listed; `systemctl poweroff --check-inhibitors=yes` refused
  ("Operation inhibited by \"user\"", "Alternatively, ignore inhibitors ... with 'systemctl
  poweroff -i'").
- main's `stop`: 121 s, nothing said, then the kill. This branch's, the editor and text the same:
  3 s; `start` after it: up in 17 s, the desktop in the shot.
- sudo broken in the guest (cloud-init's sudoers file moved): `stop` said "gn: sudo -n systemctl
  poweroff -i failed (exit status: 1): sudo: interactive authentication is required; pressing its
  power button", and GNOME powered off by the button: 4 s.
- After the review (the command's error read as it comes), on a scratch `ubuntu-26.04-kde`: a
  `systemd-inhibit --what=shutdown --mode=block` held by the user, `stop` in 1 s, `start` after it
  in 8 s. sudo broken there: the failure said, the power button pressed, and Plasma put up its
  logout screen and waited, so "waiting for kde to shut down, stopped at once after 2 minutes"
  came at 20 s and "kde didn't shut down in 2 minutes; stopping it at once" at 120 s.
