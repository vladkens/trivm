// Copyright (c) vladkens | MIT License | https://github.com/vladkens/trivm
//! The command line: trivm's commands and their arguments, parsed by hand, and the help.

use std::io;
use std::path::Path;

use crate::{bad, ssh};

/// `trivm help`: the commands, a line each, and the systems; a command's details are in `COMMANDS`.
pub const HELP: &str = concat!(
  "trivm ",
  env!("CARGO_PKG_VERSION"),
  ": macOS, Linux and Windows VMs for coding agents to test apps in

Usage: trivm <command> [args]

VMs:
  create <system>     install a system unattended and start it
  start <vm>          start in the background, wait for the desktop
  stop <vm>           shut down
  list                the VMs, their systems and states
  delete <vm>         stop and remove
  open <vm>           show the VM's window, to look or use the mouse
  clone <vm> <name>   a clone of a stopped VM to keep, made in a second
  run <vm> <cmd>...   run a command on the host with a throwaway clone
  os grant|sip <vm>   macOS: an app's permissions, SIP on or off
Commands and files, through SSH:
  exec <vm> <cmd>...  run a command in the guest, exit with its code
  ssh <vm>            an interactive shell
  cp <src> <dst>      copy files, <vm>:<path> on either side
  ip <vm>             the guest's address
The desktop:
  shot <vm> [file]    a PNG of the screen
  click <vm> <x> <y>  click at a point, or an element with --name <text>
  move <vm> <x> <y>   move the pointer there
  drag <vm> x y x y   drag from a point to another: a file, a window
  scroll <vm> x y n   turn the wheel there n notches down, -n up
  type <vm> <text>    type text (US layout)
  key <vm> <keys>     press keys together, e.g. enter, cmd+space
  mic <vm> [file]     play an audio file into the guest's microphone
  ui <vm>             the windows and their elements, a line each

Systems: macos-27 macos-26 macos-15 windows-11 debian-13 fedora-45 ubuntu-22.04
  ubuntu-24.04 ubuntu-24.04-cinnamon ubuntu-26.04-gnome ubuntu-26.04-kde
  ubuntu-26.04-hyprland
Details: trivm help <command>
Docs: ",
  env!("CARGO_PKG_REPOSITORY"),
  "\n"
);

