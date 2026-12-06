// Copyright (c) vladkens | MIT License | https://github.com/vladkens/trivm
//! trivm: macOS, Linux and Windows VMs on Apple silicon for coding agents to test apps in. A
//! macOS or Linux VM runs in a process of its own (`vz.rs`), a Windows VM is QEMU's (`qemu.rs`);
//! commands and files go through SSH (`ssh.rs`), the screen is read and driven from the host
//! (`display.rs`, QMP for QEMU), `create` installs a system (`system.rs`, `windows.rs`,
//! `cinnamon.rs`), `clone` and `run` copy one (`clone.rs`), `os grant` and `os sip` give the app
//! under test its macOS permissions (`permissions.rs`), `ui` reads the desktop's elements
//! (`ui.rs`), and `mic` plays a file into the guest's microphone (`mic.rs`).

mod apfs;
mod args;
mod cinnamon;
mod clone;
mod dbus;
mod display;
mod mic;
mod permissions;
mod qcow2;
mod qemu;
mod ssh;
mod system;
mod ui;
mod vm;
mod vz;
mod windows;

use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Output, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};

use args::Cmd;
use vm::{Os, Vm};

fn main() -> ExitCode {
  if env::var_os(ssh::ASKPASS).is_some() {
    println!("{}", vm::PASSWORD);
    return ExitCode::SUCCESS;
  }

  match start_cli() {
    Ok(code) => code,
    Err(e) => {
      eprintln!("trivm: {e}");
      ExitCode::FAILURE
    }
  }
}

fn start_cli() -> io::Result<ExitCode> {
  // A command ended by a signal exits as a shell has it: 128 + the signal.
  let status = |x: std::process::ExitStatus| {
    let code = x.code().or(x.signal().map(|x| 128 + x)).unwrap_or(1);
    ExitCode::from(code.clamp(0, 255) as u8)
  };

  match args::parse(env::args().skip(1))? {
    Cmd::Help(cmd) => print!("{}", args::help(cmd.as_deref())),
    Cmd::Version => println!("trivm {}", env!("CARGO_PKG_VERSION")),
    Cmd::Create { system, name, cpus, memory, disk, screen } => {
      system::find(&system)?;
      name.as_deref().map(vm::named).transpose()?;
      signed()?;
      system::create(&system, name, cpus, memory, disk, screen.as_deref())?;
    }
    Cmd::Start { vm } => start(&vm)?,
    Cmd::Stop { vm, force } => stop(&Vm::open(&vm)?, force)?,
    Cmd::List => list()?,
    Cmd::Delete { vm } => {
      let vm = Vm::open(&vm)?;
      delete(&vm, data_ino(&vm), false)?;
    }
    Cmd::Clone { vm, name } => _ = clone::clone(&vm, &name, vm::random_mac()?, |_| Ok(()))?,
    Cmd::Run { vm, cmd } => return Ok(status(clone::run(&vm, &cmd)?)),
    Cmd::Sip { vm, on } => permissions::sip(&vm, on)?,
    Cmd::Grant { vm, app, services } => permissions::grant(&vm, &app, &services)?,
    Cmd::Open { vm } => {
      if Vm::open(&vm)?.pid().is_none() {
        start(&vm)?;
      }

      ask(&Vm::open(&vm)?, "open", "")?;
    }
    Cmd::Exec { vm, cmd } => return Ok(status(ssh::exec(&Vm::open(&vm)?, &cmd)?)),
    Cmd::Ssh { vm } => return Ok(status(ssh::interactive(&Vm::open(&vm)?)?)),
    Cmd::Cp { src, dst } => return Ok(status(ssh::cp(&src, &dst)?)),
    Cmd::Ip { vm } => println!("{}", ssh::address(&Vm::open(&vm)?)?),
    Cmd::Shot { vm, file, full } => {
      let vm = Vm::open(&vm)?;
      let path = match file {
        Some(x) => std::path::absolute(x)?,
        None => env::temp_dir().join(format!("trivm-{}-{}.png", vm.name, unix_ms())),
      };

      ask(&vm, if full { "shot full" } else { "shot" }, &path.to_string_lossy())?;
      println!("{}", path.display());
    }
    Cmd::Click { vm, x, y, right, double } => {
      let (button, clicks) = (if right { "right" } else { "left" }, if double { 2 } else { 1 });
      ask(&Vm::open(&vm)?, &format!("click {x} {y} {button} {clicks}"), "")?;
    }
    Cmd::Move { vm, x, y } => _ = ask(&Vm::open(&vm)?, &format!("move {x} {y}"), "")?,
    Cmd::Drag { vm, from: (x, y), to: (x2, y2) } => {
      ask(&Vm::open(&vm)?, &format!("drag {x} {y} {x2} {y2}"), "")?;
    }
    Cmd::Scroll { vm, x, y, n } => {
      let vm = Vm::open(&vm)?;
      if vm.config.os() == Os::Macos {
        return Err(bad("a macOS VM takes no wheel from VZ's pointer: scroll with keys there"));
      }

      ask(&vm, &format!("scroll {x} {y} {n}"), "")?;
    }
    Cmd::Type { vm, text } => _ = ask(&Vm::open(&vm)?, "type", &text)?,
    Cmd::Key { vm, keys, hold: None } => _ = ask(&Vm::open(&vm)?, &format!("key {keys}"), "")?,
    Cmd::Key { vm, keys, hold: Some(down) } => hold(&Vm::open(&vm)?, &keys, down)?,
    Cmd::Mic { vm, file } => mic::mic(&vm, file.as_deref())?,
    Cmd::Ui { vm, app, wait } => ui::ui(&vm, app.as_deref(), wait)?,
    Cmd::ClickName { vm, name, app, right, double, wait } => {
      ui::click(&vm, &name, app.as_deref(), right, double, wait)?;
    }
    Cmd::Serve { vm, recovery } => {
      signed()?;
      vz::serve(Vm::open(&vm)?, recovery)?;
    }
    Cmd::Reap => clone::reap()?,
    Cmd::Listen { vm } => mic::listen(&vm)?,
    Cmd::Unhold { vm, at } => unhold(&Vm::open(&vm)?, at)?,
  }

  Ok(ExitCode::SUCCESS)
}

