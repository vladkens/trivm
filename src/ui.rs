// Copyright (c) vladkens | MIT License | https://github.com/vladkens/trivm
//! The guest's desktop as named elements: agent-desktop, which trivm puts in the guest, reads its
//! windows' accessibility trees (AX on macOS, AT-SPI on Linux, UI Automation on Windows); `ui`
//! prints them a line an element, with its role, name and frame in a shot's pixels, and
//! `click --name` clicks one. On Wayland the compositor says where the windows are: trivm's GNOME
//! Shell extension, a KWin script. Linux's tray icons and their menus come from D-Bus.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::io::Write;
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{fmt, fs, io, mem, thread};

use crate::system::Desktop;
use crate::vm::{Os, Screen, Vm};
use crate::{bad, permissions, run, ssh, system, windows};

/// agent-desktop (vercel-labs/agent-desktop, Apache-2.0): its release's arm64 archives.
const VERSION: &str = "1.3.1";
const MACOS: (&str, &str) = (
  "https://github.com/vercel-labs/agent-desktop/releases/download/v1.3.1/agent-desktop-v1.3.1-aarch64-apple-darwin.tar.gz",
  "9b7b7cfc74892eab46c2c85d6cb7dc4863bf8dab0a222cfcfb8ae4604c69c86c",
);
const LINUX: (&str, &str) = (
  "https://github.com/vercel-labs/agent-desktop/releases/download/v1.3.1/agent-desktop-v1.3.1-aarch64-unknown-linux-gnu.tar.gz",
  "438990a703fbeb19775596c341c3701435e80adbfa1b2f64b82ff17567d5573b",
);
const WINDOWS: (&str, &str) = (
  "https://github.com/vercel-labs/agent-desktop/releases/download/v1.3.1/agent-desktop-v1.3.1-aarch64-pc-windows-msvc.tar.gz",
  "805f1f61890f9983fceaf38cda94a37a049c379435d65607db5cedd22c8ef97b",
);

/// The Visual C++ runtime that agent-desktop's Windows build links to, which Windows doesn't
/// have: Microsoft's installer for arm64, 14.52.37029, its cache name, URL and SHA-256.
const VC_REDIST: (&str, &str, &str) = (
  "vc_redist-14.52.37029.arm64.exe",
  "https://download.visualstudio.microsoft.com/download/pr/78d061c5-9ef3-42ab-98ed-3309d1095dc4/3C81BCF5B06156858362400D7066F65ECE38E8ACCB5E687FC65BEF5735F31FFC/VC_redist.arm64.exe",
  "3c81bcf5b06156858362400d7066f65ece38e8accb5e687fc65bef5735f31ffc",
);

/// Where agent-desktop is in the guest.
const BIN: &str = "/usr/local/bin/agent-desktop";
const WINDOWS_BIN: &str = r"C:\Program Files\agent-desktop\agent-desktop.exe";

/// How deep a window's tree is read, in agent-desktop's levels, which skip nameless wrappers.
const DEPTH: u32 = 30;

/// Exits 3 unless agent-desktop `$1` is in the guest.
const HAS: &str = r#"case "$(/usr/local/bin/agent-desktop version 2>/dev/null)" in
  *"\"version\":\"$1\""*) ;;
  *) exit 3 ;;
esac
"#;

/// Exits 4 unless TCC's database allows agent-desktop Accessibility, which root reads with SIP on
/// too. Run without it, it would have macOS put up its prompt to allow it on the guest's screen
/// at its first call to AX.
const ALLOWED: &str = r#"tcc='/Library/Application Support/com.apple.TCC/TCC.db'
q="SELECT auth_value FROM access WHERE service = 'kTCCServiceAccessibility' AND client = '/usr/local/bin/agent-desktop'"
[ "$(sudo -n sqlite3 "$tcc" "$q" 2>/dev/null)" = 2 ] || exit 4
"#;

/// Runs agent-desktop with `$2`, its arguments as a plist's `<string>`s, as a launchd job in the
/// user's GUI session: TCC holds a process started over SSH to sshd-keygen-wrapper's grants, a
/// job to its own. Prints its output once it exits, or after a minute, when it is stopped.
const MACOS_RUN: &str = r#"set -e
job=trivm.ui.$$
d=$(mktemp -d)
cat > "$d/job.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>$job</string>
<key>ProgramArguments</key><array><string>/usr/local/bin/agent-desktop</string>$2</array>
<key>StandardOutPath</key><string>$d/out</string>
<key>RunAtLoad</key><true/>
</dict></plist>
EOF
launchctl bootstrap gui/$(id -u) "$d/job.plist"
n=0
until launchctl print gui/$(id -u)/$job | grep -Eq 'last exit code = -?[0-9]'; do
  n=$((n + 1))
  [ $n -lt 1200 ] || break
  sleep 0.05
done
launchctl bootout gui/$(id -u)/$job
cat "$d/out"
rm -rf "$d"
"#;