/// Each command's help, for `trivm help <command>` and `trivm <command> --help`: its usage, then
/// what it does in full.
const COMMANDS: &[(&str, &str)] = &[
  (
    "create",
    "\
Usage: trivm create <system> [--name <vm>] [--cpus <n>] [--memory <GiB>]
         [--disk <GiB>] [--screen <w>x<h>[@<scale>]]

Install a system unattended and start it; systems: macos-27, macos-26,
macos-15, ubuntu-24.04, ubuntu-24.04-cinnamon (Linux Mint 22.3's desktop, built
at its first create), ubuntu-26.04-gnome, ubuntu-26.04-kde and
ubuntu-26.04-hyprland (on Wayland), ubuntu-22.04, debian-13, fedora-45,
windows-11 (needs brew install qemu swtpm wimlib).

--screen: its size in points, a shot's pixels, at 1 or 2 pixels each on macOS
and Linux, whose desktop start scales to it, 1 on Windows. Left out, the
largest of 1280x720, 1280x800, 1440x900, 1600x900, 1680x1050, 1920x1080 and
1920x1200 that open's window shows unshrunk on the Mac's main display, of its
shape when one fits, at its scale (Windows at 1); with no display, 1600x900@2,
Windows 1920x1080. Kept in the VM's settings.

Files, by the XDG Base Directory spec: each VM's settings in
~/.config/trivm/<vm>.conf (XDG_CONFIG_HOME; cpus, memory and screen are read at
each start), its disks in ~/.local/share/trivm (XDG_DATA_HOME), downloads in
~/.cache/trivm (XDG_CACHE_HOME), logs, locks and sockets in ~/.local/state/trivm
(XDG_STATE_HOME).
",
  ),
  (
    "start",
    "\
Usage: trivm start <vm>

Start the VM in the background and wait for its desktop, unlocked.
",
  ),
  (
    "stop",
    "\
Usage: trivm stop <vm> [--force]

Shut the VM down; --force stops it at once. On macOS no app reopens at the next
login, which macOS's own dialog would have.
",
  ),
  (
    "list",
    "\
Usage: trivm list

The VMs, their systems and states.
",
  ),
  (
    "delete",
    "\
Usage: trivm delete <vm>

Stop the VM and remove it: its settings, disks, logs and sockets (see trivm help
create); the downloads stay, for the next create.
",
  ),
  (
    "open",
    "\
Usage: trivm open <vm>

Show the VM's window, to look or use the mouse.
",
  ),
  (
    "clone",
    "\
Usage: trivm clone <vm> <name>

A clone of a stopped VM to keep, with its own address. A clone is made in a
second with APFS and shares the VM's disk until written.
",
  ),
  (
    "run",
    "\
Usage: trivm run <vm> [--] <cmd>...

Run a command on the host with a new clone of the stopped VM started and its
name in TRIVM_VM, then delete the clone; exit with the command's code. One
argument is a shell line, more are run as they are. A clone is made in a second
with APFS and shares the VM's disk until written.
",
  ),
  (
    "os grant",
    "\
Usage: trivm os grant <vm> <app> [<service>...]

Allow an app, by its path in the guest, the services, all by default:
accessibility, screen (recording), input (monitoring), microphone, audio
(system audio recording, a Core Audio process tap's); turns SIP off first if
it's on. A running app sees them once relaunched; macOS ties them to the build
that uses them first, so a rebuilt app needs them granted again.

On macOS only so far: not supported on Linux or Windows.
",
  ),
  (
    "os sip",
    "\
Usage: trivm os sip <vm> on|off

Turn System Integrity Protection on or off from recoveryOS, which trivm drives
(about a minute); the VM is up after.

On macOS only so far: not supported on Linux or Windows.
",
  ),
  (
    "exec",
    "\
Usage: trivm exec <vm> [--] <cmd>...

Run a command in the guest through SSH, exit with its code; one argument is a
shell line, more are passed as they are; on Windows PowerShell 5.1, which drops
a program's empty arguments and the double quotes in them. It returns when the
command ends, though a program it started holds its output (wl-copy serving
the clipboard), whose later output is lost.

On Linux the command runs in the desktop's session, once it is up: with the
environment the desktop gave the user's systemd (WAYLAND_DISPLAY or DISPLAY,
XDG_SESSION_TYPE, the session's D-Bus), as a program started on the desktop,
so wl-copy, gsettings or xdotool work and an app picks Wayland on Wayland.

In the command, `desktop <program> [args]` starts a program on the guest's
desktop; on macOS launchd starts it, so it has its own grants, not sshd's; on
Linux the user's systemd, so it is a Wayland app on Wayland; on Windows a
scheduled task, unelevated as Explorer starts it, or elevated when it asks for
more (an administrator's rights, UI Access as Narrator's). It returns once
the program runs, before its window is up (`ui --wait` waits). On macOS and
Linux its output goes to ~/desktop-logs/<file>.log in the guest, <file> the
program's file name: wavo-app.log, Wavo.app.log.

The guest's user is `user`, password `1234`, sudo without one (an administrator
on Windows).
",
  ),
  (
    "ssh",
    "\
Usage: trivm ssh <vm>

An interactive shell in the guest, through SSH. The guest's user is `user`,
password `1234`, sudo without one (an administrator on Windows).
",
  ),
  (
    "cp",
    "\
Usage: trivm cp <src> <dst>

Copy files through SSH, `<vm>:<path>` on either side, folders too.
",
  ),
  (
    "ip",
    "\
Usage: trivm ip <vm>

The guest's address.
",
  ),
  (
    "shot",
    "\
Usage: trivm shot <vm> [file] [--full]

A PNG of the screen, from the host, to `file` or a temporary file, its path
printed; --full at the display's own pixels, a shot's times the scale.
",
  ),
  (
    "click",
    "\
Usage: trivm click <vm> <x> <y> [--right] [--double]
       trivm click <vm> --name <text> [--app <name>] [--right] [--double]
         [--wait <secs>]

Click at a point in a shot's pixels, from the host.

With --name, click the element of that name, else of it in any case, else the
one whose name holds it, its window raised first, a tray menu's item through
D-Bus, its menu closed; --wait: until there is one, up to secs. The elements
are ui's, read by agent-desktop (see trivm help ui).
",
  ),
  (
    "move",
    "\
Usage: trivm move <vm> <x> <y>

Move the pointer to a point in a shot's pixels, from the host.
",
  ),
  (
    "drag",
    "\
Usage: trivm drag <vm> <x> <y> <x2> <y2>

Drag from a point to another in a shot's pixels, from the host, as a person
does: the left button pressed at x y, the pointer moved to x2 y2 in steps, held
there a moment for the target under it, then let go. A file dragged into
Finder or Explorer, a window by its title, a slider.
",
  ),
  (
    "scroll",
    "\
Usage: trivm scroll <vm> <x> <y> <n>

Turn the mouse wheel n notches, up to 100, at a point in a shot's pixels, from
the host: down, the content moving up, or up for a negative n; the pointer
moved there first, as the window under it takes the wheel. Not on macOS, which
takes no wheel from VZ's pointer: keys scroll there (pagedown, down).
",
  ),
  (
    "type",
    "\
Usage: trivm type <vm> <text>

Type text (US layout), from the host.
",
  ),
  (
    "key",
    "\
Usage: trivm key <vm> <keys> [--down|--up]

Press keys together, e.g. enter, cmd+space, ctrl+alt+t, from the host; --down
presses them and leaves them down, as for a hold-to-talk hotkey while `mic`
plays, until --up lets them go, a minute at most; a --down lets the keys of the
last one go first. insert, NVDA's key, is only on Windows: VZ's keyboard on
macOS and Linux has none.
",
  ),
  (
    "mic",
    "\
Usage: trivm mic <vm> [file]

Play an audio file (WAV, MP3, AAC, FLAC...) into the guest's microphone in real
time, return when played; with no file, only put it there, before the app
starts.

The microphone is the guest's default input, which trivm puts in the guest at
the first use (BlackHole on macOS, where an app records with `os grant`'s
microphone), fed from the host, never from the Mac's microphone. The guest's
sound goes to a speaker of its own, apart from the microphone, and plays
nowhere on the Mac: VZ's sound device on macOS, trivm-speaker on Linux, QEMU's
sound card on Windows. On macOS a process tap of every process hears the file
too, as its player is a process in the guest; a tap of the default output
doesn't.
",
  ),
  (
    "ui",
    "\
Usage: trivm ui <vm> [--app <name>] [--wait <secs>]

The visible windows, all apps' or one's (its name in any case, .exe optional on
Windows), and macOS's menu bar, with their elements, a line each: role, \"name\",
= \"value\", [states] and frame (x,y wxh in a shot's pixels); on Linux the tray's
icons too, their menus' items under them, with no frame. --wait: until the app
has a window (any app without --app), up to secs, as `desktop` returns before
it has one.

The elements are read by agent-desktop, which trivm puts in the guest at the
first use (on macOS with its Accessibility grant, which needs SIP off; on
Windows with Microsoft's Visual C++ runtime; on Wayland with the windows'
places from GNOME Shell or KWin; not on ubuntu-22.04).
",
  ),
];