pub fn bad(msg: impl Into<String>) -> io::Error {
  io::Error::other(msg.into())
}

/// A request to the VM's process: trivm's own for VZ, QEMU's QMP for Windows.
pub fn ask(vm: &Vm, req: &str, body: &str) -> io::Result<String> {
  match vm.config.os() {
    Os::Windows => qemu::ask(vm, req, body),
    _ => vz::ask(vm, req, body),
  }
}

/// The output of `cmd`, which must succeed; when it fails, the error has its stderr.
pub fn run(cmd: &mut Command) -> io::Result<Vec<u8>> {
  let out = cmd.output();
  checked(cmd, out)
}

/// [run] with `input` written to the command's stdin, beside the reads of its output, so a full
/// pipe holds neither up.
pub fn run_with(cmd: &mut Command, input: &[u8]) -> io::Result<Vec<u8>> {
  let child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
  let out = child.and_then(|mut x| {
    let stdin = x.stdin.take();
    thread::scope(|s| {
      s.spawn(|| stdin.map(|mut x| x.write_all(input)));
      x.wait_with_output()
    })
  });
  checked(cmd, out)
}

fn checked(cmd: &Command, out: io::Result<Output>) -> io::Result<Vec<u8>> {
  let name = cmd.get_program().to_string_lossy().into_owned();
  let out = match out {
    Ok(x) => x,
    Err(e) if e.kind() == io::ErrorKind::NotFound => {
      return Err(io::Error::new(e.kind(), format!("{name} not found")));
    }
    Err(e) => return Err(bad(format!("{name}: {e}"))),
  };

  if !out.status.success() {
    let err = String::from_utf8_lossy(&out.stderr);
    let err = if err.trim().is_empty() { String::from_utf8_lossy(&out.stdout) } else { err };
    return Err(bad(format!("{name} failed ({}): {}", out.status, err.trim())));
  }

  Ok(out.stdout)
}

fn unix_ms() -> u128 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|x| x.as_millis())
    .unwrap_or(0)
}

const ENTITLEMENTS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.virtualization</key><true/></dict></plist>
"#;