/// Runs agent-desktop, `$exe`, by the batch file's line on stdin in the desktop's session as
/// `desktop` runs a program, in a console with no window to take the focus; prints its output once
/// it exits, failing after a minute. Exits 3 unless it is `$version`.
const WINDOWS_RUN: &str = r#"if ("$(& $exe version 2>$null)" -notlike "*`"version`":`"$version`"*") { exit 3 }
$dir = (New-Item -ItemType Directory "$env:TEMP\trivm-ui-$([guid]::NewGuid())").FullName
# cmd reads a batch file in the console's code page: UTF-8 after `chcp`.
$line = [Console]::In.ReadToEnd().TrimEnd()
[IO.File]::WriteAllText("$dir\run.cmd", "@chcp 65001 >nul`r`n@$line >out 2>err`r`n@echo.>done`r`n")
$run = New-ScheduledTaskAction -Execute "$env:windir\System32\conhost.exe" `
  -Argument '--headless cmd.exe /d /v:off /c run.cmd' -WorkingDirectory $dir
$user = New-ScheduledTaskPrincipal -UserId $env:USERNAME -LogonType Interactive -RunLevel Highest
$set = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit 0
$name = "trivm-ui-$([guid]::NewGuid())"
Register-ScheduledTask -TaskName $name -Action $run -Principal $user -Settings $set | Out-Null
try {
  Start-ScheduledTask -TaskName $name
  for ($i = 0; $i -lt 600 -and -not (Test-Path "$dir\done"); $i++) { Start-Sleep -Milliseconds 100 }
  if (-not (Test-Path "$dir\done")) {
    Stop-ScheduledTask -TaskName $name
    throw 'agent-desktop ran for a minute; stopped'
  }
  [Console]::Error.Write([IO.File]::ReadAllText("$dir\err"))
  [Console]::Out.Write([IO.File]::ReadAllText("$dir\out"))
} finally {
  Unregister-ScheduledTask -TaskName $name -Confirm:$false
  Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
}
"#;

/// Prints X's active window, then the windows shown on the screen, top to bottom, popups too:
/// `window <id> <x> <y> <width> <height>`, a client's in a window manager's frame, then the frame
/// around it, GTK's shadow inside it, the window it's for and its title, as `xprop` prints them.
const STACK: &str = r#"set -e
for x in xprop xwininfo; do
  command -v $x >/dev/null || { echo "click --name needs $x in the guest" >&2; exit 1; }
done
xprop -root -notype _NET_ACTIVE_WINDOW
frames=$(for id in $(xprop -root _NET_CLIENT_LIST_STACKING | sed 's/.*# //; s/,/ /g'); do
  echo "$(xwininfo -id "$id" -tree | awk '/Parent window id/ { print $4 }') $id"
done)
for top in $(xwininfo -root -children | awk '$1 ~ /^0x/ { print $1 }'); do
  id=$(echo "$frames" | awk -v top="$top" '$1 == top { print $2 }')
  id=${id:-$top}
  g=$(xwininfo -id "$id" | awk '/Absolute upper-left X/ { x = $NF } /Absolute upper-left Y/ { y = $NF }
    /Width:/ { w = $NF } /Height:/ { h = $NF } /IsViewable/ { print x, y, w, h }')
  [ -n "$g" ] || continue
  echo "window $id $g"
  xprop -id "$id" -notype _NET_FRAME_EXTENTS _GTK_FRAME_EXTENTS WM_TRANSIENT_FOR _NET_WM_NAME || true
done
"#;

/// agent-desktop's session on Wayland, the desktop's, which the user's systemd has: over SSH it
/// would take X11's, and tell no window from Xwayland's.
const WAYLAND_ENV: &str =
  "export $(systemctl --user show-environment | grep -E '^(WAYLAND_DISPLAY|XDG_SESSION_TYPE)=')\n";

/// Prints the `inner` of each refmap of agent-desktop's snapshots `$@`, its own files, as a JSON
/// array: GTK 4 on Wayland gives an element's frame in its window's coordinates only, which
/// agent-desktop keeps there and leaves out of the snapshot.
const REFMAPS: &str = r#"printf '['
sep=
for id; do
  printf '%s' "$sep"
  cat ~/.agent-desktop/snapshots/"$id"/refmap.json 2>/dev/null || printf null
  sep=,
done
printf ']'
"#;

/// Prints the tray's icons, the StatusNotifierItems Xfce's and KDE's panels, Cinnamon and GNOME's
/// AppIndicator extension show, as a JSON array: each one's service, menu, process name, title and
/// its DBusMenu's layout, the menu told it opens first. Names and paths have no space or quote.
const TRAY: &str = r#"w='org.kde.StatusNotifierWatcher /StatusNotifierWatcher org.kde.StatusNotifierWatcher'
i=org.kde.StatusNotifierItem
d='org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus'
printf '['
sep=
for x in $(busctl --user get-property $w RegisteredStatusNotifierItems 2>/dev/null | cut -d' ' -f3- | tr -d '"'); do
  case $x in
    */*) s=${x%%/*} p=/${x#*/} ;;
    *) s=$x p=/StatusNotifierItem ;;
  esac
  m=$(busctl --user get-property "$s" "$p" $i Menu 2>/dev/null | cut -d' ' -f2 | tr -d '"')
  [ -n "$m" ] || continue
  pid=$(busctl --user call $d GetConnectionUnixProcessID s "$s" 2>/dev/null | cut -d' ' -f2)
  app=$(tr '\0' '\n' </proc/"$pid"/cmdline 2>/dev/null | head -n 1 | tr -d '"\\')
  app=${app##*/}
  busctl --user call "$s" "$m" com.canonical.dbusmenu AboutToShow i 0 >/dev/null 2>&1
  t=$(busctl --user --json=short get-property "$s" "$p" $i Title 2>/dev/null) || t=null
  l=$(busctl --user --json=short call "$s" "$m" com.canonical.dbusmenu GetLayout iias -- 0 -1 0) || continue
  printf '%s{"service":"%s","menu":"%s","app":"%s","title":%s,"layout":%s}' "$sep" "$s" "$m" "$app" "$t" "$l"
  sep=,
done
printf ']'
"#;

/// Runs the KWin script `$1` and prints what it logs after the mark `$2`, waiting up to 5 s for it:
/// KWin's scripts have no output on D-Bus, and `console.info` goes to the journal.
const KWIN: &str = r#"set -e
f=$(mktemp --suffix=.js)
printf '%s' "$1" > "$f"
t=$(date +%s.%N)
id=$(busctl --user call org.kde.KWin /Scripting org.kde.kwin.Scripting loadScript ss "$f" "$2" | cut -d' ' -f2)
busctl --user call org.kde.KWin "/Scripting/Script$id" org.kde.kwin.Script run
n=0
until out=$(journalctl --user -o cat --since="@$t" | grep -m1 -F "$2"); do
  n=$((n + 1))
  [ $n -lt 100 ] || break
  sleep 0.05
done
busctl --user call org.kde.KWin /Scripting org.kde.kwin.Scripting unloadScript s "$2" >/dev/null
rm -f "$f"
printf '%s\n' "${out#*"$2"}"
"#;

/// KWin's windows as the GNOME extension lists them.
const KWIN_LIST: &str = r#"const rect = r => [r.x, r.y, r.width, r.height];
const here = w => w.onAllDesktops || w.desktops.includes(workspace.currentDesktop);
console.info(MARK + JSON.stringify(workspace.stackingOrder.slice().reverse().map(w => ({
    id: w.internalId.toString(),
    pid: w.pid,
    title: w.caption,
    frame: rect(w.frameGeometry),
    client: rect(w.bufferGeometry),
    popup: w.popupWindow,
    shown: !w.minimized && !w.hidden && here(w),
    focused: w === workspace.activeWindow,
    owner: w.transientFor ? w.transientFor.internalId.toString() : '',
}))));
"#;

/// KWin's window `ID` raised with the focus, as the GNOME extension's `Activate`.
const KWIN_RAISE: &str = r#"const w = workspace.stackingOrder.find(x => x.internalId.toString() === ID);
if (w) {
    w.minimized = false;
    workspace.activeWindow = w;
}
console.info(MARK + !!w);
"#;

/// `hyprctl` for the session's Hyprland, its instance as the user's systemd has it.
const HYPRLAND_ENV: &str = r#"HYPRLAND_INSTANCE_SIGNATURE=$(systemctl --user show-environment | sed -n 's/^HYPRLAND_INSTANCE_SIGNATURE=//p')
export HYPRLAND_INSTANCE_SIGNATURE
"#;

/// Hyprland's clients, focused window and monitors as a JSON array.
const HYPRLAND_LIST: &str = r#"printf '['
hyprctl -j clients
printf ','
hyprctl -j activewindow
printf ','
hyprctl -j monitors
printf ']'
"#;

/// Puts agent-desktop, its archive on stdin, in the guest.
const INSTALL: &str = "set -e
sudo -n mkdir -p /usr/local/bin
sudo -n tar -xzf - --no-same-owner -C /usr/local/bin agent-desktop
";

/// Puts agent-desktop, its archive on stdin, in a Windows guest: Windows' own `tar`, run by cmd,
/// sshd's shell, which leaves stdin alone.
const WINDOWS_INSTALL: &str = r#"mkdir "C:\Program Files\agent-desktop" 2>nul & tar -xzf - -C "C:\Program Files\agent-desktop" agent-desktop.exe"#;

/// Where `scp` puts the Visual C++ runtime's installer, in the user's home, and its run, quiet.
const VC_COPY: &str = "AppData/Local/Temp/trivm-vc_redist.exe";
const VC_INSTALL: &str = r#"$f = "$env:TEMP\trivm-vc_redist.exe"
$p = Start-Process $f '/install /quiet /norestart' -Wait -PassThru
# The installer, or Defender scanning it, may hold it for a while after it exits: left in TEMP then.
foreach ($i in 1..20) { try { Remove-Item $f -ErrorAction Stop; break } catch { Start-Sleep -Milliseconds 500 } }
# 1638: a newer one is there; 3010: done, a restart asked for files in use.
if ($p.ExitCode -notin 0, 1638, 3010) { throw "the Visual C++ runtime's installer failed: $($p.ExitCode)" }
"#;

/// Switches accessibility on in the Linux session: AT-SPI's `IsEnabled`, which Chromium, Qt and
/// AccessKit wait for before they show their elements (GTK shows them regardless).
const A11Y: &str = "gsettings set org.gnome.desktop.interface toolkit-accessibility true\n";

/// A XAML app's popups (menus, tips) are a window of this name, in front of the app's, and in the
/// app's window again, under an element of this name.
const POPUP_HOST: &str = "PopupHost";

/// `ui <vm> [--app <name>]`: the visible windows, all apps' or one's, and their elements, and on
/// Linux the tray's icons; with `wait`, once there is a window.
pub fn ui(name: &str, app: Option<&str>, wait: Option<u32>) -> io::Result<()> {
  let vm = running(name, "ui")?;
  let window = |nodes: &[Node]| nodes.iter().any(|x| x.depth == 0 && x.role == "window");
  let none = match app {
    Some(app) => format!("no window of {app} in {name}"),
    None => format!("no windows on {name}'s desktop"),
  };

  let nodes = until(wait, || {
    let nodes = tree(&vm, &windows(&vm)?, app)?;
    match !window(&nodes) && wait.is_some() {
      true => Err(bad(&none)),
      false => Ok(nodes),
    }
  })?;

  if !window(&nodes) {
    eprintln!("{none}");
  }

  for x in nodes {
    println!("{x}");
  }

  Ok(())
}

/// `click <vm> --name <text>`: the element of that name clicked at its frame's middle, as
/// `click <x> <y>` does, its window raised first as a person brings it to the front; on Linux an
/// error when another window covers that point: a dialog, an always-on-top one, a popup.
pub fn click(
  name: &str,
  text: &str,
  app: Option<&str>,
  right: bool,
  double: bool,
  wait: Option<u32>,
) -> io::Result<()> {
  let vm = running(name, "click --name")?;
  let desktop = desktop(&vm)?;
  let (mut nodes, mut at, mut all) = until(wait, || element(&vm, text, app, None))?;
  // A tray menu's item, with no frame, is clicked through D-Bus.
  if nodes[at].tray {
    if right || double {
      return Err(bad(format!("{}: a tray menu's item takes a click", nodes[at].line())));
    }

    return choose(&vm, &nodes, at);
  }

  let window = window_of(&nodes, &nodes[at]);
  let behind = match vm.config.os() {
    // A window Windows has in front may lack the focus, and a click gives it: raised only when
    // another window covers the element.
    Os::Windows => top(&all, window, nodes[at].middle()).is_some_and(|w| w.id != window.id),
    _ => !in_front(&nodes, window),
  };

  if behind {
    // agent-desktop stops waiting for the focus at 750 ms, which macOS in a VM can pass.
    let id = window.id.clone();
    let raised = match vm.config.os() {
      Os::Windows if window.name == POPUP_HOST => uncover(&vm, &all, window, nodes[at].middle()),
      Os::Windows => raise(&vm, &id),
      _ if desktop.wayland() => activate(&vm, desktop, &window.place.id),
      _ => agent_desktop(&vm, &["focus-window", "--window-id", &id]).map(|_| ()),
    };

    if let Err(e) = raised
      && !windows(&vm)?.iter().any(|w| w.id == id && w.focused())
    {
      return Err(e);
    }

    // Read again, that window only: it may lay its elements out anew once it has the focus.
    (nodes, at, all) = element(&vm, text, app, Some(&id))?;
  }

  let (node, window) = (&nodes[at], window_of(&nodes, &nodes[at]));
  // Past the right or the bottom, the display refuses the click: it knows its size now.
  let (x, y) = node.middle();
  if x < 0.0 || y < 0.0 {
    return Err(bad(format!("{} is off the screen", node.line())));
  }

  // agent-desktop lists the focused window first, but X keeps a dialog or an always-on-top window
  // above it and doesn't list popups. X's window at the point must be the window, told from a
  // twin of its title and frame by X's focus, or the popup of the menu the element is in.
  if vm.config.os() == Os::Linux && !window.id.is_empty() {
    let (active, all) = match desktop.wayland() {
      true => clients(&compositor(&vm, desktop)?),
      false => {
        let out = ssh::output(&vm, &format!("sh -c {}", ssh::quote(STACK)))?;
        stack(&out, scale(&vm))
      }
    };

    let like = |c: &&Client| c.window.name == window.name && c.window.frame == window.frame;
    // On Wayland, the compositor's window it was matched with.
    let mut twins: Vec<&Client> = match desktop.wayland() {
      true => all.iter().filter(|c| c.id == window.place.id).collect(),
      false => all.iter().filter(like).collect(),
    };

    if twins.is_empty() {
      twins = all.iter().filter(|c| c.window.name == window.name).collect();
    }

    let screen = if desktop.wayland() { "the compositor's" } else { "X's" };
    let own = |id: &str| twins.iter().any(|c| c.id == id) && (twins.len() == 1 || id == active);
    match all.iter().find(|c| c.window.covers(x, y)) {
      Some(c) if own(&c.id) => {}
      Some(c) if own(&c.owner) && in_menu(&nodes, node, c.window.frame) => {}
      Some(c) if twins.len() > 1 && twins.iter().any(|t| t.id == c.id) => {
        let line = window.line();
        return Err(bad(format!(
          "{line} has a twin of its title and frame, and {screen} focus is on neither"
        )));
      }
      Some(c) => return Err(bad(format!("{} is under {}", node.line(), c.window.line()))),
      None => return Err(bad(format!("{} is on none of {screen} windows", node.line()))),
    }
  }

  // Windows keeps an always-on-top window in front of the one raised, and a popup in front of the
  // window it's for: the first window at the point, from the front, must be the element's.
  if vm.config.os() == Os::Windows && !window.id.is_empty() {
    match top(&all, window, (x, y)) {
      Some(w) if w.id == window.id => {}
      Some(w) => return Err(bad(format!("{} is under {}", node.line(), w.line()))),
      None => return Err(bad(format!("{} is out of its window", node.line()))),
    }
  }

  let (button, clicks) = (if right { "right" } else { "left" }, if double { 2 } else { 1 });
  crate::ask(&vm, &format!("click {x} {y} {button} {clicks}"), "")?;
  eprintln!("clicked {} at {x},{y}", node.line());
  Ok(())
}

/// Brings a Windows window to the front, minimized and restored as its taskbar button does: Windows
/// refuses `focus-window`'s `SetForegroundWindow` to a program in the background, as agent-desktop
/// is in its task, but lets a window it restores take the focus. `focus-window` then checks it.
fn raise(vm: &Vm, id: &str) -> io::Result<()> {
  on_windows(vm, &[("minimize", id), ("restore", id), ("focus-window", id)])
}

/// Uncovers a XAML popup on Windows: the other apps' windows in front of it at the point are
/// minimized. Its app's window minimized and restored, as `raise` does, takes the popup off the
/// screen for good.
fn uncover(vm: &Vm, all: &[Node], popup: &Node, (x, y): (f64, f64)) -> io::Result<()> {
  let at = all.iter().position(|w| w.id == popup.id).unwrap_or(0);
  let over: Vec<&Node> =
    all[..at].iter().filter(|w| w.covers(x, y) && w.pid != popup.pid).collect();
  let cmds: Vec<(&str, &str)> = over.iter().map(|w| ("minimize", w.id.as_str())).collect();
  on_windows(vm, &cmds)?;
  for w in over {
    eprintln!("trivm: minimized {}, in front of {}", w.line(), popup.line());
  }

  Ok(())
}

/// agent-desktop's window commands, each on its window's id, in one batch that stops at an error.
fn on_windows(vm: &Vm, cmds: &[(&str, &str)]) -> io::Result<()> {
  let cmd = |(x, id): &(&str, &str)| {
    format!(r#"{{"command":"{x}","args":{{"window_id":{}}}}}"#, json_str(id))
  };
  let batch: Vec<String> = cmds.iter().map(cmd).collect();
  let done = agent_desktop(vm, &["batch", "--stop-on-error", &format!("[{}]", batch.join(","))])?;
  let mut errors = done.get("results").items().iter().map(|x| x.get("error").get("message").str());
  match errors.find(|x| !x.is_empty()) {
    Some(msg) => Err(bad(format!("agent-desktop in {}: {msg}", vm.name))),
    None => Ok(()),
  }
}

/// What `f` gives, asked again every half second until it gives it, for up to `wait` seconds, or
/// once with none: an app started on the desktop shows its window later.
fn until<T>(wait: Option<u32>, mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
  let t = Instant::now();
  loop {
    let err = match f() {
      Ok(x) => return Ok(x),
      Err(e) => e,
    };

    match wait {
      Some(x) if t.elapsed() >= Duration::from_secs(x.into()) => {
        return Err(bad(format!("{err}; waited {x} s")));
      }
      Some(_) => thread::sleep(Duration::from_millis(500)),
      None => return Err(err),
    }
  }
}

/// The windows' elements, all apps' or one's, and where the one named `text` is among them, or
/// among the elements of the window with the id given: an error when none or more than one is.
/// Then all the windows, front to back.
fn element(
  vm: &Vm,
  text: &str,
  app: Option<&str>,
  window: Option<&str>,
) -> io::Result<(Vec<Node>, usize, Vec<Node>)> {
  let all = windows(vm)?;
  let nodes = tree(vm, &all, app)?;
  let (mut name, mut some) = (vm.name.clone(), &nodes[..]);
  if let Some(id) = window {
    some = in_window(&nodes, id).ok_or_else(|| bad(format!("{text:?}: its window left {name}")))?;
    name = some[0].line();
  }

  // A window's element before a tray menu's item of its name, as the tray came later.
  let mut found = find(some, text);
  if found.iter().any(|x| !x.tray) {
    found.retain(|x| !x.tray);
  }

  let at = match found[..] {
    [one] => nodes.iter().position(|x| std::ptr::eq(x, one)).unwrap_or(0),
    [] => return Err(bad(format!("no element named {text:?} in {name}"))),
    ref found => {
      let lines: Vec<String> = found.iter().map(|x| format!("\n  {}", x.line())).collect();
      let (n, lines) = (found.len(), lines.concat());
      return Err(bad(format!(
        "{n} elements named {text:?} in {name}; click one by its frame:{lines}"
      )));
    }
  };

  Ok((nodes, at, all))
}

/// The window with the id and its elements, as `tree` lists them.
fn in_window<'a>(nodes: &'a [Node], id: &str) -> Option<&'a [Node]> {
  let start = nodes.iter().position(|x| x.depth == 0 && x.id == id)?;
  let rest = nodes[start + 1..].iter().position(|x| x.depth == 0);
  Some(&nodes[start..rest.map_or(nodes.len(), |n| start + 1 + n)])
}

/// The running VM for `cmd`, refused on a system agent-desktop doesn't work in.
fn running(name: &str, cmd: &str) -> io::Result<Vm> {
  let vm = Vm::open(name)?;
  if !supported(&vm)? {
    return Err(unsupported(&vm, cmd));
  }

  match vm.pid() {
    Some(_) => Ok(vm),
    None => Err(bad(format!("{name} isn't running; trivm start {name}"))),
  }
}

/// The VM's system's desktop.
fn desktop(vm: &Vm) -> io::Result<Desktop> {
  Ok(system::find(&vm.config.system)?.desktop)
}

/// Whether trivm puts agent-desktop in the VM's system: not in Ubuntu 22.04's Plasma, as
/// agent-desktop needs 24.04's AT-SPI, and found no X window to raise for Konsole's.
fn supported(vm: &Vm) -> io::Result<bool> {
  Ok(match vm.config.os() {
    Os::Linux => system::find(&vm.config.system)?.desktop != Desktop::Plasma,
    _ => true,
  })
}

/// `cmd` refused on a system agent-desktop isn't put in by trivm.
fn unsupported(vm: &Vm, cmd: &str) -> io::Error {
  bad(format!("{cmd}: not supported on {}", vm.config.system))
}

/// The visible windows, front to back, as agent-desktop lists them; on Wayland, where and in
/// which order the compositor shows them, with its focus: a toolkit there knows neither.
fn windows(vm: &Vm) -> io::Result<Vec<Node>> {
  let all = agent_desktop(vm, &["list-windows"])?;
  let shown =
    |w: &&Json| w.get("visible").bool() && w.get("accessible").bool() && !w.get("minimized").bool();
  let window = |w: &Json| Node {
    id: w.get("id").str().into(),
    app: w.get("app_name").str().into(),
    pid: w.get("pid").num().unwrap_or(0.0) as u32,
    role: "window".into(),
    name: w.get("title").str().into(),
    states: w.get("is_focused").bool().then(|| "focused".to_string()).into_iter().collect(),
    frame: frame(w.get("bounds")).unwrap_or_default(),
    ..Node::default()
  };

  let desktop = desktop(vm)?;
  if !desktop.wayland() {
    let mut nodes: Vec<Node> = all.items().iter().filter(shown).map(window).collect();
    // At 2x agent-desktop takes GTK's shadow, which X gives in pixels, off a frame in points as
    // if in points: X's frame instead, of the window of that title around it.
    let scale = scale(vm);
    if vm.config.os() == Os::Linux && scale != 1.0 {
      let (_, clients) = stack(&ssh::output(vm, &format!("sh -c {}", ssh::quote(STACK)))?, scale);
      for node in &mut nodes {
        let around = |c: &&Client| c.window.name == node.name && within(node.frame, c.window.frame);
        if let Some(c) = clients.iter().find(around) {
          node.frame = c.window.frame;
        }
      }
    }

    return Ok(nodes);
  }

  let screen = compositor(vm, desktop)?;
  let mut placed = Vec::new();
  for w in all.items().iter().filter(shown) {
    let mut node = window(w);
    let Some((at, s)) = matched(w, &screen) else {
      eprintln!("trivm: {}: can't tell which of the compositor's windows it is", node.line());
      continue;
    };

    // Minimized: a Wayland toolkit isn't told.
    if !s.shown {
      continue;
    }

    node.place = Place::new(w, s, &screen);
    node.frame = s.frame;
    node.states = s.focused.then(|| "focused".to_string()).into_iter().collect();
    placed.push((at, node));
  }

  placed.sort_by_key(|x| x.0);
  Ok(placed.into_iter().map(|x| x.1).collect())
}

/// A window the Wayland compositor has, as trivm's GNOME Shell extension and KWin script list
/// them.
struct Shown {
  id: String,
  pid: Option<f64>,
  title: String,
  /// Its frame on the screen: the compositor's title bar and borders in, a shadow out.
  frame: [f64; 4],
  /// Where its own coordinates start: its surface, inside the compositor's title bar and borders,
  /// a shadow the toolkit draws (GTK's) in.
  client: [f64; 4],
  /// A menu, a combo box's list, a tooltip.
  popup: bool,
  /// On the screen: not minimized, on the current workspace.
  shown: bool,
  focused: bool,
  /// The window it's for: a dialog's or popup's.
  owner: String,
}

impl Shown {
  fn parse(x: &Json) -> Self {
    let rect = |k: &str| -> [f64; 4] {
      let n: Vec<f64> = x.get(k).items().iter().filter_map(Json::num).collect();
      n.try_into().unwrap_or_default()
    };

    Shown {
      id: x.get("id").str().into(),
      pid: x.get("pid").num(),
      title: x.get("title").str().into(),
      frame: rect("frame"),
      client: rect("client"),
      popup: x.get("popup").bool(),
      shown: x.get("shown").bool(),
      focused: x.get("focused").bool(),
      owner: x.get("owner").str().into(),
    }
  }
}

/// The Wayland compositor's windows, top to bottom.
fn compositor(vm: &Vm, desktop: Desktop) -> io::Result<Vec<Shown>> {
  let text = match desktop {
    Desktop::GnomeWayland => gnome(vm, "List")?.str().to_string(),
    Desktop::Hyprland => ssh::output(vm, &format!("{HYPRLAND_ENV}{HYPRLAND_LIST}"))?,
    _ => kwin(vm, KWIN_LIST)?,
  };

  let list = match desktop {
    Desktop::Hyprland => Json::parse(&text).and_then(|x| hyprland(&x)),
    _ => Json::parse(&text).map(|x| x.items().iter().map(Shown::parse).collect()),
  };

  list.ok_or_else(|| bad(format!("the compositor's windows in {}: {text:?}", vm.name)))
}

/// Hyprland's windows from `HYPRLAND_LIST`, top to bottom as drawn: a special workspace's, pinned,
/// floating and fullscreen, tiled, each the last listed (raised) first. A window's place is its
/// surface's, the border out; hyprctl lists no popups and no window's parent.
fn hyprland(all: &Json) -> Option<Vec<Shown>> {
  let [clients, active, monitors] = all.items() else { return None };
  let workspace = |x: &Json| x.get("id").num().filter(|&x| x != 0.0);
  let current: Vec<f64> = monitors
    .items()
    .iter()
    .flat_map(|m| [workspace(m.get("activeWorkspace")), workspace(m.get("specialWorkspace"))])
    .flatten()
    .collect();

  let mut list: Vec<(usize, &Json)> = clients.items().iter().enumerate().collect();
  list.sort_by_key(|(i, c)| {
    let special = c.get("workspace").get("id").num().is_some_and(|x| x < 0.0);
    let fullscreen = c.get("fullscreen").num().is_some_and(|x| x != 0.0);
    let floating = c.get("floating").bool() || fullscreen;
    (!special, !c.get("pinned").bool(), !floating, Reverse(*i))
  });

  let shown = |c: &Json| {
    let on = workspace(c.get("workspace")).is_some_and(|x| current.contains(&x));
    c.get("mapped").bool() && !c.get("hidden").bool() && on
  };

  let window = |(_, c): &(usize, &Json)| {
    let n = |k: &str, i: usize| c.get(k).items().get(i).and_then(Json::num).unwrap_or(0.0);
    let rect = [n("at", 0), n("at", 1), n("size", 0), n("size", 1)];
    let id = c.get("address").str().to_string();
    Shown {
      focused: !id.is_empty() && id == active.get("address").str(),
      id,
      pid: c.get("pid").num(),
      title: c.get("title").str().into(),
      frame: rect,
      client: rect,
      popup: false,
      shown: shown(c),
      owner: String::new(),
    }
  };

  Some(list.iter().map(window).collect())
}

/// The window `id` of the Wayland compositor raised with the focus.
fn activate(vm: &Vm, desktop: Desktop, id: &str) -> io::Result<()> {
  let raised = match desktop {
    Desktop::GnomeWayland => gnome(vm, &format!("Activate t {}", ssh::quote(id)))?.bool(),
    // Hyprland's focus doesn't raise a floating window.
    Desktop::Hyprland => {
      let (at, top) =
        (ssh::quote(&format!("address:{id}")), ssh::quote(&format!("top,address:{id}")));
      let line = format!("hyprctl dispatch focuswindow {at}; hyprctl dispatch alterzorder {top}");
      ssh::output(vm, &format!("{HYPRLAND_ENV}{line}"))? == "ok\nok"
    }
    _ => kwin(vm, &format!("const ID = {};\n{KWIN_RAISE}", json_str(id)))? == "true",
  };

  match raised {
    true => Ok(()),
    false => Err(bad(format!("the window {id} left {}", vm.name))),
  }
}

/// The answer of trivm's GNOME Shell extension, which the seed puts in (`system.rs`), to a call of
/// its method with arguments.
fn gnome(vm: &Vm, call: &str) -> io::Result<Json> {
  let line = format!("busctl --user --json=short call org.gnome.Shell /trivm trivm.Windows {call}");
  let out = ssh::output(vm, &line);
  let out = out.map_err(|e| bad(format!("trivm's GNOME Shell extension in {}: {e}", vm.name)))?;
  match Json::parse(&out) {
    Some(x) => Ok(x.get("data").items().first().cloned().unwrap_or_default()),
    None => Err(bad(format!("trivm's GNOME Shell extension in {}: {out:?}", vm.name))),
  }
}

/// What the KWin script logs, run with `MARK`, the mark its line starts with.
fn kwin(vm: &Vm, js: &str) -> io::Result<String> {
  let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |x| x.as_nanos());
  let mark = format!("trivm-{nanos} ");
  let js = format!("const MARK = {};\n{js}", json_str(&mark));
  let line = format!("sh -c {} kwin {} {}", ssh::quote(KWIN), ssh::quote(&js), ssh::quote(&mark));
  ssh::output(vm, &line)
}

/// The compositor's window agent-desktop's `w` is, and where it is in the stacking, told by its
/// process, then its title and size, else its title, its size, or as the process's only one; none
/// when twins leave it open. KWin titles Plasma's desktop and panel with nothing.
fn matched<'a>(w: &Json, screen: &'a [Shown]) -> Option<(usize, &'a Shown)> {
  let (pid, title) = (w.get("pid").num(), w.get("title").str().trim());
  let size = frame(w.get("bounds")).map(|[_, _, w, h]| (w, h));
  let near = |a: f64, b: f64| (a - b).abs() < 1.0;
  let titled = |s: &Shown| s.title.trim() == title;
  let sized = |s: &Shown| {
    let fits = |r: [f64; 4]| size.is_some_and(|(w, h)| near(w, r[2]) && near(h, r[3]));
    fits(s.client) || fits(s.frame)
  };
  let tiers: [&dyn Fn(&Shown) -> bool; 4] =
    [&|s| titled(s) && sized(s), &titled, &sized, &|_| true];

  let mine: Vec<(usize, &Shown)> =
    screen.iter().enumerate().filter(|(_, s)| pid.is_some() && s.pid == pid && !s.popup).collect();
  tiers.iter().find_map(|f| match mine.iter().filter(|(_, s)| f(s)).collect::<Vec<_>>()[..] {
    [one] => Some(*one),
    _ => None,
  })
}

/// The compositor's focused window and the windows it shows, as `stack` gives X's.
fn clients(screen: &[Shown]) -> (String, Vec<Client>) {
  let active = screen.iter().find(|s| s.focused).map(|s| s.id.clone()).unwrap_or_default();
  (active, screen.iter().filter(|s| s.shown).map(Client::from).collect())
}

/// A window X or the Wayland compositor shows on a Linux guest's screen: a client, a popup, one
/// with no accessibility.
struct Client {
  id: String,
  /// The window it's for: a dialog's or popup's.
  owner: String,
  window: Node,
}

impl From<&Shown> for Client {
  fn from(s: &Shown) -> Self {
    let window =
      Node { role: "window".into(), name: s.title.clone(), frame: s.frame, ..Node::default() };
    Client { id: s.id.clone(), owner: s.owner.clone(), window }
  }
}

/// X's active window and the windows it shows, top to bottom, from `STACK`'s lines. A frame is
/// as agent-desktop gives a window's: the window manager's frame in, GTK's shadow out, in points,
/// X's pixels over the desktop's `scale`, cut to whole points as GDK and so AT-SPI cut them.
fn stack(out: &str, scale: f64) -> (String, Vec<Client>) {
  let id = |x: &str| -> String {
    let id = x.strip_prefix("window id # ").and_then(|x| x.split(',').next());
    id.unwrap_or_default().into()
  };
  let sides = |x: &str| -> [f64; 4] {
    let n: Option<Vec<f64>> =
      x.split([' ', ',']).filter(|x| !x.is_empty()).map(|x| x.parse().ok()).collect();
    n.and_then(|n| n.try_into().ok()).unwrap_or_default()
  };

  let (mut active, mut all) = (String::new(), Vec::<Client>::new());
  for line in out.lines() {
    if let Some((x, rest)) = line.strip_prefix("window ").and_then(|x| x.split_once(' ')) {
      let window = Node { role: "window".into(), frame: sides(rest), ..Node::default() };
      all.push(Client { id: x.into(), owner: String::new(), window });
      continue;
    }

    let Some((key, value)) = line.split_once([':', '=']) else { continue };
    let (key, value) = (key.trim(), value.trim());
    if key == "_NET_ACTIVE_WINDOW" {
      active = id(value);
    }

    let Some(c) = all.last_mut() else { continue };
    let ([l, r, t, b], [x, y, w, h]) = (sides(value), c.window.frame);
    match key {
      "_NET_FRAME_EXTENTS" => c.window.frame = [x - l, y - t, w + l + r, h + t + b],
      "_GTK_FRAME_EXTENTS" => c.window.frame = [x + l, y + t, w - l - r, h - t - b],
      "WM_TRANSIENT_FOR" => c.owner = id(value),
      "_NET_WM_NAME" => {
        let name = value.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or_default();
        c.window.name = unescape(name);
      }
      _ => {}
    }
  }

  for c in &mut all {
    c.window.frame = c.window.frame.map(|x| (x / scale).trunc());
  }

  (active, all)
}

/// A string as `xprop` prints it, quoted: `\\`, `\"`, `\n`, `\t` and other control characters as
/// `\` and three octal digits.
fn unescape(x: &str) -> String {
  let (mut out, mut chars) = (String::new(), x.chars());
  while let Some(c) = chars.next() {
    let next = if c == '\\' { chars.next() } else { None };
    match next {
      None => out.push(c),
      Some('n') => out.push('\n'),
      Some('t') => out.push('\t'),
      Some(d @ '0'..='7') => {
        let digits: String = [Some(d), chars.next(), chars.next()].into_iter().flatten().collect();
        out.push(u8::from_str_radix(&digits, 8).map_or('\u{fffd}', char::from));
      }
      Some(x) => out.push(x),
    }
  }

  out
}