/// The help `trivm help [<command>]` prints: trivm's, or a command's, `os`'s both.
pub fn help(cmd: Option<&str>) -> String {
  cmd.map_or(HELP.into(), command_help)
}

/// A command's help, both of `os`'s for `os`; empty for no command.
fn command_help(cmd: &str) -> String {
  let cmd = if cmd == "ls" { "list" } else { cmd };
  let ours = |x: &str| x == cmd || x.strip_prefix(cmd).is_some_and(|x| x.starts_with(' '));
  COMMANDS.iter().filter(|x| ours(x.0)).map(|x| x.1).collect::<Vec<_>>().join("\n")
}

/// `create`'s arguments, for its usage.
const CREATE: &str =
  "<system> [--name <vm>] [--cpus <n>] [--memory <GiB>] [--disk <GiB>] [--screen <w>x<h>[@<s>]]";

#[derive(Debug, PartialEq)]
pub enum Cmd {
  /// trivm's help, or a command's: `os grant`, both of `os`'s for `os`.
  Help(Option<String>),
  Version,
  Create {
    system: String,
    name: Option<String>,
    cpus: Option<u32>,
    memory: Option<u32>,
    disk: Option<u32>,
    screen: Option<String>,
  },
  Start {
    vm: String,
  },
  Stop {
    vm: String,
    force: bool,
  },
  List,
  Delete {
    vm: String,
  },
  Open {
    vm: String,
  },
  Exec {
    vm: String,
    cmd: Vec<String>,
  },
  Ssh {
    vm: String,
  },
  Cp {
    src: String,
    dst: String,
  },
  Ip {
    vm: String,
  },
  Shot {
    vm: String,
    file: Option<String>,
    full: bool,
  },
  Click {
    vm: String,
    x: f64,
    y: f64,
    right: bool,
    double: bool,
  },
  Move {
    vm: String,
    x: f64,
    y: f64,
  },
  Drag {
    vm: String,
    from: (f64, f64),
    to: (f64, f64),
  },
  Scroll {
    vm: String,
    x: f64,
    y: f64,
    /// Notches down, up when negative.
    n: i32,
  },
  Type {
    vm: String,
    text: String,
  },
  Key {
    vm: String,
    keys: String,
    /// `--down`, or `--up` as false: the keys only pressed, or only let go.
    hold: Option<bool>,
  },
  Mic {
    vm: String,
    file: Option<String>,
  },
  Ui {
    vm: String,
    app: Option<String>,
    /// Seconds to wait for a window.
    wait: Option<u32>,
  },
  ClickName {
    vm: String,
    name: String,
    app: Option<String>,
    right: bool,
    double: bool,
    /// Seconds to wait for the element.
    wait: Option<u32>,
  },
  Clone {
    vm: String,
    name: String,
  },
  Run {
    vm: String,
    cmd: Vec<String>,
  },
  /// `os sip`.
  Sip {
    vm: String,
    on: bool,
  },
  /// `os grant`.
  Grant {
    vm: String,
    app: String,
    services: Vec<String>,
  },
  /// The process that runs a VM, started by `start`; macOS's from recoveryOS for `os sip`.
  Serve {
    vm: String,
    recovery: bool,
  },
  /// The process that deletes a `run`'s clone if `run` ends without doing it.
  Reap,
  /// The process beside a Windows VM's QEMU that feeds its microphone, started with QEMU.
  Listen {
    vm: String,
  },
  /// The process that lets the keys of `key --down` go after a minute, the hold's end time its id.
  Unhold {
    vm: String,
    at: u128,
  },
}