/// VZ runs only in a binary signed with the virtualization entitlement: trivm signs itself ad hoc
/// the first time (a copy signed, then renamed over the running binary) and runs again. The binary
/// is the file a symlink to it names: `current_exe` is the path trivm was run by.
fn signed() -> io::Result<()> {
  let exe = env::current_exe()?.canonicalize()?;
  let out =
    Command::new("codesign").args(["-d", "--entitlements", "-", "--xml"]).arg(&exe).output()?;
  if String::from_utf8_lossy(&out.stdout).contains("com.apple.security.virtualization") {
    return Ok(());
  }

  if env::var_os("TRIVM_SIGNED").is_some() {
    return Err(bad(format!(
      "{} lacks the virtualization entitlement after signing",
      exe.display()
    )));
  }

  let plist = vm::cache_dir().join("entitlements.plist");
  vm::made(&vm::cache_dir())?;
  fs::write(&plist, ENTITLEMENTS)?;
  let copy = exe.with_extension(format!("signing{}", std::process::id()));
  fs::copy(&exe, &copy)?;
  run(
    Command::new("codesign")
      .args(["--force", "--sign", "-", "--entitlements"])
      .arg(&plist)
      .arg(&copy),
  )?;
  fs::rename(&copy, &exe)?;
  eprintln!("trivm: signed {} with the virtualization entitlement", exe.display());
  Err(Command::new(&exe).args(env::args_os().skip(1)).env("TRIVM_SIGNED", "1").exec())
}

// MARK: Keys held

/// How long `key --down`'s keys stay down at most: a run that fails before its `key --up` leaves
/// none down for good, which the guest would repeat.
const HOLD: Duration = Duration::from_secs(60);

/// `key --down` and `--up`: the keys pressed and left down, or let go with those held. The VM's
/// `keys` has them and the time they go (ms since 1970) for `_keys`, which `--down` starts. One
/// hold at a time: a `--down` lets the last one's keys go first, as a run that failed left them.
fn hold(vm: &Vm, keys: &str, down: bool) -> io::Result<()> {
  display::combo(keys)?;
  let path = vm.state("keys");
  let _lock = keys_lock(vm)?;
  if !down {
    ask(vm, &format!("key {keys} up"), "")?;
  }

  if let Some((_, held)) = held(&path)
    && (down || held != keys)
  {
    ask(vm, &format!("key {held} up"), "")?;
  }

  vm::gone(fs::remove_file(&path))?;
  if !down {
    return Ok(());
  }

  let at = unix_ms() + HOLD.as_millis();
  fs::write(&path, format!("{at} {keys}\n"))?;
  let log = fs::OpenOptions::new().create(true).append(true).open(vm.state("log"))?;
  let mut cmd = Command::new(env::current_exe()?);
  cmd.args(["_keys", &vm.name, &at.to_string()]).stdin(Stdio::null()).stdout(Stdio::null());
  detach(cmd.stderr(log));
  let pressed = cmd.spawn().and_then(|_| ask(vm, &format!("key {keys} down"), ""));
  if pressed.is_err() {
    let _ = fs::remove_file(&path);
  }

  pressed.map(|_| ())
}

/// The time the keys held go and the keys, from the VM's `keys`.
fn held(path: &Path) -> Option<(u128, String)> {
  let text = fs::read_to_string(path).ok()?;
  let (at, keys) = text.trim().split_once(' ')?;
  Some((at.parse().ok()?, keys.to_string()))
}

/// Taken while `keys` is read and written.
fn keys_lock(vm: &Vm) -> io::Result<fs::File> {
  vm::made(&vm.state_dir)?;
  let f = fs::File::create(vm.state("keys.lock"))?;
  f.lock()?;
  Ok(f)
}

/// `_keys <vm> <at>`: lets the keys held go at `at` unless the hold is over or another `--down`
/// has made one of its own, which its own `_keys` ends.
fn unhold(vm: &Vm, at: u128) -> io::Result<()> {
  let path = vm.state("keys");
  loop {
    if held(&path).is_none_or(|(x, _)| x != at) {
      return Ok(());
    }

    let now = unix_ms();
    if now >= at {
      break;
    }

    thread::sleep(Duration::from_millis((at - now).min(250) as u64));
  }

  let _lock = keys_lock(vm)?;
  let Some((x, keys)) = held(&path) else { return Ok(()) };
  if x != at {
    return Ok(());
  }

  fs::remove_file(&path)?;
  eprintln!("trivm: {keys} held for {} s; let go", HOLD.as_secs());
  ask(vm, &format!("key {keys} up"), "").map(|_| ())
}