/// The windows, all apps' or one's, each followed by its elements, after the menu bar on macOS,
/// the frontmost app's: agent-desktop reads their trees in one batch.
fn tree(vm: &Vm, all: &[Node], app: Option<&str>) -> io::Result<Vec<Node>> {
  let exe = vm.config.os() == Os::Windows;
  let wanted = |x: &str| app.is_none_or(|a| same_app(x, a, exe));
  let windows: Vec<&Node> = all.iter().filter(|w| wanted(&w.app)).collect();

  let snapshot = |scope: String| {
    format!(
      r#"{{"command":"snapshot","args":{{{scope},"include_bounds":true,"compact":true,"max_depth":{DEPTH}}}}}"#
    )
  };
  let window = |w: &&Node| snapshot(format!(r#""window_id":{}"#, json_str(&w.id)));
  let mut batch: Vec<String> = windows.iter().map(window).collect();
  let menubar = vm.config.os() == Os::Macos;
  if menubar {
    batch.push(snapshot(r#""surface":"menubar""#.into()));
  }

  let mut out = Vec::new();
  if !batch.is_empty() {
    let done = agent_desktop(vm, &["batch", &format!("[{}]", batch.join(","))])?;
    let results = done.get("results").items();
    let bar = results.get(windows.len()).filter(|_| menubar).map_or(&NULL, |x| x.get("data"));
    let front = bar.get("app").str();
    if !front.is_empty() && wanted(front) {
      let frame = frame(bar.get("tree").get("bounds")).unwrap_or_default();
      let head = Node { app: front.into(), role: "menubar".into(), frame, ..Node::default() };
      add(&mut out, head, bar);
    }

    let ids: Vec<&str> = results.iter().map(|x| x.get("data").get("snapshot_id").str()).collect();
    let refmaps = match windows.iter().any(|w| w.place.origin.is_some()) {
      true => refmaps(vm, &ids)?,
      false => Json::Null,
    };

    for (i, (w, res)) in windows.iter().zip(results).enumerate() {
      let mut head = (*w).clone();
      head.place.refs = refmaps.items().get(i).map_or(Json::Null, |x| x.get("inner").clone());
      match res.get("error").get("message").str() {
        "" => add(&mut out, head, res.get("data")),
        msg => eprintln!("trivm: {}: {msg}", w.line()),
      }
    }
  }

  once(&mut out);
  if vm.config.os() == Os::Linux {
    out.extend(tray(vm, &wanted)?);
  }

  if let Some(app) = app
    && out.is_empty()
  {
    let mut apps: Vec<&str> = all.iter().map(|w| w.app.as_str()).collect();
    apps.sort();
    apps.dedup();
    return Err(bad(format!(
      "no window of {app} in {}; apps with windows: {}",
      vm.name,
      apps.join(", ")
    )));
  }

  Ok(out)
}

/// The tray's icons of the apps wanted, each with its menu's items under it.
fn tray(vm: &Vm, wanted: &dyn Fn(&str) -> bool) -> io::Result<Vec<Node>> {
  let out = ssh::output(vm, &format!("sh -c {}", ssh::quote(TRAY)))?;
  match Json::parse(&out) {
    Some(x) => Ok(icons(&x, wanted)),
    None => Err(bad(format!("the tray's icons in {}: {out:?}", vm.name))),
  }
}

/// The icons `TRAY` prints, of the apps wanted, each with its menu's items under it.
fn icons(list: &Json, wanted: &dyn Fn(&str) -> bool) -> Vec<Node> {
  let mut nodes = Vec::new();
  for x in list.items().iter().filter(|x| wanted(x.get("app").str())) {
    let (app, name) = (x.get("app").str().into(), x.get("title").get("data").str().into());
    let id = format!("{} {}", x.get("service").str(), x.get("menu").str());
    nodes.push(Node { id, app, role: "tray".into(), name, tray: true, ..Node::default() });
    // GetLayout's revision and the menu's root, which isn't an item.
    items(x.get("layout").get("data").items().get(1).unwrap_or(&NULL), 1, &mut nodes);
  }

  nodes
}

/// The items under a DBusMenu item, its id, properties and children, depth first, but a hidden one
/// and a separator; a submenu's role `menu`. A label's `_` marks its access key, `__` is one `_`.
fn items(parent: &Json, depth: usize, out: &mut Vec<Node>) {
  for child in parent.items().get(2).map_or(&[][..], Json::items) {
    let [id, props, ..] = child.get("data").items() else { continue };
    let prop = |k: &str| props.get(k).get("data");
    if *prop("visible") == Json::Bool(false) || prop("type").str() == "separator" {
      continue;
    }

    let name = prop("label").str().replace("__", "\0").replace('_', "").replace('\0', "_");
    let role = if prop("children-display").str() == "submenu" { "menu" } else { "menu item" };
    let mut states = Vec::new();
    if *prop("enabled") == Json::Bool(false) {
      states.push("disabled".to_string());
    }

    if prop("toggle-state").num() == Some(1.0) {
      states.push("checked".to_string());
    }

    let id = id.num().map_or(String::new(), |x| x.to_string());
    out.push(Node { depth, id, role: role.into(), name, states, tray: true, ..Node::default() });
    items(child.get("data"), depth + 1, out);
  }
}

/// Clicks an item of a tray icon's menu through D-Bus, as the menu does when it's clicked.
fn choose(vm: &Vm, nodes: &[Node], at: usize) -> io::Result<()> {
  let (item, icon) = (&nodes[at], window_of(nodes, &nodes[at]));
  let (service, menu) = icon.id.split_once(' ').unwrap_or_default();
  let (service, menu, id) = (ssh::quote(service), ssh::quote(menu), ssh::quote(&item.id));
  let call = format!("busctl --user call {service} {menu} com.canonical.dbusmenu Event isvu");
  ssh::output(vm, &format!("{call} -- {id} clicked i 0 0"))?;
  eprintln!("clicked {} in the menu of {}", item.line(), icon.line());
  Ok(())
}

/// Whether a window's app is the one named: in any case, and with `exe`, as on Windows, which
/// names an app by its program, `Notepad.exe`, with `.exe` left out or not.
fn same_app(app: &str, name: &str, exe: bool) -> bool {
  fn bare(x: &str, exe: bool) -> &str {
    let cut = x.len().saturating_sub(4);
    match x.get(cut..) {
      Some(ext) if exe && ext.eq_ignore_ascii_case(".exe") => &x[..cut],
      _ => x,
    }
  }

  bare(app, exe).eq_ignore_ascii_case(bare(name, exe))
}

/// Leaves out a popup's element alike in all but its window to one in a window before, unless
/// something in it stays: Windows lists a popup's in the popup's own window, in front, and in the
/// window it's for, under other elements there.
fn once(nodes: &mut Vec<Node>) {
  let (mut seen, mut keep) = (HashSet::new(), vec![true; nodes.len()]);
  let starts: Vec<usize> = (0..nodes.len()).filter(|&i| nodes[i].depth == 0).collect();
  for (n, &start) in starts.iter().enumerate() {
    let end = starts.get(n + 1).copied().unwrap_or(nodes.len());
    for i in (start + 1..end).rev() {
      let inside = nodes[i + 1..end].iter().take_while(|x| x.depth > nodes[i].depth).count();
      let twice = nodes[i].popup && seen.contains(&nodes[i].line());
      keep[i] = !twice || keep[i + 1..=i + inside].contains(&true);
    }

    let popups = nodes[start + 1..end].iter().filter(|x| x.popup);
    seen.extend(popups.map(|x| x.line()));
  }

  let mut keep = keep.into_iter();
  nodes.retain(|_| keep.next().unwrap_or(true));
}

/// A window's or menu bar's line, then the elements of its snapshot.
fn add(out: &mut Vec<Node>, mut head: Node, snapshot: &Json) {
  if !snapshot.get("complete").bool() {
    eprintln!("trivm: {}: its tree was cut short", head.line());
  }

  let (at, host) = (out.len() + 1, head.name == POPUP_HOST);
  let mut place = head.place.clone();
  place.refs = mem::take(&mut head.place.refs);
  out.push(head);
  for x in snapshot.get("tree").get("children").items() {
    flatten(x, 1, out, &place);
  }

  if host {
    out[at..].iter_mut().for_each(|x| x.popup = true);
  }
}

/// The refmaps of agent-desktop's snapshots, in order: null for one it has none of.
fn refmaps(vm: &Vm, ids: &[&str]) -> io::Result<Json> {
  let ids: Vec<String> = ids.iter().map(|x| ssh::quote(x)).collect();
  let out = ssh::output(vm, &format!("sh -c {} refmaps {}", ssh::quote(REFMAPS), ids.join(" ")))?;
  Json::parse(&out).ok_or_else(|| bad(format!("agent-desktop's refmaps in {}", vm.name)))
}

/// agent-desktop's answer to the arguments in the running guest, its `data`. It is installed
/// first when it isn't there, and on macOS granted Accessibility when it lacks it.
fn agent_desktop(vm: &Vm, args: &[&str]) -> io::Result<Json> {
  let (line, input) = command(vm, args)?;
  let (mut installed, mut granted) = (false, false);
  let out = loop {
    let mut ssh = ssh::ssh(vm)?;
    ssh.arg("--").arg(&line).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = ssh.spawn()?;
    // Dropped once written: the end of the input.
    if let Some(mut x) = child.stdin.take() {
      x.write_all(&input)?;
    }

    let out = child.wait_with_output()?;
    match out.status.code() {
      Some(3) if !installed => {
        install(vm)?;
        installed = true;
      }
      Some(4) if !granted => {
        grant(vm)?;
        granted = true;
      }
      _ => break out,
    }
  };

  let text = String::from_utf8_lossy(&out.stdout);
  let Some(reply) = Json::parse(&text) else {
    let err = String::from_utf8_lossy(&out.stderr);
    let err = if text.trim().is_empty() { err.trim() } else { text.trim() };
    return Err(bad(format!("agent-desktop in {} ({}): {err}", vm.name, out.status)));
  };

  match reply.get("ok").bool() {
    true => Ok(reply.get("data").clone()),
    false => {
      let msg = reply.get("error").get("message").str();
      Err(bad(format!("agent-desktop in {}: {msg}", vm.name)))
    }
  }
}

/// The guest's command line that runs agent-desktop with the arguments, and its input.
fn command(vm: &Vm, args: &[&str]) -> io::Result<(String, Vec<u8>)> {
  let sh =
    |script: String, rest: String| format!("sh -c {} ui {VERSION} {rest}", ssh::quote(&script));
  Ok(match vm.config.os() {
    Os::Macos => {
      (sh(format!("{HAS}{ALLOWED}{MACOS_RUN}"), ssh::quote(&plist_strings(args))), Vec::new())
    }
    Os::Linux => {
      let args: Vec<_> = args.iter().map(|x| ssh::quote(x)).collect();
      let env = if desktop(vm)?.wayland() { WAYLAND_ENV } else { "" };
      (sh(format!("{HAS}shift\n{env}exec {BIN} \"$@\"\n"), args.join(" ")), Vec::new())
    }
    Os::Windows => {
      let line = windows::batch_line(&[&[WINDOWS_BIN], args].concat());
      if format!("@{line} >out 2>err").len() > windows::CMD_MAX {
        return Err(bad(format!(
          "{} windows' trees are past cmd's line: --app picks fewer",
          vm.name
        )));
      }

      let exe = windows::quote(WINDOWS_BIN);
      let script = windows::input(&format!("$version = '{VERSION}'\n$exe = {exe}\n{WINDOWS_RUN}"));
      (windows::POWERSHELL.into(), [script, line.into_bytes()].concat())
    }
  })
}

/// Puts agent-desktop in the guest from trivm's cache; on Linux switches accessibility on.
fn install(vm: &Vm) -> io::Result<()> {
  let ((url, sha256), script) = match vm.config.os() {
    Os::Macos => (MACOS, INSTALL.to_string()),
    Os::Linux => (LINUX, format!("{INSTALL}{A11Y}")),
    Os::Windows => (WINDOWS, WINDOWS_INSTALL.to_string()),
  };

  let archive = system::download(url, sha256)?;
  eprintln!("installing agent-desktop {VERSION} in {}", vm.name);
  if vm.config.os() == Os::Windows {
    vc_runtime(vm)?;
  }

  run(ssh::ssh(vm)?.arg("--").arg(script).stdin(fs::File::open(&archive)?))?;
  Ok(())
}

/// Installs the Visual C++ runtime in a Windows guest unless it has it, from Microsoft's installer.
fn vc_runtime(vm: &Vm) -> io::Result<()> {
  if ssh::output(vm, r"Test-Path $env:windir\System32\vcruntime140.dll")? == "True" {
    return Ok(());
  }

  let (name, url, sha256) = VC_REDIST;
  let exe = system::download_as(url, name, sha256)?;
  eprintln!("installing the Visual C++ runtime in {}", vm.name);
  if !ssh::cp(&exe.to_string_lossy(), &format!("{}:{VC_COPY}", vm.name))?.success() {
    return Err(bad(format!("copying {name} into {} failed", vm.name)));
  }

  ssh::output(vm, VC_INSTALL).map(|_| ())
}

/// Accessibility for agent-desktop by its path, as `os grant` gives it, with SIP off. The
/// grant has no code requirement, so another version keeps it.
fn grant(vm: &Vm) -> io::Result<()> {
  let services = permissions::services(&["accessibility".into()])?;
  let res = permissions::allow(vm, BIN, &services);
  res.map(|_| ()).map_err(|e| bad(format!("agent-desktop needs Accessibility in {}: {e}", vm.name)))
}

/// Arguments as a plist's `<string>`s.
fn plist_strings(args: &[&str]) -> String {
  let escape = |x: &str| x.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
  args.iter().map(|x| format!("<string>{}</string>", escape(x))).collect()
}

// MARK: Tree

/// An element as `ui` prints it: a window at depth 0, its elements under it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Node {
  depth: usize,
  /// agent-desktop's id of a window; none for the menu bar and an element.
  id: String,
  /// The app, a window's.
  app: String,
  /// Its process's id, a window's.
  pid: u32,
  role: String,
  name: String,
  value: String,
  states: Vec<String>,
  /// x, y, width and height in a shot's pixels.
  frame: [f64; 4],
  /// Whether it is in a popup, a menu's on Windows, which may be listed twice.
  popup: bool,
  /// A window's on Wayland.
  place: Place,
  /// A tray icon, its D-Bus service and menu its id, or an item of its menu, its id in the menu:
  /// clicked through D-Bus, with no frame.
  tray: bool,
}

/// Where a window on Wayland is, for its elements' frames: a toolkit there gives them in the
/// window's own coordinates.
#[derive(Clone, Debug, Default, PartialEq)]
struct Place {
  /// The compositor's id of the window.
  id: String,
  /// Added to a frame in the snapshot.
  shift: [f64; 2],
  /// Where GTK 4's window coordinates start on the screen, for a frame in the refmap: the
  /// window's frame, its shadow out.
  origin: Option<[f64; 2]>,
  /// The window's popup, where its open menu is.
  popup: Option<[f64; 4]>,
  /// agent-desktop's refmap of its snapshot, its `inner`.
  refs: Json,
}

impl Place {
  /// Where agent-desktop's window `w`, the compositor's `s`, puts its elements on the screen.
  fn new(w: &Json, s: &Shown, screen: &[Shown]) -> Self {
    // A toolkit that knows where its window is, an X11 one, gives frames on the screen; a Wayland
    // one in its window's coordinates, the window at 0,0, or none (GTK 4).
    let ([x, y, ..], [l, t, ..]) = (s.client, frame(w.get("bounds")).unwrap_or_default());
    let popup = screen.iter().find(|p| p.popup && p.shown && p.owner == s.id).map(|p| p.frame);
    let origin = Some([s.frame[0], s.frame[1]]);
    Place { id: s.id.clone(), shift: [x - l, y - t], origin, popup, ..Place::default() }
  }

  /// An element's frame on the screen: the one in its window's coordinates that agent-desktop
  /// keeps for its ref, GTK 4's, from the window's frame (on Xwayland agent-desktop counts it
  /// from the shadow), else its bounds in the snapshot.
  fn frame(&self, node: &Json) -> Option<[f64; 4]> {
    let id = node.get("ref_id").str().rsplit([':', '@']).next().unwrap_or_default();
    let entry = self.refs.get(&format!("@{id}"));
    let window = frame(entry.get("bounds")).filter(|_| entry.get("bounds_space").str() == "window");
    if let (Some([left, top]), Some([x, y, w, h])) = (self.origin, window) {
      return Some([x + left, y + top, w, h]);
    }

    let [x, y, w, h] = frame(node.get("bounds"))?;
    Some([x + self.shift[0], y + self.shift[1], w, h])
  }
}

impl Node {
  fn focused(&self) -> bool {
    self.states.iter().any(|x| x == "focused")
  }

  /// The middle of its frame, where a click goes.
  fn middle(&self) -> (f64, f64) {
    let [x, y, w, h] = self.frame;
    ((x + w / 2.0).round(), (y + h / 2.0).round())
  }

  /// Whether the point is in its frame.
  fn covers(&self, x: f64, y: f64) -> bool {
    let [left, top, w, h] = self.frame;
    (left..left + w).contains(&x) && (top..top + h).contains(&y)
  }

  /// Its line without the indent.
  fn line(&self) -> String {
    self.to_string().trim_start().to_string()
  }
}

impl fmt::Display for Node {
  fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
    write!(f, "{}", "  ".repeat(self.depth))?;
    if !self.app.is_empty() {
      write!(f, "{}: ", self.app)?;
    }

    write!(f, "{}", self.role)?;
    if !self.name.is_empty() {
      write!(f, " {:?}", cut(&self.name))?;
    }

    if !self.value.is_empty() {
      write!(f, " = {:?}", cut(&self.value))?;
    }

    if !self.states.is_empty() {
      write!(f, " [{}]", self.states.join(" "))?;
    }

    if self.tray {
      return Ok(());
    }

    let [x, y, w, h] = self.frame.map(|x| x.round() as i64);
    write!(f, " {x},{y} {w}x{h}")
  }
}

/// Text cut to 100 characters for a line.
fn cut(x: &str) -> String {
  match x.char_indices().nth(100) {
    Some((i, _)) => format!("{}…", &x[..i]),
    None => x.to_string(),
  }
}

/// The elements of a window's tree worth a line, depth first: one with no frame is left out but
/// not its children, a hidden one with its children, a closed menu (with no frame) with its
/// items, and a nameless leaf with no value.
fn flatten(node: &Json, depth: usize, out: &mut Vec<Node>, place: &Place) {
  let states: Vec<String> = node.get("states").items().iter().map(|x| x.str().into()).collect();
  let (role, name) = (node.get("role").str(), node.get("name").str());
  // Windows' popup, a menu's, is a window with no frame, off the screen, its items on it.
  let popup = role == "window" && frame(node.get("bounds")).is_none();
  if states.iter().any(|x| x == "hidden" || (x == "offscreen" && !popup)) {
    return;
  }

  let children = node.get("children").items();
  let Some(frame) = place.frame(node) else {
    // A closed menu's custom views (Finder's tags) have frames at the screen's corner. On Wayland
    // an open one has no frame either.
    if role == "menu" {
      menu(node, depth, out, place);
      return;
    }

    let at = out.len();
    for x in children {
      flatten(x, depth, out, place);
    }

    if popup {
      out[at..].iter_mut().for_each(|x| x.popup = true);
    }

    return;
  };

  // A toggle's value is its state, which `checked` says.
  let value = match node.get("value").str() {
    x if x == name || ["checkbox", "switch", "radiobutton"].contains(&role) => "",
    x => x,
  };

  let at = out.len();
  let host = name == POPUP_HOST;
  let (role, name, value) = (role.into(), name.to_string(), value.to_string());
  let nameless = name.is_empty() && value.is_empty();
  out.push(Node { depth, role, name, value, states, frame, ..Node::default() });
  for x in children {
    flatten(x, depth + 1, out, place);
  }

  if host {
    out[at + 1..].iter_mut().for_each(|x| x.popup = true);
  }

  if nameless && out.len() == at + 1 {
    out.pop();
  }
}

/// A menu with no frame on Wayland, open when its window has a popup and the menu items: GTK 4
/// lays them out in the window's coordinates, but the compositor puts the popup where it fits on
/// the screen, so they are centered in it, the menu's frame.
fn menu(node: &Json, depth: usize, out: &mut Vec<Node>, place: &Place) {
  let Some(popup) = place.popup else { return };
  let (at, name) = (out.len(), node.get("name").str().into());
  out.push(Node { depth, role: "menu".into(), name, frame: popup, ..Node::default() });
  for x in node.get("children").items() {
    flatten(x, depth + 1, out, place);
  }

  let items = &mut out[at + 1..];
  if items.is_empty() {
    out.pop();
    return;
  }

  let (mut left, mut top, mut right, mut bottom) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
  for item in items.iter() {
    let [x, y, w, h] = item.frame;
    (left, top, right, bottom) = (left.min(x), top.min(y), right.max(x + w), bottom.max(y + h));
  }

  let [x, y, w, h] = popup;
  let (dx, dy) = (x + (w - right + left) / 2.0 - left, y + (h - bottom + top) / 2.0 - top);
  for item in items {
    item.frame[0] += dx;
    item.frame[1] += dy;
  }
}

/// x, y, width and height of agent-desktop's bounds; none for an empty frame.
fn frame(bounds: &Json) -> Option<[f64; 4]> {
  let [x, y, w, h] = ["x", "y", "width", "height"].map(|k| bounds.get(k).num());
  let frame = [x?, y?, w?, h?];
  (frame[2] > 0.0 && frame[3] > 0.0).then_some(frame)
}

/// The elements whose name is `text`, else is it ignoring case, else holds it ignoring case;
/// windows are not elements to click.
fn find<'a>(nodes: &'a [Node], text: &str) -> Vec<&'a Node> {
  let low = text.to_lowercase();
  let tiers: [&dyn Fn(&Node) -> bool; 3] =
    [&|x| x.name == text, &|x| x.name.to_lowercase() == low, &|x| {
      x.name.to_lowercase().contains(&low)
    }];
  tiers.iter().map(|f| outermost(nodes, f)).find(|x| !x.is_empty()).unwrap_or_default()
}