pub fn parse(args: impl IntoIterator<Item = String>) -> io::Result<Cmd> {
  let mut args = args.into_iter();
  let Some(cmd) = args.next() else { return Ok(Cmd::Help(None)) };
  let rest: Vec<String> = args.collect();

  // `help <command>`, a command of two words too: `help os grant`.
  let help = |x: &str| ["help", "-h", "--help"].contains(&x);
  if help(&cmd) {
    let topic: Vec<_> = rest.into_iter().filter(|x| !help(x)).collect();
    if topic.is_empty() {
      return Ok(Cmd::Help(None));
    }

    let topic = topic.join(" ");
    return match command_help(&topic).is_empty() {
      true => Err(bad(format!("unknown command {topic}; see trivm help"))),
      false => Ok(Cmd::Help(Some(topic))),
    };
  }

  // `os` holds the guest system's own integrations, each a command of its own: `os grant`.
  let (cmd, rest) = match rest.split_first() {
    Some((sub, rest)) if cmd == "os" && !sub.starts_with('-') => {
      (format!("os {sub}"), rest.to_vec())
    }
    _ => (cmd, rest),
  };

  // These take any text, dashes included, so only a first argument asks for help: `exec --help`
  // is help, `exec <vm> ls --help` runs `ls --help`.
  let flag_help = |x: &str| x == "-h" || x == "--help";
  if ["exec", "run", "type"].contains(&cmd.as_str()) && rest.first().is_some_and(|x| flag_help(x)) {
    return Ok(Cmd::Help(Some(cmd)));
  }

  if cmd == "exec" || cmd == "run" {
    let mut rest = rest.into_iter();
    let vm = rest.next().ok_or_else(|| bad(format!("{cmd}: no VM given")))?;
    let mut line: Vec<String> = rest.collect();
    if line.first().is_some_and(|x| x == "--") {
      line.remove(0);
    }

    if line.is_empty() {
      return Err(bad(format!("{cmd}: no command given")));
    }

    return Ok(match cmd.as_str() {
      "exec" => Cmd::Exec { vm, cmd: line },
      _ => Cmd::Run { vm, cmd: line },
    });
  }

  let mut pos = Vec::new();
  let mut flags = Vec::new();
  let mut it = rest.into_iter();
  while let Some(x) = it.next() {
    match x.as_str() {
      // `type` takes any text, dashes included.
      _ if cmd == "type" => pos.push(x),
      "--name" | "--app" | "--cpus" | "--memory" | "--disk" | "--screen" | "--wait" => {
        let value = it.next().ok_or_else(|| bad(format!("{x}: no value given")))?;
        flags.push((x, Some(value)));
      }
      "--force" | "--right" | "--double" | "--full" | "--recovery" | "--down" | "--up" | "-h"
      | "--help" => flags.push((x, None)),
      _ if x.starts_with("--") => return Err(bad(format!("unknown flag {x}"))),
      _ => pos.push(x),
    }
  }

  // A command's own help, trivm's for one with none, such as `version`.
  if flags.iter().any(|(x, _)| flag_help(x)) {
    return Ok(Cmd::Help((!command_help(&cmd).is_empty()).then_some(cmd)));
  }

  let flag = |name: &str| flags.iter().any(|(x, _)| x == name);
  let value = |name: &str| flags.iter().find(|(x, _)| x == name).and_then(|(_, v)| v.clone());
  let number = |name: &str| -> io::Result<Option<u32>> {
    let Some(x) = value(name) else { return Ok(None) };
    x.parse().map(Some).map_err(|_| bad(format!("{name}: not a number: {x}")))
  };
  let coord = |x: &str| -> io::Result<f64> {
    x.parse().ok().filter(|x: &f64| *x >= 0.0).ok_or_else(|| bad(format!("not a point: {x}")))
  };

  let want = |n: usize, usage: &str| -> io::Result<()> {
    match pos.len() == n {
      true => Ok(()),
      false => Err(bad(format!("usage: trivm {cmd} {usage}"))),
    }
  };

  let cmd = match cmd.as_str() {
    "-V" | "--version" | "version" => Cmd::Version,
    "create" => {
      want(1, CREATE)?;
      Cmd::Create {
        system: pos[0].clone(),
        name: value("--name"),
        cpus: number("--cpus")?,
        memory: number("--memory")?,
        disk: number("--disk")?,
        screen: value("--screen"),
      }
    }
    "start" | "stop" | "delete" | "open" | "ssh" | "ip" | "_run" | "_mic" => {
      want(1, if cmd == "stop" { "<vm> [--force]" } else { "<vm>" })?;
      let vm = pos[0].clone();
      match cmd.as_str() {
        "start" => Cmd::Start { vm },
        "stop" => Cmd::Stop { vm, force: flag("--force") },
        "delete" => Cmd::Delete { vm },
        "open" => Cmd::Open { vm },
        "ssh" => Cmd::Ssh { vm },
        "ip" => Cmd::Ip { vm },
        "_mic" => Cmd::Listen { vm },
        _ => Cmd::Serve { vm, recovery: flag("--recovery") },
      }
    }

    "list" | "ls" => Cmd::List,
    "_reap" => Cmd::Reap,
    "clone" => {
      want(2, "<vm> <name>")?;
      Cmd::Clone { vm: pos[0].clone(), name: pos[1].clone() }
    }
    "os" => return Err(bad("usage: trivm os grant|sip <vm> ...; see trivm help os")),
    "os grant" => match pos.len() {
      2.. => Cmd::Grant { vm: pos[0].clone(), app: pos[1].clone(), services: pos[2..].to_vec() },
      _ => return Err(bad("usage: trivm os grant <vm> <app> [<service>...]")),
    },
    "os sip" => {
      want(2, "<vm> on|off")?;
      let on = match pos[1].as_str() {
        "on" => true,
        "off" => false,
        _ => return Err(bad("usage: trivm os sip <vm> on|off")),
      };

      Cmd::Sip { vm: pos[0].clone(), on }
    }
    "cp" => {
      want(2, "<src> <dst>")?;
      if !pos.iter().any(|x| ssh::vm_path(x).is_some()) {
        return Err(bad("cp: neither side is a VM's; name one as <vm>:<path>"));
      }

      Cmd::Cp { src: pos[0].clone(), dst: pos[1].clone() }
    }
    "shot" => match pos.len() {
      1 | 2 => {
        let file = pos.get(1).cloned();
        let png =
          |x: &String| Path::new(x).extension().is_some_and(|x| x.eq_ignore_ascii_case("png"));
        if file.as_ref().is_some_and(|x| !png(x)) {
          return Err(bad("shot: a shot is a PNG; name its file .png"));
        }

        Cmd::Shot { vm: pos[0].clone(), file, full: flag("--full") }
      }
      _ => return Err(bad("usage: trivm shot <vm> [file] [--full]")),
    },

    "click" if value("--name").is_some() => {
      want(1, "<vm> --name <text> [--app <name>] [--right] [--double] [--wait <secs>]")?;
      let name = value("--name").unwrap_or_default();
      if name.trim().is_empty() {
        return Err(bad("--name: an empty name"));
      }

      Cmd::ClickName {
        vm: pos[0].clone(),
        name,
        app: value("--app"),
        right: flag("--right"),
        double: flag("--double"),
        wait: number("--wait")?,
      }
    }
    "click" => {
      want(3, "<vm> <x> <y> [--right] [--double]")?;
      let (x, y) = (coord(&pos[1])?, coord(&pos[2])?);
      Cmd::Click { vm: pos[0].clone(), x, y, right: flag("--right"), double: flag("--double") }
    }
    "move" => {
      want(3, "<vm> <x> <y>")?;
      Cmd::Move { vm: pos[0].clone(), x: coord(&pos[1])?, y: coord(&pos[2])? }
    }

    "drag" => {
      want(5, "<vm> <x> <y> <x2> <y2>")?;
      let (from, to) = ((coord(&pos[1])?, coord(&pos[2])?), (coord(&pos[3])?, coord(&pos[4])?));
      Cmd::Drag { vm: pos[0].clone(), from, to }
    }
    "scroll" => {
      want(4, "<vm> <x> <y> <n>")?;
      let n = pos[3].parse().ok().filter(|x: &i32| *x != 0 && x.abs() <= 100);
      let n = n.ok_or_else(|| bad(format!("not 1 to 100 notches, or -1 to -100: {}", pos[3])))?;
      Cmd::Scroll { vm: pos[0].clone(), x: coord(&pos[1])?, y: coord(&pos[2])?, n }
    }

    "type" => {
      want(2, "<vm> <text>")?;
      Cmd::Type { vm: pos[0].clone(), text: pos[1].clone() }
    }
    "key" => {
      want(2, "<vm> <keys> [--down|--up]")?;
      let hold = match (flag("--down"), flag("--up")) {
        (true, true) => return Err(bad("key: --down or --up, not both")),
        (down, up) => (down || up).then_some(down),
      };

      Cmd::Key { vm: pos[0].clone(), keys: pos[1].clone(), hold }
    }
    "_keys" => {
      want(2, "<vm> <at>")?;
      let at = pos[1].parse().map_err(|_| bad(format!("not a time: {}", pos[1])))?;
      Cmd::Unhold { vm: pos[0].clone(), at }
    }
    "mic" => match pos.len() {
      1 | 2 => Cmd::Mic { vm: pos[0].clone(), file: pos.get(1).cloned() },
      _ => return Err(bad("usage: trivm mic <vm> [file]")),
    },
    "ui" => {
      want(1, "<vm> [--app <name>] [--wait <secs>]")?;
      Cmd::Ui { vm: pos[0].clone(), app: value("--app"), wait: number("--wait")? }
    }
    _ => return Err(bad(format!("unknown command {cmd}; see trivm help"))),
  };

  Ok(cmd)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn args(x: &str) -> io::Result<Cmd> {
    parse(x.split(' ').filter(|x| !x.is_empty()).map(String::from))
  }

  #[test]
  fn commands() {
    assert_eq!(args("list").unwrap(), Cmd::List);

    assert_eq!(args("stop a --force").unwrap(), Cmd::Stop { vm: "a".into(), force: true });
    assert_eq!(
      args("create macos-27 --name m --disk 80 --screen 1152x720@2").unwrap(),
      Cmd::Create {
        system: "macos-27".into(),
        name: Some("m".into()),
        cpus: None,
        memory: None,
        disk: Some(80),
        screen: Some("1152x720@2".into()),
      }
    );
    assert!(args("create windows-11 --iso /x/w.iso").is_err());

    assert_eq!(
      args("click a 10 20.5 --double").unwrap(),
      Cmd::Click { vm: "a".into(), x: 10.0, y: 20.5, right: false, double: true }
    );
    assert_eq!(
      args("drag a 1 2 30 40.5").unwrap(),
      Cmd::Drag { vm: "a".into(), from: (1.0, 2.0), to: (30.0, 40.5) }
    );
    assert!(args("drag a 1 2 30").is_err() && args("drag a 1 2 -3 4").is_err());
    assert_eq!(
      args("scroll a 1 2 -3").unwrap(),
      Cmd::Scroll { vm: "a".into(), x: 1.0, y: 2.0, n: -3 }
    );
    assert!(args("scroll a 1 2 0").is_err() && args("scroll a 1 2 x").is_err());
    assert!(args("scroll a 1 2 101").is_err() && args("scroll a 1 2 -100").is_ok());

    assert_eq!(args("shot a").unwrap(), Cmd::Shot { vm: "a".into(), file: None, full: false });
    assert_eq!(
      args("shot a x.png --full").unwrap(),
      Cmd::Shot { vm: "a".into(), file: Some("x.png".into()), full: true }
    );
    assert_eq!(args("mic a").unwrap(), Cmd::Mic { vm: "a".into(), file: None });
    assert_eq!(
      args("mic a hello.m4a").unwrap(),
      Cmd::Mic { vm: "a".into(), file: Some("hello.m4a".into()) }
    );
    assert!(args("mic a b c").is_err());

    assert_eq!(args("ui a").unwrap(), Cmd::Ui { vm: "a".into(), app: None, wait: None });
    assert_eq!(
      args("ui a --app Wavo --wait 20").unwrap(),
      Cmd::Ui { vm: "a".into(), app: Some("Wavo".into()), wait: Some(20) }
    );
    assert_eq!(
      args("click a --name Models --double").unwrap(),
      Cmd::ClickName {
        vm: "a".into(),
        name: "Models".into(),
        app: None,
        right: false,
        double: true,
        wait: None,
      }
    );
    assert_eq!(
      args("click a --app Wavo --name General --wait 5").unwrap(),
      Cmd::ClickName {
        vm: "a".into(),
        name: "General".into(),
        app: Some("Wavo".into()),
        right: false,
        double: false,
        wait: Some(5),
      }
    );

    assert_eq!(args("cp a:/x .").unwrap(), Cmd::Cp { src: "a:/x".into(), dst: ".".into() });
    assert_eq!(args("clone a b").unwrap(), Cmd::Clone { vm: "a".into(), name: "b".into() });

    assert_eq!(args("os sip a off").unwrap(), Cmd::Sip { vm: "a".into(), on: false });
    assert_eq!(args("os sip a on").unwrap(), Cmd::Sip { vm: "a".into(), on: true });
    assert_eq!(
      args("os grant a /x").unwrap(),
      Cmd::Grant { vm: "a".into(), app: "/x".into(), services: vec![] }
    );
    let services = vec!["screen".into(), "input".into()];
    assert_eq!(
      args("os grant a /x screen input").unwrap(),
      Cmd::Grant { vm: "a".into(), app: "/x".into(), services }
    );
    assert_eq!(args("_run a").unwrap(), Cmd::Serve { vm: "a".into(), recovery: false });
    assert_eq!(args("_run a --recovery").unwrap(), Cmd::Serve { vm: "a".into(), recovery: true });
    assert_eq!(args("_mic a").unwrap(), Cmd::Listen { vm: "a".into() });

    let key = |keys: &str, hold| Cmd::Key { vm: "a".into(), keys: keys.into(), hold };
    assert_eq!(args("key a ctrl+c").unwrap(), key("ctrl+c", None));
    assert_eq!(args("key a ctrl+alt+space --down").unwrap(), key("ctrl+alt+space", Some(true)));
    assert_eq!(args("key a --up ctrl+alt+space").unwrap(), key("ctrl+alt+space", Some(false)));
    assert_eq!(
      args("_keys a 1764000000000").unwrap(),
      Cmd::Unhold { vm: "a".into(), at: 1764000000000 }
    );

    assert_eq!(args("type a --x").unwrap(), Cmd::Type { vm: "a".into(), text: "--x".into() });
    assert_eq!(args("type a --help").unwrap(), Cmd::Type { vm: "a".into(), text: "--help".into() });
  }

  #[test]
  fn help_args() {
    let help = |x: &str| Cmd::Help(Some(x.into()));
    for x in ["", "help", "-h", "--help", "help --help", "help help"] {
      assert_eq!(args(x).unwrap(), Cmd::Help(None), "{x}");
    }

    assert_eq!(args("help ui").unwrap(), help("ui"));
    assert_eq!(args("ui --help").unwrap(), help("ui"));
    assert_eq!(args("start a --help").unwrap(), help("start"));
    assert_eq!(args("click a --name x -h").unwrap(), help("click"));
    assert_eq!(args("help os").unwrap(), help("os"));
    assert_eq!(args("os --help").unwrap(), help("os"));
    assert_eq!(args("help os grant").unwrap(), help("os grant"));
    assert_eq!(args("os grant --help").unwrap(), help("os grant"));
    assert_eq!(args("version --help").unwrap(), Cmd::Help(None));

    // These take dashes as text, so only a first argument asks for help.
    assert_eq!(args("exec --help").unwrap(), help("exec"));
    assert_eq!(args("run -h").unwrap(), help("run"));
    assert_eq!(args("type --help").unwrap(), help("type"));
    let exec = Cmd::Exec { vm: "a".into(), cmd: vec!["ls".into(), "--help".into()] };
    assert_eq!(args("exec a ls --help").unwrap(), exec);
    assert_eq!(args("type a --help").unwrap(), Cmd::Type { vm: "a".into(), text: "--help".into() });

    assert_eq!(args("help foo").unwrap_err().to_string(), "unknown command foo; see trivm help");
    assert!(args("help os what").is_err() && args("help _run").is_err());
    let err = args("os").unwrap_err().to_string();
    assert_eq!(err, "usage: trivm os grant|sip <vm> ...; see trivm help os");
  }

  #[test]
  fn help_text() {
    // Each command's help is its usage and its details; `os` is both of its commands'.
    for (cmd, text) in COMMANDS {
      assert!(text.starts_with(&format!("Usage: trivm {cmd}")), "{cmd}");
      assert_eq!(args(&format!("{cmd} --help")).unwrap(), Cmd::Help(Some(cmd.to_string())));
      assert_eq!(help(Some(cmd)), *text);

      let word = cmd.split(' ').next().unwrap();
      assert!(HELP.contains(&format!("\n  {word} ")), "{cmd} in trivm help");
    }

    let os = help(Some("os"));
    assert!(os.contains("Usage: trivm os grant ") && os.contains("Usage: trivm os sip "));
    assert_eq!(help(Some("ls")), help(Some("list")));
    assert_eq!(help(None), HELP);
    assert!(HELP.starts_with(&format!("trivm {}: ", env!("CARGO_PKG_VERSION"))));

    // A terminal of 80 columns shows each line whole.
    for x in HELP.lines().chain(COMMANDS.iter().flat_map(|x| x.1.lines())) {
      assert!(x.chars().count() <= 80, "wider than 80 columns: {x}");
    }
  }

  #[test]
  fn exec() {
    let cmd = |x: &[&str]| x.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(
      args("exec a -- ls -la").unwrap(),
      Cmd::Exec { vm: "a".into(), cmd: cmd(&["ls", "-la"]) }
    );
    assert_eq!(
      args("exec a uname --all").unwrap(),
      Cmd::Exec { vm: "a".into(), cmd: cmd(&["uname", "--all"]) }
    );
    assert!(args("exec a --").is_err());
    assert!(args("exec").is_err());

    assert_eq!(
      args("run a -- ./test.sh --fast").unwrap(),
      Cmd::Run { vm: "a".into(), cmd: cmd(&["./test.sh", "--fast"]) }
    );
    assert_eq!(args("run a make").unwrap(), Cmd::Run { vm: "a".into(), cmd: cmd(&["make"]) });
    assert!(args("run a").is_err());
    assert!(args("run").is_err());
  }

  #[test]
  fn errors() {
    assert!(args("start").is_err());
    assert!(args("start a b").is_err());
    assert!(args("clone a").is_err());
    assert!(args("create x --cpus many").is_err());
    assert!(args("click a -1 2").is_err());

    assert!(args("click a 1 2 --name x").is_err());
    assert!(args("click a --name").is_err());
    let click = |name: &str| parse(["click", "a", "--name", name].map(String::from));
    assert_eq!(click("").unwrap_err().to_string(), "--name: an empty name");
    assert!(click(" ").is_err() && click(" x").is_ok());

    assert!(args("ui").is_err());
    assert!(args("ui a --app").is_err());
    assert!(args("ui a --wait soon").is_err());
    assert!(args("start a --what").is_err());
    assert!(args("frobnicate").is_err());

    let err = args("key a x --down --up").unwrap_err().to_string();
    assert_eq!(err, "key: --down or --up, not both");
    assert!(args("key a --down").is_err() && args("_keys a soon").is_err());

    assert_eq!(args("stop").unwrap_err().to_string(), "usage: trivm stop <vm> [--force]");
    assert_eq!(args("start").unwrap_err().to_string(), "usage: trivm start <vm>");

    // A shot is a PNG, its file named so; a copy needs a VM on one side.
    assert!(args("shot a x.jpg").is_err() && args("shot a x").is_err());
    assert!(args("shot a x.PNG").is_ok());
    let err = "cp: neither side is a VM's; name one as <vm>:<path>";
    assert_eq!(args("cp a b").unwrap_err().to_string(), err);
    assert!(args("cp ./a:b /c:d").is_err() && args("cp a b:").is_ok());
  }

  #[test]
  fn os() {
    assert!(args("os sip a").is_err());
    assert!(args("os sip a no").is_err());
    assert!(args("os grant a").is_err());
    assert_eq!(args("os sip a").unwrap_err().to_string(), "usage: trivm os sip <vm> on|off");
    assert!(args("os").is_err());
    assert!(args("os what a").is_err());

    // No longer commands of their own.
    assert!(args("sip a off").is_err());
    assert!(args("grant a /x").is_err());
  }
}