// MARK: Lifecycle

/// Starts the VM's process unless it runs, and waits until the guest answers SSH and its desktop
/// is up; a new VM's first boot sets it up.
pub fn start(name: &str) -> io::Result<()> {
  let _one = one_start(&Vm::open(name)?)?;
  // One start sets a new VM up; another waits for it, then finds the VM set up: Windows' setup
  // restarts the VM, which two at once would race.
  let (setup, mut vm) = loop {
    let setup = Vm::open(name)?.setting_up(true)?;
    let vm = Vm::open(name)?;
    if vm.holds(&setup)? {
      break (setup, vm);
    }
  };

  let boots = vm.pid().is_none();
  if boots {
    match vm.config.os() {
      Os::Windows => {
        let cds = system::windows_cds(&vm)?;
        spawn_qemu(&mut vm, &cds)?
      }
      _ => spawn(&vm, false)?,
    }
  } else {
    // Another start runs it: its config, Windows' port among it, is saved once its VM runs.
    let t = Instant::now();
    while !ask(&vm, "status", "").is_ok_and(|x| x == "running") && t.elapsed().as_secs() < 60 {
      thread::sleep(Duration::from_millis(200));
    }

    // A VM deleted meanwhile and made again of the name is set up by its own start.
    vm = Vm::open(name)?;
    if !vm.holds(&setup)? {
      return Err(bad(format!("{name} was deleted meanwhile; see trivm list")));
    }
  }

  match (vm.setup, vm.config.os()) {
    (true, Os::Macos) => system::macos_setup(&vm)?,
    (true, Os::Linux) => system::linux_setup(&vm)?,
    (true, Os::Windows) => system::windows_setup(&mut vm)?,
    (false, _) => ssh::wait(&vm, Duration::from_secs(300))?,
  }

  // Unlocked at a boot of this start's only: a restart would close what a running VM runs. The
  // lock goes off again after it: at a boot that came up locked, it didn't take.
  if vm.config.os() == Os::Macos {
    system::macos_idle(&vm)?;
    if boots && system::macos_unlock(&vm)? {
      system::macos_idle(&vm)?;
    }
  }

  system::desktop(&vm)?;
  // The scale of a VM this start booted or sets up: a running VM's screen is the one it booted
  // with, and a new scale would log Cinnamon's and Plasma's sessions out.
  if vm.config.os() == Os::Linux && (boots || vm.setup) {
    system::linux_scale(&vm)?;
  }

  // The screen of a QEMU this start ran, or Windows' setup restarted; a running VM's may differ.
  if vm.config.os() == Os::Windows && vm.gpu && (boots || vm.setup) {
    let (w, h) = (vm.config.screen().width, vm.config.screen().height);
    let was = ssh::output(&vm, &windows::screen(w, h))?;
    if !was.is_empty() {
      eprintln!("{name}: Windows drew {was}, set to {w}x{h}");
    }
  }

  // Set up only once the desktop is up: a setup that didn't bring it up runs again next time.
  if vm.setup {
    vm.setup = false;
    vm.save()?;
  }

  eprintln!("{name} is up at {}", ssh::address(&vm)?);
  Ok(())
}

/// Runs a Windows VM's QEMU, then its microphone's listener, which ends with it: at a start, and
/// again at the restart that ends Windows' setup.
pub fn spawn_qemu(vm: &mut Vm, cds: &[PathBuf]) -> io::Result<()> {
  qemu::spawn(vm, cds)?;
  mic::spawn(vm)
}

/// Waits for another start of the VM to end, and keeps others waiting while the file returned is
/// open: a start's restart of macOS, after its setup or to unlock it, would fail another's SSH.
fn one_start(vm: &Vm) -> io::Result<fs::File> {
  vm::made(&vm.state_dir)?;
  let path = vm.state("start.lock");
  let f = fs::OpenOptions::new().create(true).append(true).open(&path)?;
  match f.try_lock() {
    Ok(()) => {}
    Err(fs::TryLockError::WouldBlock) => {
      eprintln!("waiting for another start of {}", vm.name);
      f.lock()?;
    }
    Err(fs::TryLockError::Error(e)) => return Err(e),
  }

  // A `delete` meanwhile removed it; a VM made again of the name has one of its own.
  match fs::metadata(&path).map(|x| x.ino()).ok() == Some(f.metadata()?.ino()) {
    true => Ok(f),
    false => Err(bad(format!("{} was deleted meanwhile; see trivm list", vm.name))),
  }
}