/// The elements that match, a match counted once with the matches inside it when they all have its
/// name: GTK 4 names a file's cell or row, a cell in it, its icon and its label alike, one element
/// to click. Else each is counted, it too.
fn outermost<'a>(nodes: &'a [Node], hit: &dyn Fn(&Node) -> bool) -> Vec<&'a Node> {
  let (mut out, mut i) = (Vec::new(), 0);
  while i < nodes.len() {
    let x = &nodes[i];
    if x.depth == 0 || !hit(x) {
      i += 1;
      continue;
    }

    out.push(x);
    let inside = &nodes[i + 1..];
    let last = i + 1 + inside.iter().position(|y| y.depth <= x.depth).unwrap_or(inside.len());
    let same = nodes[i + 1..last].iter().filter(|y| hit(y)).all(|y| y.name == x.name);
    i = if same { last } else { i + 1 };
  }

  out
}

/// Whether the element is an item of an open menu whose items all lie in `frame`: the popup the
/// menu shows them in.
fn in_menu(nodes: &[Node], node: &Node, frame: [f64; 4]) -> bool {
  let at = nodes.iter().position(|x| std::ptr::eq(x, node)).unwrap_or(0);
  let Some(menu) = nodes[..at].iter().rposition(|x| x.depth < node.depth) else { return false };
  let depth = nodes[menu].depth;
  let mut items = nodes[menu + 1..].iter().take_while(|x| x.depth > depth);
  nodes[menu].role == "menu" && items.all(|x| x.depth > depth + 1 || within(x.frame, frame))
}

