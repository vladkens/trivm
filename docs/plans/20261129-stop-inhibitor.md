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

- [ ] 1. `stop`: `poweroff -i`, the command's failure read while waiting, the power button then;
  the lines while it waits.
- [ ] 2. The proof on a fresh `ubuntu-26.04-gnome`: the editor with unsaved text, main's `stop`
  and this one's timed, `start` after; a failing command.

## Checks

- `make check`, `make test`.
- On this Mac, a scratch VM: `exec 'desktop gnome-text-editor'`, text typed, `systemd-inhibit
  --list`, `time trivm stop`, `trivm start`, a shot read; sudo broken in the guest, then `stop`.