/// Runs the VM's process in a session of its own, macOS's from recoveryOS with `recovery`, and
/// waits until the VM runs, in it or in another `start`'s, whose lock makes this one exit.
pub fn spawn(vm: &Vm, recovery: bool) -> io::Result<()> {
  let name = &vm.name;
  vm::made(&vm.state_dir)?;
  let log = fs::OpenOptions::new().create(true).append(true).open(vm.state("log"))?;
  let mut cmd = Command::new(env::current_exe()?);
  cmd
    .args(["_run", name])
    .args(recovery.then_some("--recovery"))
    .env_remove("TRIVM_SIGNED")
    .stdin(Stdio::null())
    .stdout(log.try_clone()?)
    .stderr(log);
  detach(&mut cmd);
  let mut child = cmd.spawn()?;

  let t = Instant::now();
  loop {
    if let Some(code) = child.try_wait()?
      && vm.pid().is_none()
    {
      let log = fs::read_to_string(vm.state("log")).unwrap_or_default();
      let tail: Vec<_> = log.lines().rev().take(5).collect();
      let tail: Vec<_> = tail.into_iter().rev().collect();
      return Err(bad(format!("{name} didn't start ({code}):\n{}", tail.join("\n"))));
    }

    if vz::ask(vm, "status", "").is_ok_and(|x| x == "running") {
      return Ok(());
    }

    if t.elapsed() > Duration::from_secs(120) {
      return Err(bad(format!(
        "{name} didn't start in 2 minutes; see {}",
        vm.state("log").display()
      )));
    }

    thread::sleep(Duration::from_millis(300));
  }
}

/// Makes `cmd` run in a session of its own, out of the terminal's reach: Ctrl+C or the terminal
/// closed don't end it.
pub fn detach(cmd: &mut Command) {
  // SAFETY: setsid is async-signal-safe.
  unsafe { cmd.pre_exec(|| if setsid() < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }) };
}

unsafe extern "C" {
  fn setsid() -> i32;
}

/// Keeps the Mac from idle sleep while the process `pid`, a VM's, runs: `caffeinate` detached, and
/// with no stdio of ours, which would keep a pipe from `trivm` open until the VM stops.
pub fn awake(pid: u32) {
  let mut cmd = Command::new("caffeinate");
  cmd.args(["-i", "-w", &pid.to_string()]);
  cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
  detach(&mut cmd);
  let _ = cmd.spawn();
}