/// The scale of the screen a Linux VM runs with, which its config may since have changed: 1 for
/// one an older trivm started, which drew Linux at 1x and knows no `screen` request.
fn scale(vm: &Vm) -> f64 {
  let screen = crate::ask(vm, "screen", "").and_then(|x| Screen::parse(&x, Os::Linux));
  screen.map_or(1.0, |x| x.scale)
}

/// Whether the frame lies in `outer`.
fn within([x, y, w, h]: [f64; 4], [left, top, width, height]: [f64; 4]) -> bool {
  x >= left && y >= top && x + w <= left + width && y + h <= top + height
}

/// Whether the window is in front: the menu bar, with no id, one focused, or one listed before the
/// focused one, a popup on Windows, which agent-desktop lists from the front: raised, it'd close.
fn in_front(nodes: &[Node], window: &Node) -> bool {
  let at = nodes.iter().position(|x| std::ptr::eq(x, window)).unwrap_or(0);
  window.id.is_empty() || nodes[at..].iter().any(|x| x.depth == 0 && x.focused())
}

/// The first window at a point, front to back, for an element of `window`. Windows keeps a popup
/// over the window it's for, which agent-desktop doesn't name: that one doesn't count, known when
/// the popup's process has no other window.
fn top<'a>(all: &'a [Node], window: &Node, (x, y): (f64, f64)) -> Option<&'a Node> {
  let own: Vec<&Node> =
    all.iter().filter(|w| w.pid == window.pid && w.name != POPUP_HOST).collect();
  let owner = match own[..] {
    [one] if window.name == POPUP_HOST => one.id.as_str(),
    _ => "",
  };

  all.iter().find(|w| w.covers(x, y) && (owner.is_empty() || w.id != owner))
}