/// Shuts the guest down from inside, or by its power button when its SSH doesn't answer, or with
/// `force` stops it at once; waits for the process.
pub fn stop(vm: &Vm, force: bool) -> io::Result<()> {
  // A starting Windows VM's pid and port are its start's until QEMU runs: read once it does. One
  // stuck starting is killed only with --force.
  let started;
  let vm = match vm.config.os() {
    Os::Windows if vm.pid().is_some() => {
      if !qemu::started(vm) {
        if !force {
          return Err(bad(format!("{} is still starting; stop it with --force", vm.name)));
        }

        qemu::cancel(vm)?;
      }

      started = Vm::open(&vm.name)?;
      &started
    }
    _ => vm,
  };

  let Some(pid) = vm.pid() else { return Ok(()) };
  // Gone once its process no longer holds the lock: the VM started again meanwhile isn't this one.
  let gone = |secs: u64| {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
      if vm.pid() != Some(pid) {
        return true;
      }

      thread::sleep(Duration::from_millis(300));
    }

    false
  };

  if !force {
    let cmd = match vm.config.os() {
      Os::Macos => format!("{}sudo -n shutdown -h now", system::MAC_NO_REOPEN),
      // Past the desktop's inhibitors: GNOME's session blocks a shutdown while an app has unsaved
      // work, and systemd refuses it then.
      Os::Linux => "sudo -n systemctl poweroff -i".into(),
      Os::Windows => "shutdown /s /t 0".into(),
    };

    // Not waited for: a guest that hangs in it is still stopped after 2 minutes.
    let up = ssh::answers(vm);
    let mut child = None;
    if up {
      let mut ssh = ssh::ssh(vm)?;
      ssh.args(["--", &cmd]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
      // Its error read as it comes, so a full pipe doesn't hold ssh up.
      child = ssh.spawn().ok().map(|mut x| {
        let err = x.stderr.take().map(|mut e| {
          thread::spawn(move || {
            let mut text = String::new();
            let _ = e.read_to_string(&mut text);
            text
          })
        });
        (x, err)
      });
    }

    // The power button for a guest whose SSH doesn't answer or whose command failed, and for
    // Windows, whose forwarded port answers before its SSH does. macOS asks first; a VM process
    // busy answers late.
    let button = || {
      let _ = match vm.config.os() {
        Os::Windows => ask(vm, "stop", ""),
        _ => vz::ask_within(vm, "stop", "", Duration::from_secs(5)),
      };

      if vm.config.os() == Os::Macos {
        let _ = shut_down(vm);
      }
    };

    let mut pressed = !up || vm.config.os() == Os::Windows;
    if pressed {
      button();
    }

    // systemd gives each service 90 s to end: Cinnamon's took that long.
    let (t, mut said) = (Instant::now(), false);
    let down = loop {
      if gone(1) {
        break true;
      }

      if !pressed && let Some((status, err)) = child.as_mut().and_then(failed) {
        eprintln!("{}: its shutdown failed ({status}): {err}; pressing its power button", vm.name);
        button();
        pressed = true;
      }

      match t.elapsed().as_secs() {
        120.. => break false,
        20.. if !said => {
          eprintln!("waiting for {} to shut down, stopped at once after 2 minutes", vm.name);
          said = true;
        }
        _ => {}
      }
    };

    if let Some((mut x, _)) = child {
      let _ = x.kill();
      let _ = x.wait();
    }

    if down {
      return Ok(());
    }

    eprintln!("{} didn't shut down in 2 minutes; stopping it at once", vm.name);
  }

  // A VM process busy with a long request answers late; SIGKILL follows anyway.
  let _ = match vm.config.os() {
    Os::Windows => ask(vm, "kill", ""),
    _ => vz::ask_within(vm, "kill", "", Duration::from_secs(5)),
  };

  if !gone(15) {
    vm::signal(pid, 9);
    if !gone(5) {
      return Err(bad(format!("{} didn't stop; its process is {pid}", vm.name)));
    }
  }

  Ok(())
}

/// The status and error of a shutdown command that failed, once it has; not ssh's own 255, as the
/// guest going down may close the connection under it.
fn failed((child, err): &mut (Child, Option<JoinHandle<String>>)) -> Option<(ExitStatus, String)> {
  let status = child.try_wait().ok()??;
  if status.success() || status.code() == Some(255) {
    return None;
  }

  let err = err.take()?.join().unwrap_or_default();
  Some((status, err.trim().to_string()))
}

/// Answers macOS's question at its power button, which VZ has no API for: Shut Down, read with
/// Vision and clicked while it shows (a click while the dialog fades in is lost). 30 reads, not
/// 30 s: Vision's first read in a newly installed trivm takes half a minute.
fn shut_down(vm: &Vm) -> io::Result<()> {
  let shot = env::temp_dir().join(format!("trivm-{}-stop.png", vm.name));
  // A VM process that doesn't answer is left to the kill after.
  let ask = |req: &str, body: &str| vz::ask_within(vm, req, body, Duration::from_secs(10));
  let mut clicked = false;
  for _ in 0..30 {
    ask("shot", &shot.to_string_lossy())?;
    match permissions::find_text(&shot, "Shut Down")? {
      Some((x, y)) => {
        ask(&format!("click {x} {y} left 1"), "")?;
        clicked = true;
        thread::sleep(Duration::from_secs(3));
      }
      None if clicked => break,
      None => thread::sleep(Duration::from_secs(1)),
    }
  }

  let _ = fs::remove_file(&shot);
  Ok(())
}

/// Stops the VM whose data folder is `was` at once and removes it, holding its lock: it can't start
/// or be cloned meanwhile, and one being made, cloned or set up isn't removed under it; with `new`,
/// only while it isn't set up, as a create's whose first start failed.
fn delete(vm: &Vm, was: Option<u64>, new: bool) -> io::Result<()> {
  // A start setting the VM up restarts it, unheld between its two processes. The lock is checked
  // to be on the mark of the VM `was` names, not on one made again of its name.
  let setup = vm.setting_up(false)?;
  if !vm.holds(&setup)? || data_ino(vm) != was {
    return Err(bad(format!("{} was deleted meanwhile; see trivm list", vm.name)));
  }

  if new && setup.is_none() {
    return Err(bad(format!("{} was set up meanwhile", vm.name)));
  }

  stop(vm, true)?;
  remove(vm, was)
}

/// Removes the VM under its lock if its data folder is the one it had (`was`, none if a delete cut
/// short removed it): another may have removed it meanwhile and made one of its name, which stays.
fn remove(vm: &Vm, was: Option<u64>) -> io::Result<()> {
  // A full disk with no lock's file, its state folder gone, and no process, which would make it.
  let _lock = match vm.take() {
    Err(e) if e.raw_os_error() == Some(28) && !vm.state("pid").exists() => None,
    x => Some(x?),
  };

  if data_ino(vm) != was {
    return Err(bad(format!("{} was deleted meanwhile; see trivm list", vm.name)));
  }

  vm.remove()
}

fn data_ino(vm: &Vm) -> Option<u64> {
  fs::metadata(&vm.dir).map(|x| x.ino()).ok()
}

fn list() -> io::Result<()> {
  let vms = Vm::all()?;
  if vms.is_empty() {
    eprintln!("no VMs; trivm create <system> makes one");
    return Ok(());
  }

  // As wide as the longest name and system, such as `ubuntu-24.04-cinnamon`.
  let name = vms.iter().map(|x| x.name.len()).fold(16, usize::max);
  let system = vms.iter().map(|x| x.config.system.len()).fold(14, usize::max);
  println!(
    "{:<name$} {:<system$} {:<9} {:<15} {:>4} {:>6} {:>8}",
    "NAME", "SYSTEM", "STATE", "IP", "CPUS", "MEMORY", "DISK"
  );
  for vm in vms {
    let c = &vm.config;
    let state = match (vm.pid().is_some(), vm.setup) {
      (true, _) => "running",
      (false, true) => "new",
      (false, false) => "stopped",
    };

    let ip = vm.pid().and(ssh::address(&vm).ok()).unwrap_or_default();
    let (memory, disk) = (format!("{}G", c.memory), vm::size(&vm.path("disk.img")));
    println!(
      "{:<name$} {:<system$} {state:<9} {ip:<15} {:>4} {memory:>6} {disk:>8}",
      vm.name, c.system, c.cpus
    );
  }

  Ok(())
}

#[cfg(test)]
mod tests {
  use std::process;

  use super::*;
  use crate::vm::Config;
  use crate::vm::tests::soon;

  #[test]
  fn removes() {
    let root = env::temp_dir().join(format!("trivm-remove-{}", process::id()));
    let vm = Vm {
      conf: root.join("a.conf"),
      dir: root.join("data/a"),
      state_dir: root.join("state/a"),
      ..Vm::at("a", Config::default())
    };
    let make = || {
      fs::create_dir_all(&vm.dir).unwrap();
      fs::create_dir_all(&vm.state_dir).unwrap();
      fs::write(&vm.conf, "").unwrap();
    };
    let none = || !vm.dir.exists() && !vm.state_dir.exists() && !vm.conf.exists();

    // Removed by another while it stopped, and one of its name made: that one stays.
    make();
    let was = data_ino(&vm);
    vm.remove().unwrap();
    make();
    assert!(remove(&vm, was).unwrap_err().to_string().contains("was deleted meanwhile"));
    assert!(vm.dir.exists() && vm.conf.exists());

    // Its own, then one whose delete was cut short after its data folder.
    soon(|| remove(&vm, data_ino(&vm)));
    assert!(none());
    fs::create_dir_all(&vm.state_dir).unwrap();
    fs::write(&vm.conf, "").unwrap();
    remove(&vm, None).unwrap();
    assert!(none());
    fs::remove_dir_all(&root).unwrap();
  }
}