/// The window or menu bar an element is in: the last line at depth 0 up to it.
fn window_of<'a>(nodes: &'a [Node], node: &'a Node) -> &'a Node {
  let at = nodes.iter().position(|x| std::ptr::eq(x, node)).unwrap_or(0);
  nodes[..=at].iter().rev().find(|x| x.depth == 0).unwrap_or(node)
}

// MARK: JSON

/// A JSON value, as agent-desktop prints them.
#[derive(Clone, Debug, Default, PartialEq)]
enum Json {
  #[default]
  Null,
  Bool(bool),
  Num(f64),
  Str(String),
  Arr(Vec<Json>),
  Obj(Vec<(String, Json)>),
}

static NULL: Json = Json::Null;

impl Json {
  fn parse(text: &str) -> Option<Self> {
    let mut p = Parser { s: text.as_bytes(), i: 0 };
    let x = p.value()?;
    p.space();
    (p.i == p.s.len()).then_some(x)
  }

  /// An object's field; null when there's none.
  fn get(&self, key: &str) -> &Json {
    match self {
      Json::Obj(x) => x.iter().find(|(k, _)| k == key).map_or(&NULL, |(_, v)| v),
      _ => &NULL,
    }
  }

  fn items(&self) -> &[Json] {
    match self {
      Json::Arr(x) => x,
      _ => &[],
    }
  }

  fn str(&self) -> &str {
    match self {
      Json::Str(x) => x,
      _ => "",
    }
  }

  fn num(&self) -> Option<f64> {
    match self {
      Json::Num(x) => Some(*x),
      _ => None,
    }
  }

  fn bool(&self) -> bool {
    matches!(self, Json::Bool(true))
  }
}

struct Parser<'a> {
  s: &'a [u8],
  i: usize,
}

impl Parser<'_> {
  fn space(&mut self) {
    while self.s.get(self.i).is_some_and(|x| x.is_ascii_whitespace()) {
      self.i += 1;
    }
  }

  fn eat(&mut self, x: &str) -> Option<()> {
    let found = self.s[self.i..].starts_with(x.as_bytes());
    found.then(|| self.i += x.len())
  }

  fn value(&mut self) -> Option<Json> {
    self.space();
    match self.s.get(self.i)? {
      b'n' => self.eat("null").map(|_| Json::Null),
      b't' => self.eat("true").map(|_| Json::Bool(true)),
      b'f' => self.eat("false").map(|_| Json::Bool(false)),
      b'"' => self.string().map(Json::Str),
      b'[' => self.array(),
      b'{' => self.object(),
      _ => self.number(),
    }
  }

  fn array(&mut self) -> Option<Json> {
    self.eat("[")?;
    let mut items = Vec::new();
    self.space();
    if self.eat("]").is_some() {
      return Some(Json::Arr(items));
    }

    loop {
      items.push(self.value()?);
      self.space();
      if self.eat(",").is_none() {
        self.eat("]")?;
        return Some(Json::Arr(items));
      }
    }
  }

  fn object(&mut self) -> Option<Json> {
    self.eat("{")?;
    let mut fields = Vec::new();
    self.space();
    if self.eat("}").is_some() {
      return Some(Json::Obj(fields));
    }

    loop {
      self.space();
      let key = self.string()?;
      self.space();
      self.eat(":")?;
      fields.push((key, self.value()?));

      self.space();
      if self.eat(",").is_none() {
        self.eat("}")?;
        return Some(Json::Obj(fields));
      }
    }
  }

  fn number(&mut self) -> Option<Json> {
    let start = self.i;
    let num = |x: &u8| x.is_ascii_digit() || b"-+.eE".contains(x);
    while self.s.get(self.i).is_some_and(num) {
      self.i += 1;
    }

    std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok().map(Json::Num)
  }

  fn string(&mut self) -> Option<String> {
    self.eat("\"")?;
    let mut out = Vec::new();
    loop {
      let c = *self.s.get(self.i)?;
      self.i += 1;
      match c {
        b'"' => return String::from_utf8(out).ok(),
        b'\\' => out.extend_from_slice(self.escape()?.encode_utf8(&mut [0; 4]).as_bytes()),
        _ => out.push(c),
      }
    }
  }

  /// The character an escape in a string stands for, after its backslash.
  fn escape(&mut self) -> Option<char> {
    let e = *self.s.get(self.i)?;
    self.i += 1;
    let c = match e {
      b'"' | b'\\' | b'/' => e as char,
      b'b' => '\u{8}',
      b'f' => '\u{c}',
      b'n' => '\n',
      b'r' => '\r',
      b't' => '\t',
      b'u' => {
        let u = self.hex()?;
        if !(0xd800..0xdc00).contains(&u) {
          return char::from_u32(u);
        }

        // A character past the BMP is a pair of surrogates, each escaped.
        self.eat("\\u")?;
        let low = self.hex()?.checked_sub(0xdc00).filter(|x| *x < 0x400)?;
        char::from_u32(0x10000 + ((u - 0xd800) << 10) + low)?
      }
      _ => return None,
    };

    Some(c)
  }

  fn hex(&mut self) -> Option<u32> {
    let x = std::str::from_utf8(self.s.get(self.i..self.i + 4)?).ok()?;
    self.i += 4;
    u32::from_str_radix(x, 16).ok()
  }
}

/// `x` as a JSON string.
fn json_str(x: &str) -> String {
  let mut out = String::from("\"");
  for c in x.chars() {
    match c {
      '"' | '\\' => {
        out.push('\\');
        out.push(c);
      }
      c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
      c => out.push(c),
    }
  }

  out.push('"');
  out
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn json() {
    let x = Json::parse(r#" {"a": [1, -2.5e1, true, false, null], "b": {"c": "d"}, "e": []} "#);
    let x = x.unwrap();
    let a = x.get("a").items();
    assert_eq!(a.len(), 5);
    assert_eq!((a[0].num(), a[1].num()), (Some(1.0), Some(-25.0)));
    assert!(a[2].bool() && !a[3].bool());
    assert_eq!(a[4], Json::Null);
    assert_eq!(x.get("b").get("c").str(), "d");
    assert_eq!(x.get("e").items(), &[]);
    assert_eq!(x.get("none").get("deeper"), &Json::Null);

    let s = Json::parse(r#""a\"b\\c\/\n\t\u00e9\ud83d\ude00 ⌥…""#).unwrap();
    assert_eq!(s.str(), "a\"b\\c/\n\té😀 ⌥…");
    for bad in ["", "{", "[1,]", "{\"a\" 1}", "\"\\x\"", "\"\\ud800\\u0041\"", "1 2", "nul"] {
      assert_eq!(Json::parse(bad), None, "{bad}");
    }

    let tricky = "a\"b\\c\nd\u{1}é";
    assert_eq!(Json::parse(&json_str(tricky)).unwrap().str(), tricky);
  }

  /// A snapshot of Wavo's window on macOS, cut down: a radio button, a combo box, a title, a
  /// hidden element, a nameless group, a nameless leaf, a group with no frame and a closed menu.
  const WAVO: &str = r#"{"children":[
    {"bounds":{"height":16.0,"width":34.0,"x":783.0,"y":108.0},"name":"Wavo","role":"statictext","value":"Wavo"},
    {"bounds":{"height":48.0,"width":560.0,"x":520.0,"y":132.0},"role":"tablist","children":[
      {"bounds":{"height":48.0,"width":56.0,"x":653.5,"y":132.0},"name":"General","role":"radiobutton","states":["checked","selected"],"value":"1"},
      {"bounds":{"height":48.0,"width":56.0,"x":710.0,"y":132.0},"name":"Models","role":"radiobutton","value":"0"}]},
    {"bounds":{"height":24.0,"width":111.0,"x":939.0,"y":233.0},"name":"Microphone","role":"combobox","value":"Automatic"},
    {"name":"Hidden","role":"button","states":["offscreen"],"bounds":{"height":1.0,"width":1.0,"x":0.0,"y":0.0}},
    {"bounds":{"height":14.0,"width":14.0,"x":575.0,"y":109.0},"role":"group","children":[
      {"bounds":{"height":14.0,"width":14.0,"x":575.0,"y":109.0},"role":"group"}]},
    {"role":"tab","states":["selected"],"children":[
      {"bounds":{"height":458.0,"width":802.0,"x":5.0,"y":81.0},"name":"Terminal","role":"textfield"}]},
    {"bounds":{"height":0.0,"width":10.0,"x":5.0,"y":81.0},"name":"Flat","role":"button"},
    {"bounds":{"height":0.0,"width":0.0,"x":0.0,"y":900.0},"name":"File","role":"menu","children":[
      {"bounds":{"height":22.0,"width":24.0,"x":0.0,"y":878.0},"name":"Red","role":"radiobutton"}]}
  ]}"#;

  fn nodes() -> Vec<Node> {
    let mut out = Vec::new();
    for x in Json::parse(WAVO).unwrap().get("children").items() {
      flatten(x, 1, &mut out, &Place::default());
    }

    out
  }

  #[test]
  fn lines() {
    let lines: Vec<String> = nodes().iter().map(|x| x.to_string()).collect();
    assert_eq!(
      lines,
      [
        r#"  statictext "Wavo" 783,108 34x16"#,
        "  tablist 520,132 560x48",
        r#"    radiobutton "General" [checked selected] 654,132 56x48"#,
        r#"    radiobutton "Models" 710,132 56x48"#,
        r#"  combobox "Microphone" = "Automatic" 939,233 111x24"#,
        r#"  textfield "Terminal" 5,81 802x458"#,
      ]
    );

    let window = Node {
      depth: 0,
      id: "w-1".into(),
      app: "Wavo".into(),
      pid: 1,
      role: "window".into(),
      name: "a \"b\"\n".into(),
      value: String::new(),
      states: vec!["focused".into()],
      frame: [520.0, 100.0, 560.0, 593.0],
      popup: false,
      place: Place::default(),
      tray: false,
    };
    assert_eq!(window.to_string(), r#"Wavo: window "a \"b\"\n" [focused] 520,100 560x593"#);
    assert!(window.covers(520.0, 100.0) && window.covers(1079.0, 692.0));
    assert!(!window.covers(1080.0, 300.0) && !window.covers(600.0, 99.0));
    assert_eq!(cut(&"é".repeat(101)), format!("{}…", "é".repeat(100)));
    assert_eq!(cut("short"), "short");
  }

  #[test]
  fn names() {
    let nodes = nodes();
    let names = |x: &str| -> Vec<String> { find(&nodes, x).iter().map(|x| x.line()).collect() };
    assert_eq!(names("Models"), [r#"radiobutton "Models" 710,132 56x48"#]);
    assert_eq!(find(&nodes, "Models")[0].middle(), (738.0, 156.0));
    assert_eq!(names("micro"), [r#"combobox "Microphone" = "Automatic" 939,233 111x24"#]);
    // One exact match, though "Wavo" is the window's title too.
    assert_eq!(names("Wavo"), [r#"statictext "Wavo" 783,108 34x16"#]);
    assert!(names("Hidden").is_empty());
    assert_eq!(names("e").len(), 4);

    // The whole name ignoring case before a part of another's.
    let button = |name: &str| Node { depth: 1, name: name.into(), ..Node::default() };
    let saves = [button("Save as"), button("Save"), button("SAVE")];
    let found = |x: &str| -> Vec<&str> { find(&saves, x).iter().map(|x| &x.name[..]).collect() };
    assert_eq!(
      (found("Save"), found("save"), found("sav")),
      (vec!["Save"], vec!["Save", "SAVE"], vec!["Save as", "Save", "SAVE"])
    );

    // GTK 4's cell, its twin and its label in Files are one, as a row, its icon and its label are;
    // the next is another. A group whose name holds that of the buttons in it is one more element.
    let el = |depth: usize, role: &str, name: &str| Node {
      depth,
      role: role.into(),
      name: name.into(),
      ..Node::default()
    };
    let cells = [
      el(0, "window", "Home"),
      el(1, "cell", "Videos"),
      el(2, "cell", "Videos"),
      el(3, "statictext", "Videos"),
      el(1, "cell", "Music"),
      el(1, "statictext", "Videos"),
      el(1, "row", "Templates"),
      el(2, "image", "Templates"),
      el(2, "statictext", "Templates"),
      el(1, "group", "Delete options"),
      el(2, "button", "Delete permanently"),
      el(3, "statictext", "Delete permanently"),
      el(2, "button", "Delete to Trash"),
      el(1, "group", "Remove all"),
      el(2, "button", "Remove one"),
    ];
    let roles = |x: &str| find(&cells, x).iter().map(|x| x.role.clone()).collect::<Vec<_>>();
    assert_eq!(roles("Videos"), ["cell", "statictext"]);
    assert_eq!(roles("Templates"), ["row"]);
    assert_eq!(roles("Delete"), ["group", "button", "button"]);
    assert_eq!(roles("Remove"), ["group", "button"]);

    // Two windows: the first's elements, then the second's.
    let mut nodes = nodes;
    let window =
      |id: &str| Node { depth: 0, id: id.into(), role: "window".into(), ..Node::default() };
    nodes.insert(4, window("w-2"));
    nodes.insert(0, window("w-1"));
    let of = |x: &str| window_of(&nodes, find(&nodes, x)[0]).id.clone();
    assert_eq!((of("General"), of("Microphone")), ("w-1".into(), "w-2".into()));

    // A window's own: "e" in the second's only, after a raise.
    let names = |id: &str| -> Vec<String> {
      find(in_window(&nodes, id).unwrap(), "e").iter().map(|x| x.line()).collect()
    };
    assert_eq!(names("w-1").len() + names("w-2").len(), 4);
    assert!(names("w-2").iter().all(|x| !x.contains("General")));
    assert!(in_window(&nodes, "w-3").is_none());
  }

  #[test]
  fn stacking() {
    let out = r#"_NET_ACTIVE_WINDOW: window id # 0x1200007, 0x0
window 0x120029a 634 345 296 270
_NET_FRAME_EXTENTS:  not found.
_GTK_FRAME_EXTENTS = 6, 6, 5, 7
WM_TRANSIENT_FOR: window id # 0x1200007
_NET_WM_NAME = "Thunar"
window 0x1200007 636 320 648 489
_NET_FRAME_EXTENTS = 1, 1, 24, 1
_GTK_FRAME_EXTENTS:  not found.
WM_TRANSIENT_FOR:  not found.
_NET_WM_NAME = "a \"b\" \\"
window 0x2a00004 -26 7 870 568
_NET_FRAME_EXTENTS = 0, 0, 0, 0
_GTK_FRAME_EXTENTS = 26, 26, 23, 29
_NET_WM_NAME = "Shadow\\n\n\t\001"
window 0x800036 -1 0 1 1080
_NET_WM_NAME:  not found."#;
    let (active, all) = stack(out, 1.0);
    assert_eq!(active, "0x1200007");
    let lines: Vec<String> =
      all.iter().map(|c| format!("{} {} {}", c.id, c.owner, c.window.line())).collect();
    assert_eq!(
      lines,
      [
        r#"0x120029a 0x1200007 window "Thunar" 640,350 284x258"#,
        r#"0x1200007  window "a \"b\" \\" 635,296 650x514"#,
        r#"0x2a00004  window "Shadow\\n\n\t\u{1}" 0,30 818x516"#,
        "0x800036  window -1,0 1x1080"
      ]
    );

    // At 2x, in points: xfce4-terminal and its frame as X had them at 1012,858.
    let out = "window 0x2800003 1012 858 1636 814\n_NET_FRAME_EXTENTS = 12, 12, 58, 12\n";
    let (_, all) = stack(out, 2.0);
    assert_eq!(all[0].window.frame, [500.0, 400.0, 830.0, 442.0]);
  }

  #[test]
  fn menus() {
    let item =
      |depth, role: &str, frame| Node { depth, role: role.into(), frame, ..Node::default() };
    let nodes = [
      item(0, "window", [635.0, 296.0, 650.0, 514.0]),
      item(1, "menu", [640.0, 325.0, 41.0, 25.0]),
      item(2, "menuitem", [640.0, 352.0, 284.0, 25.0]),
      item(3, "statictext", [0.0, 0.0, 1.0, 1.0]),
      item(2, "menuitem", [640.0, 581.0, 284.0, 25.0]),
      item(1, "button", [644.0, 354.0, 31.0, 31.0]),
    ];
    let popup = [640.0, 350.0, 284.0, 258.0];
    assert!(in_menu(&nodes, &nodes[2], popup) && in_menu(&nodes, &nodes[4], popup));
    assert!(!in_menu(&nodes, &nodes[4], [640.0, 350.0, 284.0, 200.0]));
    assert!(!in_menu(&nodes, &nodes[5], popup) && !in_menu(&nodes, &nodes[0], popup));
  }

  /// Two icons as `TRAY` prints them, Wavo's menu cut, its layout as busctl gives it.
  const TRAY_ICONS: &str = r#"[
    {"service":"org.kde.StatusNotifierItem-7146-1","menu":"/MenuBar","app":"wavo-app","title":{"type":"s","data":"Wavo"},"layout":{"type":"u(ia{sv}av)","data":[7,[0,{"children-display":{"type":"s","data":"submenu"}},[
      {"type":"(ia{sv}av)","data":[105,{"label":{"type":"s","data":"Wavo v0.3.0 · Ctrl+Alt+Space"},"enabled":{"type":"b","data":false}},[]]},
      {"type":"(ia{sv}av)","data":[107,{"type":{"type":"s","data":"separator"}},[]]},
      {"type":"(ia{sv}av)","data":[111,{"label":{"type":"s","data":"Automatic"},"children-display":{"type":"s","data":"submenu"}},[
        {"type":"(ia{sv}av)","data":[112,{"label":{"type":"s","data":"Automatic"},"toggle-type":{"type":"s","data":"checkmark"},"toggle-state":{"type":"i","data":1}},[]]},
        {"type":"(ia{sv}av)","data":[113,{"label":{"type":"s","data":"System Default"},"toggle-state":{"type":"i","data":0}},[]]}]]},
      {"type":"(ia{sv}av)","data":[120,{"label":{"type":"s","data":"Hidden"},"visible":{"type":"b","data":false}},[]]},
      {"type":"(ia{sv}av)","data":[124,{"label":{"type":"s","data":"_Quit my__app"}},[]]}]]]}},
    {"service":":1.40","menu":"/org/ayatana/NotificationItem/nm/Menu","app":"nm-applet","title":null,"layout":{"type":"u(ia{sv}av)","data":[1,[0,{},[]]]}}
  ]"#;

  #[test]
  fn tray_icons() {
    let list = Json::parse(TRAY_ICONS).unwrap();
    let lines: Vec<String> =
      icons(&list, &|_| true).iter().map(|x| format!("{x} #{}", x.id)).collect();
    assert_eq!(
      lines,
      [
        r#"wavo-app: tray "Wavo" #org.kde.StatusNotifierItem-7146-1 /MenuBar"#,
        r#"  menu item "Wavo v0.3.0 · Ctrl+Alt+Space" [disabled] #105"#,
        r#"  menu "Automatic" #111"#,
        r#"    menu item "Automatic" [checked] #112"#,
        r#"    menu item "System Default" #113"#,
        r#"  menu item "Quit my_app" #124"#,
        "nm-applet: tray #:1.40 /org/ayatana/NotificationItem/nm/Menu",
      ]
    );

    let wavo = icons(&list, &|x| same_app(x, "Wavo-App", false));
    assert_eq!(wavo.len(), 6);
    assert_eq!(find(&wavo, "quit").iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["124"]);
  }

  /// What KWin's script lists on Plasma: its panel, Konsole on X11 over Konsole on Wayland, the
  /// desktop; and what agent-desktop lists of them, a Wayland window at 0,0.
  const KWIN_WINDOWS: &str = r#"[
    {"id":"{c3}","pid":23388,"title":"","frame":[0,1018,1920,62],"client":[0,1018,1920,62],"popup":false,"shown":true,"focused":false,"owner":""},
    {"id":"{55}","pid":25559,"title":"~ : bash — Konsole","frame":[544,291,911,496],"client":[544,319,911,468],"popup":false,"shown":true,"focused":true,"owner":""},
    {"id":"{85}","pid":24092,"title":"tmp : bash — Konsole","frame":[504,269,911,496],"client":[504,297,911,468],"popup":false,"shown":true,"focused":false,"owner":""},
    {"id":"{d8}","pid":23388,"title":"","frame":[0,0,1920,1080],"client":[0,0,1920,1080],"popup":false,"shown":true,"focused":false,"owner":""}
  ]"#;
  const AGENT_WINDOWS: &str = r#"[
    {"pid":24092,"title":"tmp : bash — Konsole","bounds":{"height":468.0,"width":911.0,"x":0.0,"y":0.0}},
    {"pid":23388,"title":"Desktop @ QRect(0,0 1920x1080) ","bounds":{"height":1080.0,"width":1920.0,"x":0.0,"y":0.0}},
    {"pid":23388,"title":"","bounds":{"height":62.0,"width":1920.0,"x":0.0,"y":1018.0}},
    {"pid":25559,"title":"~ : bash — Konsole","bounds":{"height":468.0,"width":911.0,"x":544.0,"y":319.0}},
    {"pid":99,"title":"gone"}
  ]"#;

  #[test]
  fn wayland_windows() {
    let screen: Vec<Shown> =
      Json::parse(KWIN_WINDOWS).unwrap().items().iter().map(Shown::parse).collect();
    let agent = Json::parse(AGENT_WINDOWS).unwrap();
    let found: Vec<Option<(usize, [f64; 2])>> = agent
      .items()
      .iter()
      .map(|w| matched(w, &screen).map(|(at, s)| (at, Place::new(w, s, &screen).shift)))
      .collect();
    // By title, by size (KWin titles Plasma's windows with nothing), none; X11's Konsole already
    // on the screen.
    assert_eq!(
      found,
      [
        Some((2, [504.0, 297.0])),
        Some((3, [0.0, 0.0])),
        Some((0, [0.0, 0.0])),
        Some((1, [0.0, 0.0])),
        None
      ]
    );

    // Twins of a process, title and size: neither is told.
    let mut twins = Json::parse(KWIN_WINDOWS).unwrap();
    if let Json::Arr(x) = &mut twins {
      x[1] = x[2].clone();
      if let Json::Obj(f) = &mut x[1] {
        f[0].1 = Json::Str("{86}".into());
      }
    }

    let twins: Vec<Shown> = twins.items().iter().map(Shown::parse).collect();
    assert!(matched(&agent.items()[0], &twins).is_none());

    let (active, all) = clients(&screen);
    assert_eq!(active, "{55}");
    let lines: Vec<String> = all.iter().map(|c| format!("{} {}", c.id, c.window.line())).collect();
    assert_eq!(lines[1], r#"{55} window "~ : bash — Konsole" 544,291 911x496"#);
    assert_eq!(lines.len(), 4);
  }

  /// `HYPRLAND_LIST`'s output, cut down: a pinned window, a tiled foot, a floating Konsole under a
  /// fullscreen window under a floating Dolphin, Konsole focused, a window on another workspace
  /// and one on the open special workspace.
  const HYPRCTL: &str = r#"[[
    {"address":"0xe","mapped":true,"hidden":false,"at":[10,10],"size":[200,100],"workspace":{"id":1},"floating":true,"pinned":true,"fullscreen":0,"title":"pinned","pid":9600},
    {"address":"0xa","mapped":true,"hidden":false,"at":[21,21],"size":[933,1038],"workspace":{"id":1},"floating":false,"pinned":false,"fullscreen":0,"title":"foot","pid":9716},
    {"address":"0xb","mapped":true,"hidden":false,"at":[250,150],"size":[1000,700],"workspace":{"id":1},"floating":true,"pinned":false,"fullscreen":0,"title":"~ : bash — Konsole","pid":9774},
    {"address":"0xf","mapped":true,"hidden":false,"at":[0,0],"size":[1920,1080],"workspace":{"id":1},"floating":false,"pinned":false,"fullscreen":2,"title":"full","pid":9800},
    {"address":"0xc","mapped":true,"hidden":false,"at":[300,200],"size":[900,600],"workspace":{"id":1},"floating":true,"pinned":false,"fullscreen":0,"title":"Home — Dolphin","pid":9879},
    {"address":"0xd","mapped":true,"hidden":false,"at":[0,0],"size":[500,500],"workspace":{"id":2},"floating":true,"pinned":false,"fullscreen":0,"title":"elsewhere","pid":9900},
    {"address":"0x10","mapped":true,"hidden":false,"at":[50,50],"size":[1820,980],"workspace":{"id":-98},"floating":false,"pinned":false,"fullscreen":0,"title":"special","pid":9950}
  ],{"address":"0xb","title":"~ : bash — Konsole"},[
    {"id":0,"activeWorkspace":{"id":1,"name":"1"},"specialWorkspace":{"id":-98,"name":"special:special"}}
  ]]"#;

  #[test]
  fn hyprland_windows() {
    let screen = hyprland(&Json::parse(HYPRCTL).unwrap()).unwrap();
    let ids: Vec<(&str, bool, bool)> =
      screen.iter().map(|s| (s.id.as_str(), s.shown, s.focused)).collect();
    let want = [
      ("0x10", true, false),
      ("0xe", true, false),
      ("0xd", false, false),
      ("0xc", true, false),
      ("0xf", true, false),
      ("0xb", true, true),
      ("0xa", true, false),
    ];
    assert_eq!(ids, want);
    assert_eq!(
      (screen[3].frame, screen[3].client),
      ([300.0, 200.0, 900.0, 600.0], screen[3].frame)
    );
    assert_eq!((screen[3].pid, screen[3].title.as_str()), (Some(9879.0), "Home — Dolphin"));

    let (active, all) = clients(&screen);
    let lines: Vec<String> = all.iter().map(|c| c.window.line()).collect();
    assert_eq!(active, "0xb");
    assert_eq!(lines[2], r#"window "Home — Dolphin" 300,200 900x600"#);
    assert_eq!(lines.len(), 6);
    assert!(hyprland(&Json::parse("[[],{}]").unwrap()).is_none());
  }

  /// GTK 4's Files on Wayland, cut down: its window and open main menu as trivm's GNOME Shell
  /// extension lists them, its snapshot with no bounds and its refmap.
  const GNOME_WINDOWS: &str = r#"[
    {"id":"31","pid":24270,"title":"","frame":[596,321,219,308],"client":[596,321,219,308],"popup":true,"shown":true,"focused":false,"owner":"28"},
    {"id":"28","pid":24270,"title":"Recent","frame":[548,281,890,550],"client":[548,281,890,550],"popup":false,"shown":true,"focused":true,"owner":""}
  ]"#;
  const FILES: &str = r#"{"children":[
    {"role":"button","name":"Back","ref_id":"@s1:e1"},
    {"role":"statictext","name":"Recent"},
    {"role":"button","name":"Main Menu","ref_id":"@s1:e2","children":[
      {"role":"menu","name":"Main Menu","children":[
        {"role":"menuitem","name":"New Window","ref_id":"@s1:e3"},
        {"role":"group","children":[
          {"role":"menuitem","name":"About Files","ref_id":"@s1:e4"}]}]}]},
    {"role":"button","name":"View Options","ref_id":"@s1:e5","children":[
      {"role":"menu","name":"View","children":[
        {"role":"menuitem","name":"Icons","ref_id":"@s1:e6","states":["hidden"]}]}]}
  ]}"#;
  const REFMAP: &str = r#"{
    "@e1":{"bounds":{"x":179.0,"y":0.0,"width":34.0,"height":34.0},"bounds_space":"window"},
    "@e2":{"bounds":{"x":133.0,"y":0.0,"width":34.0,"height":34.0},"bounds_space":"window"},
    "@e3":{"bounds":{"x":66.0,"y":71.0,"width":205.0,"height":32.0},"bounds_space":"window"},
    "@e4":{"bounds":{"x":66.0,"y":321.0,"width":205.0,"height":32.0},"bounds_space":"window"},
    "@e5":{"bounds":{"x":706.0,"y":0.0,"width":34.0,"height":34.0}}
  }"#;

  #[test]
  fn wayland_frames() {
    let screen: Vec<Shown> =
      Json::parse(GNOME_WINDOWS).unwrap().items().iter().map(Shown::parse).collect();
    let w = Json::parse(r#"{"pid":24270,"title":"Recent"}"#).unwrap();
    let (at, s) = matched(&w, &screen).unwrap();
    let mut place = Place::new(&w, s, &screen);
    assert_eq!((at, place.shift, place.origin), (1, [548.0, 281.0], Some([548.0, 281.0])));
    assert_eq!(place.popup, Some([596.0, 321.0, 219.0, 308.0]));
    place.refs = Json::parse(REFMAP).unwrap();

    let mut out = Vec::new();
    for x in Json::parse(FILES).unwrap().get("children").items() {
      flatten(x, 1, &mut out, &place);
    }

    // A frame in screen space only from the snapshot; the open menu's items centered in the
    // popup, the closed one's left out.
    let lines: Vec<String> = out.iter().map(|x| x.to_string()).collect();
    assert_eq!(
      lines,
      [
        r#"  button "Back" 727,281 34x34"#,
        r#"  button "Main Menu" 681,281 34x34"#,
        r#"    menu "Main Menu" 596,321 219x308"#,
        r#"      menuitem "New Window" 603,334 205x32"#,
        r#"      menuitem "About Files" 603,584 205x32"#,
      ]
    );

    // No popup: the menu is closed.
    place.popup = None;
    let mut out = Vec::new();
    flatten(&Json::parse(FILES).unwrap().get("children").items()[2], 1, &mut out, &place);
    assert_eq!(out.len(), 1);
  }

  #[test]
  fn plist() {
    assert_eq!(
      plist_strings(&["batch", r#"[{"a":"<&>"}]"#]),
      r#"<string>batch</string><string>[{"a":"&lt;&amp;&gt;"}]</string>"#
    );
  }

  /// Notepad's Edit menu open on Windows, cut down: the popup in the tree of its own window, which
  /// has it under the menu bar's group, and in Notepad's, which has it under another.
  const POPUP: &str = r#"{"bounds":{"height":0.0,"width":0.0,"x":0.0,"y":0.0},"name":"Popup","role":"window","states":["offscreen","modal"],"children":[
    {"bounds":{"height":516.0,"width":232.0,"x":85.0,"y":100.0},"role":"menu","children":[
      {"bounds":{"height":29.0,"width":222.0,"x":90.0,"y":513.0},"name":"Select all","role":"menuitem"}]}]}"#;
  const BAR: &str =
    r#"{"bounds":{"height":33.0,"width":1428.0,"x":32.0,"y":68.0},"role":"group","children":[%]}"#;

  #[test]
  fn apps() {
    let same =
      [("Notepad.exe", "Notepad"), ("Notepad.exe", "notepad.EXE"), ("explorer.exe", "Explorer")];
    for (app, name) in same.into_iter().chain([("Wavo", "wavo"), ("ñexe", "ñexe")]) {
      assert!(same_app(app, name, true), "{app} {name}");
    }

    for (app, name) in [("Notepad.exe", "Note"), ("Wavo", "Wavo.app"), ("exe", "")] {
      assert!(!same_app(app, name, true), "{app} {name}");
    }

    // Elsewhere the name is the app's whole.
    assert!(same_app("Wavo", "WAVO", false) && !same_app("foo", "foo.exe", false));
  }

  #[test]
  fn tips() {
    // Notepad's tip: a window of its own, PopupHost, its top with a frame, and in Notepad's too.
    let tip = r#"{"bounds":{"height":9.0,"width":21.0,"x":296.0,"y":172.0},"name":"Saved","role":"window","children":[
      {"bounds":{"height":32.0,"width":142.0,"x":450.0,"y":261.0},"name":"Got it","role":"button"}]}"#;
    let host = r#"{"bounds":{"height":32.0,"width":287.0,"x":176.0,"y":140.0},"name":"PopupHost","role":"group","children":[%]}"#;
    let snapshot = |x: &str| {
      Json::parse(&format!(r#"{{"complete":true,"tree":{{"children":[{x}]}}}}"#)).unwrap()
    };
    let window = |name: &str| Node { role: "window".into(), name: name.into(), ..Node::default() };

    let mut nodes = Vec::new();
    add(&mut nodes, window("PopupHost"), &snapshot(tip));
    add(&mut nodes, window("Untitled - Notepad"), &snapshot(&host.replace('%', tip)));
    once(&mut nodes);
    let lines: Vec<String> = nodes.iter().map(|x| x.to_string()).collect();
    assert_eq!(
      lines,
      [
        r#"window "PopupHost" 0,0 0x0"#,
        r#"  window "Saved" 296,172 21x9"#,
        r#"    button "Got it" 450,261 142x32"#,
        r#"window "Untitled - Notepad" 0,0 0x0"#,
        r#"  group "PopupHost" 176,140 287x32"#,
      ]
    );
    assert_eq!(find(&nodes, "Got it").len(), 1);

    // A popup's own app's window never covers it; another's does.
    let at = |id: &str, pid: u32, name: &str, frame: [f64; 4]| Node {
      id: id.into(),
      pid,
      frame,
      ..window(name)
    };
    let popup = at("1", 7, "PopupHost", [250.0, 150.0, 300.0, 120.0]);
    let explorer = at("2", 8, "Documents - File Explorer", [0.0, 0.0, 800.0, 560.0]);
    let notepad = at("4", 7, "Untitled - Notepad", [100.0, 100.0, 600.0, 400.0]);
    let point = (400.0, 200.0);
    let id = |w: Option<&Node>| w.map(|x| x.id.clone());
    for stack in [[&notepad, &popup], [&popup, &notepad]] {
      let stack: Vec<Node> = stack.into_iter().cloned().collect();
      assert_eq!(id(top(&stack, &popup, point)), Some("1".into()));
    }

    let stack = [explorer.clone(), popup.clone(), notepad.clone()];
    assert_eq!(id(top(&stack, &popup, point)), Some("2".into()));
    assert_eq!(id(top(&stack, &notepad, point)), Some("2".into()));

    // Of two windows of its app, either may be another's, in front of it.
    let other = Node { id: "5".into(), ..notepad.clone() };
    let stack = [other, popup.clone(), notepad];
    assert_eq!(id(top(&stack, &popup, point)), Some("5".into()));
  }

  #[test]
  fn popups() {
    let window = |id: &str, focused: bool| Node {
      id: id.into(),
      role: "window".into(),
      states: if focused { vec!["focused".into()] } else { vec![] },
      ..Node::default()
    };
    let tree = |json: &str, out: &mut Vec<Node>| {
      flatten(&Json::parse(json).unwrap(), 1, out, &Place::default())
    };

    let mut nodes = vec![window("w-1", false)];
    tree(&BAR.replace('%', POPUP), &mut nodes);
    nodes.push(window("w-2", true));
    let host = r#"{"bounds":{"height":536.0,"width":252.0,"x":75.0,"y":98.0},"name":"PopupHost","role":"group","children":[%]}"#;
    tree(&host.replace('%', POPUP), &mut nodes);
    let item = r#"{"bounds":{"height":32.0,"width":44.0,"x":85.0,"y":68.0},"name":"Edit","role":"menuitem"}"#;
    tree(&BAR.replace('%', item), &mut nodes);
    // A window of the same controls behind: they're no popup's, all listed.
    nodes.push(window("w-3", false));
    tree(&BAR.replace('%', item), &mut nodes);

    once(&mut nodes);
    let lines: Vec<String> = nodes.iter().map(|x| x.to_string()).collect();
    assert_eq!(
      lines,
      [
        "window 0,0 0x0",
        "  group 32,68 1428x33",
        "    menu 85,100 232x516",
        r#"      menuitem "Select all" 90,513 222x29"#,
        "window [focused] 0,0 0x0",
        r#"  group "PopupHost" 75,98 252x536"#,
        "  group 32,68 1428x33",
        r#"    menuitem "Edit" 85,68 44x32"#,
        "window 0,0 0x0",
        "  group 32,68 1428x33",
        r#"    menuitem "Edit" 85,68 44x32"#,
      ]
    );

    // The popup's window is in front, listed before the focused one; the one after isn't. Two
    // "Edit"s are, in two windows.
    let [popup, focused, behind] = [0, 4, 8].map(|i| in_front(&nodes, &nodes[i]));
    assert!(popup && focused && !behind);
    assert_eq!((find(&nodes, "Select all").len(), find(&nodes, "Edit").len()), (1, 2));
  }
}
