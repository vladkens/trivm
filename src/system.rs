// Copyright (c) vladkens | MIT License | https://github.com/vladkens/trivm
//! The systems trivm installs, each from its own source pinned by SHA-256, and `create`: the
//! download, the VM's files, the install, and the first boot that makes the user.

use std::io::{self, IsTerminal};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use objc2_foundation::NSProcessInfo;

use crate::vm::{self, Config, Os, PASSWORD, Screen, USER, Vm};
use crate::{apfs, bad, cinnamon, qcow2, qemu, run, ssh, vz, windows};

pub struct System {
  pub name: &'static str,
  pub os: Os,
  pub url: &'static str,
  pub sha256: &'static str,
  pub cpus: u32,
  /// GiB.
  pub memory: u32,
  /// GiB.
  pub disk: u32,
  pub desktop: Desktop,
  /// A Linux system's packages for its desktop, installed by cloud-init on the first boot.
  pub packages: &'static [&'static str],
}

/// The desktop a system starts to, logged in automatically; Linux's on X11, where an app started
/// over SSH shows on `DISPLAY=:0`, or on Wayland.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Desktop {
  /// The system's own: macOS's, Windows'.
  Own,
  /// Xfce with LightDM.
  Xfce,
  /// KDE Plasma with SDDM.
  Plasma,
  /// GNOME with GDM, Wayland off.
  Gnome,
  /// Linux Mint 22.3's Cinnamon, built from Mint's sources, with LightDM and slick-greeter.
  Cinnamon,
  /// GNOME with GDM, on Wayland.
  GnomeWayland,
  /// KDE Plasma 6 with SDDM, on Wayland.
  PlasmaWayland,
  /// Hyprland with SDDM, on Wayland.
  Hyprland,
}

impl Desktop {
  /// Whether it is on Wayland, where an app doesn't know where its windows are.
  pub fn wayland(self) -> bool {
    matches!(self, Desktop::GnomeWayland | Desktop::PlasmaWayland | Desktop::Hyprland)
  }
}

impl System {
  /// macOS from an IPSW of Apple's.
  const fn macos(name: &'static str, url: &'static str, sha256: &'static str) -> Self {
    let (os, desktop) = (Os::Macos, Desktop::Own);
    Self { name, os, url, sha256, cpus: 4, memory: 8, disk: 64, desktop, packages: &[] }
  }

  /// Linux from a distro's cloud image.
  const fn linux(
    name: &'static str,
    url: &'static str,
    sha256: &'static str,
    desktop: Desktop,
    packages: &'static [&'static str],
  ) -> Self {
    Self { name, os: Os::Linux, url, sha256, cpus: 4, memory: 4, disk: 32, desktop, packages }
  }
}

pub const SYSTEMS: &[System] = &[
  System::macos(
    "macos-27",
    "https://updates.cdn-apple.com/2026FallFCS/c9671975-52db-4fb5-9af2-00217169ba8d/UniversalMac_27.2_26B123_Restore.ipsw",
    "6613b34e8589db2202a01ec37a2648afb141ece13428175183f8f3e38438534f",
  ),
  // The last IPSW of each older macOS: Apple publishes none for the security updates after it.
  System::macos(
    "macos-26",
    "https://updates.cdn-apple.com/2026SummerFCS/fullrestores/140-75212/A2A24B94-1FC1-45A3-93F7-C51B02AF1F4D/UniversalMac_26.6.2_25G83_Restore.ipsw",
    "885503b7f4b06609e9a512f2befd40f59730640a3f1233e3892d60affdd51c95",
  ),
  System::macos(
    "macos-15",
    "https://updates.cdn-apple.com/2025SummerFCS/fullrestores/093-10809/CFD6DD38-DAF0-40DA-854F-31AAD1294C6F/UniversalMac_15.6.1_24G90_Restore.ipsw",
    "3d87686b691ac765eb6a6b3082b2334e2af9710096a00432dd519af89ff2ea78",
  ),
  System::linux(
    "ubuntu-24.04",
    "https://cloud-images.ubuntu.com/releases/noble/release-20261017/ubuntu-24.04-server-cloudimg-arm64.img",
    "50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e",
    Desktop::Xfce,
    &["xfce4", "xfce4-terminal", "lightdm", "lightdm-gtk-greeter", "xserver-xorg", "dbus-x11"],
  ),
  // Mint 22's base; the rest comes with Cinnamon (`cinnamon.rs`). Mint's font, its terminal, which
  // apt left for Zutty (no accessibility), and `lpstat`, which Cinnamon's printers applet runs.
  System::linux(
    "ubuntu-24.04-cinnamon",
    "https://cloud-images.ubuntu.com/releases/noble/release-20261017/ubuntu-24.04-server-cloudimg-arm64.img",
    "50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e",
    Desktop::Cinnamon,
    &["xserver-xorg", "x11-utils", "dconf-cli", "fonts-ubuntu", "gnome-terminal", "cups-client"],
  ),
  System::linux(
    "ubuntu-26.04-gnome",
    "https://cloud-images.ubuntu.com/releases/resolute/release-20261108/ubuntu-26.04-server-cloudimg-arm64.img",
    "cf3b8472b84e7de37cdc2d2e9a9bf82b3edf0ab97113a1422eff048f26688e2f",
    Desktop::GnomeWayland,
    &[
      "gdm3",
      "ubuntu-session",
      "ubuntu-settings",
      "gnome-shell-ubuntu-extensions",
      "yaru-theme-gtk",
      "yaru-theme-icon",
      "fonts-ubuntu",
      "ptyxis",
      "nautilus",
      "x11-utils",
    ],
  ),
  System::linux(
    "ubuntu-26.04-kde",
    "https://cloud-images.ubuntu.com/releases/resolute/release-20261108/ubuntu-26.04-server-cloudimg-arm64.img",
    "cf3b8472b84e7de37cdc2d2e9a9bf82b3edf0ab97113a1422eff048f26688e2f",
    Desktop::PlasmaWayland,
    &[
      "kde-plasma-desktop",
      "plasma-session-wayland",
      "kwin-wayland",
      "sddm",
      "sddm-theme-breeze",
      "konsole",
      "x11-utils",
    ],
  ),
  // Hyprland's portal for its GlobalShortcuts, GTK's for the rest; SDDM's own Maya theme, or apt
  // picks one with its desktop. PipeWire and `pactl` for `mic`.
  System::linux(
    "ubuntu-26.04-hyprland",
    "https://cloud-images.ubuntu.com/releases/resolute/release-20261108/ubuntu-26.04-server-cloudimg-arm64.img",
    "cf3b8472b84e7de37cdc2d2e9a9bf82b3edf0ab97113a1422eff048f26688e2f",
    Desktop::Hyprland,
    &[
      "hyprland",
      "xdg-desktop-portal-hyprland",
      "xdg-desktop-portal-gtk",
      "sddm",
      "sddm-theme-maya",
      "foot",
      "at-spi2-core",
      "pipewire-audio",
      "pulseaudio-utils",
    ],
  ),
  System::linux(
    "ubuntu-22.04",
    "https://cloud-images.ubuntu.com/releases/jammy/release-20261109/ubuntu-22.04-server-cloudimg-arm64.img",
    "e429865ad84a083a84fdbd51bf6fd6e4174bbb1610ba0d72ca01014c656d45bc",
    Desktop::Plasma,
    &["kde-plasma-desktop", "sddm", "xserver-xorg", "x11-utils"],
  ),
  // `generic`, not `genericcloud`: the cloud kernel has no DRM, USB or HID, so no screen or input.
  System::linux(
    "debian-13",
    "https://cloud.debian.org/images/cloud/trixie/20261123-2671/debian-13-generic-arm64-20261123-2671.qcow2",
    "c7e96fd672cfd7af9ab4412468d911bd7ff5d7b15cbe94ffa4c5df2c72e659c2",
    Desktop::Gnome,
    &[
      "gdm3",
      "gnome-session-xsession",
      "gnome-shell",
      "gnome-terminal",
      "nautilus",
      "xserver-xorg",
      "x11-utils",
    ],
  ),
  System::linux(
    "fedora-45",
    "https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/aarch64/images/Fedora-Cloud-Base-Generic-45-1.4.aarch64.qcow2",
    "1632acc8bc14d45b6c9596a0acc71b070d3748d1abdcf1a519be5c983bb0286c",
    Desktop::Xfce,
    &["@xfce-desktop", "lightdm", "lightdm-gtk", "xorg-x11-server-Xorg", "dbus-x11", "xwininfo"],
  ),
  System {
    name: "windows-11",
    os: Os::Windows,
    // Windows 11 24H2's consumer editions for arm64 in English, from the catalog of Microsoft's
    // Media Creation Tool (go.microsoft.com/fwlink/?LinkId=2156292). Its CDN has no certificate
    // for its name: HTTP, checked by the SHA-256.
    url: "http://dl.delivery.mp.microsoft.com/filestreamingservice/files/37acc189-7f4f-4e07-976c-1cf0a099ec79/26100.4349.250607-1500.ge_release_svc_refresh_CLIENTCONSUMER_RET_A64FRE_en-us.esd",
    sha256: "c01b6f474c772093159b63fb3a168d2666556b223d288f67efc37c4fbaeddd25",
    cpus: 4,
    memory: 6,
    disk: 64,
    desktop: Desktop::Own,
    packages: &[],
  },
];

/// Windows 11 Pro's image in the ESD, after Setup's media, Windows PE and Setup, 1 to 3.
const WINDOWS_PRO: u32 = 6;

/// Fedora's virtio-win, for NetKVM and viogpudo, the drivers of the VM's virtio-net and virtio-gpu.
const VIRTIO: (&str, &str) = (
  "https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/archive-virtio/virtio-win-0.1.302-1/virtio-win-0.1.302.iso",
  "303f7ae40dad495d6ae474fdc571df58958a4dbc5c37a522d80f9a203867949d",
);

const OPENSSH: (&str, &str) = (
  "https://github.com/PowerShell/Win32-OpenSSH/releases/download/10.4.0.0p1-Preview/OpenSSH-ARM64-v10.4.0.0.msi",
  "75fa139d8975eedb706d9180f454e2148af09d417692825f383fe00610b00e21",
);

pub fn find(name: &str) -> io::Result<&'static System> {
  let names: Vec<_> = SYSTEMS.iter().map(|x| x.name).collect();
  let err = || bad(format!("unknown system {name}; trivm installs {}", names.join(", ")));
  SYSTEMS.iter().find(|x| x.name == name).ok_or_else(err)
}

/// A file in the cache, downloaded (resumed after a break) and checked first.
pub fn download(url: &str, sha256: &str) -> io::Result<PathBuf> {
  download_as(url, url.rsplit('/').next().unwrap_or(url), sha256)
}

/// `download` to the cache's file `name`: for a URL whose name stays as its file changes. What is
/// left of it must fit, by the size the server gives; a failed download's part is kept for the
/// next run to resume, unless what is left doesn't fit then.
pub fn download_as(url: &str, name: &str, sha256: &str) -> io::Result<PathBuf> {
  let (dir, step) = (vm::cache_dir(), format!("downloading {name}"));
  let path = dir.join(name);
  vm::made(&dir).map_err(|e| ran_out(&step, &dir, None, e))?;
  let _lock = lock(&path).map_err(|e| ran_out(&step, &dir, None, e))?;
  if path.exists() {
    return Ok(path);
  }

  let part = path.with_extension("part");
  let size = length(url);
  let left = |size: u64| size.saturating_sub(fs::metadata(&part).map_or(0, |x| x.len()));
  if let Some(x) = size {
    room(&dir, left(x), &step)?;
  }

  eprintln!("downloading {url}");
  let mut curl = Command::new("curl");
  curl.args(["-fL", "--retry", "5", "-C", "-", "-o"]).arg(&part).arg(url);
  curl.arg(if io::stderr().is_terminal() { "--progress-bar" } else { "-sS" });
  let status = curl.status()?;
  if !status.success() {
    let free = vm::free(&dir)?;
    match size {
      Some(x) if left(x) > free => {}
      _ => return Err(bad(format!("downloading {url} failed; run again to resume"))),
    }

    let _ = fs::remove_file(&part);
    return Err(no_room(&step, &dir, size));
  }

  if let Err(e) = check(&part, sha256) {
    fs::remove_file(&part)?;
    return Err(bad(format!("{e}; removed, run again")));
  }

  fs::rename(&part, &path)?;
  Ok(path)
}

/// The size of the file at `url`, from the Content-Length of the server's last answer to a HEAD,
/// after redirects; none if it gives none.
fn length(url: &str) -> Option<u64> {
  let out = Command::new("curl").args(["-sfIL", "--max-time", "30", url]).output().ok()?;
  content_length(&String::from_utf8_lossy(&out.stdout))
}

/// The Content-Length of the last answer in curl's headers, not a redirect's.
fn content_length(headers: &str) -> Option<u64> {
  let mut size = None;
  for line in headers.lines() {
    if line.starts_with("HTTP/") {
      size = None;
    }

    if let Some((k, v)) = line.split_once(':')
      && k.eq_ignore_ascii_case("content-length")
    {
      size = v.trim().parse().ok();
    }
  }

  size
}

/// Fails unless the disk of `dir` has `bytes` free for `step`.
fn room(dir: &Path, bytes: u64, step: &str) -> io::Result<()> {
  match bytes <= vm::free(dir)? {
    true => Ok(()),
    false => Err(no_room(step, dir, Some(bytes))),
  }
}

/// `step` with no room on the disk of `dir`: what it needs, when that is known, and what is free.
fn no_room(step: &str, dir: &Path, need: Option<u64>) -> io::Error {
  let free = vm::free(dir).map_or("?".into(), vm::gb);
  let dir = dir.display();
  match need {
    Some(x) => bad(format!("{step} needs {}; {dir} has {free} free", vm::gb(x))),
    None => bad(format!("{step}: the disk is full; {dir} has {free} free")),
  }
}

/// A step's error said as `no_room` when it is the disk's being full, the OS's or a program's.
fn ran_out(step: &str, dir: &Path, need: Option<u64>, e: io::Error) -> io::Error {
  match e.raw_os_error() == Some(28) || e.to_string().contains("No space left on device") {
    true => no_room(step, dir, need),
    false => e,
  }
}

fn check(path: &Path, sha256: &str) -> io::Result<()> {
  let name = path.file_name().unwrap_or_default().to_string_lossy();
  eprintln!("checking {name}");
  let out = run(Command::new("shasum").args(["-a", "256"]).arg(path))?;
  match String::from_utf8_lossy(&out).split_whitespace().next() == Some(sha256) {
    true => Ok(()),
    false => Err(bad(format!("{name}: SHA-256 isn't {sha256}"))),
  }
}

/// A lock beside a file in the cache, held until it is dropped: a second create of the same system
/// waits for the first one's download or conversion instead of writing the same file.
fn lock(path: &Path) -> io::Result<fs::File> {
  let f = fs::File::create(path.with_extension("lock"))?;
  f.lock()?;
  Ok(f)
}

pub fn create(
  system: &str,
  name: Option<String>,
  cpus: Option<u32>,
  memory: Option<u32>,
  disk: Option<u32>,
  screen: Option<&str>,
) -> io::Result<()> {
  let sys = find(system)?;
  let name = name.unwrap_or_else(|| sys.name.to_string());
  // Kept in the config, so the VM keeps its size whatever display starts it.
  let (screen, picked) = match screen {
    Some(x) => (Screen::parse(x, sys.os)?, None),
    None => {
      let host = crate::display::host();
      let why = if host.is_some() { "from the display" } else { "no display found" };
      (Screen::pick(host, sys.os), Some(why))
    }
  };

  let config = Config {
    system: sys.name.into(),
    cpus: cpus.unwrap_or(sys.cpus),
    memory: memory.unwrap_or(sys.memory),
    disk: disk.unwrap_or(sys.disk),
    screen: Some(screen),
  };
  // A new Windows VM gets virtio-gpu's driver.
  let gpu = sys.os == Os::Windows;
  let vm = Vm { mac: vm::random_mac()?, setup: true, gpu, ..Vm::at(&name, config) };
  if vm.conf.exists() {
    return Err(bad(format!("{name} exists; trivm delete {name} first")));
  }

  let (cpus, memory) = limits(sys.os);
  fits(&vm.config, &cpus, &memory)?;
  if let Some(why) = picked {
    eprintln!("screen {screen}, {why}");
  }

  let file = match sys.os {
    Os::Windows => {
      tools()?;
      qemu::fits(&vm)?;
      windows_media(sys)?
    }
    // VZ finds no IPSW through a symlink on its path, such as a cache shared by another home.
    Os::Macos => fs::canonicalize(download(sys.url, sys.sha256)?)?,
    Os::Linux => download(sys.url, sys.sha256)?,
  };

  // macOS needs more, which only its IPSW says: 2 CPUs and 4 GiB for 27.
  if sys.os == Os::Macos {
    let (least, bytes) = vz::mac_minimum(&file)?;
    let (cpus, memory) =
      (least.max(*cpus.start())..=*cpus.end(), bytes.max(*memory.start())..=*memory.end());
    fits(&vm.config, &cpus, &memory)?;
  }

  // Held while installing, and while a failed install goes, so the VM isn't deleted or started in
  // the middle; listed as new.
  let step = format!("making {name}");
  let hold = vm.claim().map_err(|e| ran_out(&step, &vm::data_dir(), None, e))?;
  let made = vm.commit().and_then(|_| match sys.os {
    Os::Macos => macos(&vm, &file),
    Os::Linux => linux(&vm, sys, &file),
    Os::Windows => windows(&vm),
  });

  // A VM whose install failed is no use: it goes, its downloads stay.
  if let Err(e) = made {
    let e = ran_out(&step, &vm.dir, None, e);
    let _ = vm.remove();
    return Err(e);
  }

  let was = crate::data_ino(&vm);
  drop(hold);

  // Nor one whose first start failed, stopped at once, if still this one and new.
  crate::start(&vm.name).map_err(|e| {
    match Vm::open(&vm.name).and_then(|x| crate::delete(&x, was, true)) {
      Ok(()) => bad(format!("{e}\n{} removed", vm.name)),
      Err(_) => e,
    }
  })
}

/// The CPUs and the memory in bytes a VM of the system may have: as many as runs it allows, VZ or
/// QEMU, and this Mac has.
fn limits(os: Os) -> (RangeInclusive<u64>, RangeInclusive<u64>) {
  let (cpus, memory) = match os {
    Os::Windows => (1..=qemu::CPUS, 1..=u64::MAX),
    _ => vz::limits(),
  };

  let host = NSProcessInfo::processInfo();
  let cores = host.processorCount() as u64;
  (
    *cpus.start()..=cores.min(*cpus.end()),
    *memory.start()..=host.physicalMemory().min(*memory.end()),
  )
}

/// Fails unless the VM's CPUs and its memory, in whole GiB, are within those.
fn fits(c: &Config, cpus: &RangeInclusive<u64>, memory: &RangeInclusive<u64>) -> io::Result<()> {
  let memory = memory.start().div_ceil(vm::GIB)..=memory.end() / vm::GIB;
  let all = [("--cpus", c.cpus, cpus, ""), ("--memory", c.memory, &memory, " GiB")];
  for (flag, n, x, unit) in all {
    if (n as u64) < *x.start() {
      return Err(bad(format!("{flag} {n}: {} needs {}{unit} at least", c.system, x.start())));
    }

    if n as u64 > *x.end() {
      return Err(bad(format!("{flag} {n}: {}{unit} at most on this Mac", x.end())));
    }
  }

  Ok(())
}

fn sparse(path: &Path, bytes: u64) -> io::Result<()> {
  let f = fs::OpenOptions::new().create(true).write(true).truncate(false).open(path)?;
  if f.metadata()?.len() < bytes {
    f.set_len(bytes)?;
  }

  Ok(())
}

// MARK: macOS

fn macos(vm: &Vm, ipsw: &Path) -> io::Result<()> {
  sparse(&vm.path("disk.img"), vm.config.disk_bytes())?;
  vz::mac_platform(vm, ipsw)?;
  eprintln!("installing macOS on {} (about 10 minutes)", vm.name);
  // VZ's error doesn't say the disk is full; what is free does.
  let step = "installing macOS";
  vz::install(vm, ipsw).map_err(|e| match vm::free(&vm.dir).is_ok_and(|x| x < vm::GIB) {
    true => no_room(step, &vm.dir, None),
    false => ran_out(step, &vm.dir, None, e),
  })?;
  match vm.config.provisioned() {
    true => Ok(()),
    false => mac_data(vm),
  }
}

/// The files an older macOS's first boot reads, relative to its Data volume: the Setup Assistant
/// done, and a LaunchDaemon that runs the setup script as root. launchd loads a daemon only when
/// root owns it.
const MAC_SETUP_DONE: &str = "private/var/db/.AppleSetupDone";
const MAC_SKIP_BUDDY: &str = "Library/User Template/.skipbuddy";
const MAC_DAEMON: &str = "Library/LaunchDaemons/trivm.setup.plist";
const MAC_SCRIPT: &str = "private/var/db/trivm-setup.sh";

/// Writes the first boot's files to the Data volume of a new macOS VM before 27, as Lima does
/// (`pkg/guestpatch/macos`): the disk attached, the volume mounted by this user, which ignores
/// ownership, the files written, then their owner set to root on the disk itself.
fn mac_data(vm: &Vm) -> io::Result<()> {
  let disk = vm.path("disk.img");
  let uuid = apfs::uuid(&disk, apfs::DATA)?;
  let out = run(Command::new("diskutil").args(["image", "attach", "--noMount"]).arg(&disk))?;
  let out = String::from_utf8_lossy(&out);
  let dev = out.split_whitespace().next().ok_or_else(|| bad("diskutil attached no disk"))?;

  let mnt = vm.path("data");
  let written = mac_write(&uuid, &mnt);
  let _ = fs::remove_dir(&mnt);
  run(Command::new("hdiutil").args(["detach", "-force", dev]))?;
  written?;

  apfs::chown_root(&disk, apfs::DATA, &[MAC_SETUP_DONE, MAC_SKIP_BUDDY, MAC_DAEMON, MAC_SCRIPT])
}

fn mac_write(uuid: &str, mnt: &Path) -> io::Result<()> {
  let info = run(Command::new("diskutil").args(["info", uuid]))?;
  let info = String::from_utf8_lossy(&info);
  let id = info.lines().find_map(|x| x.trim().strip_prefix("Device Identifier:"));
  let id = id.map(str::trim).ok_or_else(|| bad(format!("diskutil: no volume {uuid}")))?;

  fs::create_dir_all(mnt)?;
  run(
    Command::new("mount")
      .args(["-t", "apfs", "-o", "noowners,nobrowse"])
      .arg(format!("/dev/{id}"))
      .arg(mnt),
  )?;

  let written = (|| {
    fs::write(mnt.join(MAC_SETUP_DONE), "")?;
    fs::write(mnt.join(MAC_SKIP_BUDDY), "")?;
    fs::write(mnt.join(MAC_DAEMON), mac_daemon())?;
    fs::write(mnt.join(MAC_SCRIPT), mac_script())
  })();

  run(Command::new("umount").arg(mnt))?;
  written
}

fn mac_daemon() -> String {
  format!(
    r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>trivm.setup</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/sh</string>
    <string>/{MAC_SCRIPT}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>StandardOutPath</key>
  <string>/var/log/trivm-setup.log</string>
  <key>StandardErrorPath</key>
  <string>/var/log/trivm-setup.log</string>
</dict>
</plist>
"#
  )
}

/// Run by the LaunchDaemon at the first two boots: the user, the first login's screens marked seen
/// (Lima's `com.apple.SetupAssistant.plist`, Apache-2.0) and the automatic login, then a restart,
/// as loginwindow logs in by itself only at boot; then Remote Login, so SSH answers after all that.
fn mac_script() -> String {
  let kc = kcpassword(PASSWORD);
  format!(
    r#"set -x
if id {USER}; then
  launchctl load -w /System/Library/LaunchDaemons/ssh.plist
  rm -f /{MAC_DAEMON} /{MAC_SCRIPT}
  exit
fi

for i in $(seq 60); do
  sysadminctl -addUser {USER} -fullName User -password {PASSWORD} -admin
  id {USER} && break
  sleep 2
done

createhomedir -c -u {USER}
prefs=/Users/{USER}/Library/Preferences
mkdir -p $prefs
version=$(sw_vers -productVersion)
build=$(sw_vers -buildVersion)
cat > $prefs/com.apple.SetupAssistant.plist <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>DidSeeAccessibility</key><true/>
  <key>DidSeeActivationLock</key><true/>
  <key>DidSeeAppStore</key><true/>
  <key>DidSeeAppearanceSetup</key><true/>
  <key>DidSeeApplePaySetup</key><true/>
  <key>DidSeeCloudSetup</key><true/>
  <key>DidSeeLockdownMode</key><true/>
  <key>DidSeePrivacy</key><true/>
  <key>DidSeeScreenTime</key><true/>
  <key>DidSeeSetupSequence</key><true/>
  <key>DidSeeSiriSetup</key><true/>
  <key>DidSeeSyncSetup</key><true/>
  <key>DidSeeSyncSetup2</key><true/>
  <key>DidSeeTermsOfAddress</key><true/>
  <key>DidSeeTouchIDSetup</key><true/>
  <key>DidSeeiCloudLoginForStorageServices</key><true/>
  <key>LastPreLoginTasksPerformedBuild</key><string>$build</string>
  <key>LastPreLoginTasksPerformedVersion</key><string>$version</string>
  <key>LastSeenAgeRangeSelectionProductVersion</key><string>$version</string>
  <key>LastSeenBuddyBuildVersion</key><string>$build</string>
  <key>LastSeenCloudProductVersion</key><string>$version</string>
  <key>LastSeenDiagnosticsProductVersion</key><string>$version</string>
  <key>MiniBuddyLaunchReason</key><integer>0</integer>
  <key>MiniBuddyShouldLaunchToResumeSetup</key><false/>
  <key>SkipExpressSettingsUpdating</key><true/>
  <key>SkipFirstLoginOptimization</key><true/>
</dict>
</plist>
EOF
chown {USER}:staff $prefs/com.apple.SetupAssistant.plist
# No screen saver, as macos_idle, before the first login, which reads it.
defaults write $prefs/com.apple.screensaver idleTime -int 0
chown {USER}:staff $prefs/com.apple.screensaver.plist

printf '{kc}' > /etc/kcpassword
chmod 600 /etc/kcpassword
defaults write /Library/Preferences/com.apple.loginwindow autoLoginUser {USER}
shutdown -r now
"#
  )
}

/// `/etc/kcpassword`, the automatic login's password, in `printf`'s octal escapes: NUL-terminated,
/// padded with NULs to a multiple of 12 bytes, XORed with loginwindow's key, as `sysadminctl
/// -autologin set` writes it (which fails at the first boot, `SACSetAutoLoginPassword error:22`).
fn kcpassword(password: &str) -> String {
  const KEY: [u8; 11] = [0x7d, 0x89, 0x52, 0x23, 0xd2, 0xbc, 0xdd, 0xea, 0xa3, 0xb9, 0x1f];
  let mut b = password.as_bytes().to_vec();
  b.push(0);
  b.resize(b.len().div_ceil(12) * 12, 0);
  b.iter().zip(KEY.iter().cycle()).map(|(x, k)| format!("\\{:03o}", x ^ k)).collect()
}

/// Run over the first SSH login with the password: trivm's key, sudo without a password, SSH
/// with keys only. `$1` is the key; sudo reads the password from stdin.
const MAC_ENROLL: &str = r#"umask 077
mkdir -p "$HOME/.ssh"
printf '%s\n' "$1" > "$HOME/.ssh/authorized_keys"
sudo -S -p '' sh -ec "printf '%s\n' '$2 ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/trivm
chmod 440 /etc/sudoers.d/trivm
printf '%s\n' 'PasswordAuthentication no' 'KbdInteractiveAuthentication no' > /etc/ssh/sshd_config.d/000-trivm.conf"
"#;

/// No sleep, which would leave the screen dark (nor screen saver or lock: `macos_idle`); no
/// automatic updates (macOS 27 kept checking regardless of some of these, as the old `vm` tool
/// found); the host's time zone, `$1`, which macOS would otherwise guess as Cupertino's.
const MAC_TUNE: &str = r#"set -e
sudo -n pmset -a displaysleep 0 sleep 0 disksleep 0 >/dev/null
for key in AutomaticCheckEnabled AutomaticDownload CriticalUpdateInstall ConfigDataInstall; do
  sudo -n defaults write /Library/Preferences/com.apple.SoftwareUpdate $key -bool false
done
sudo -n defaults write /Library/Preferences/com.apple.commerce AutoUpdate -bool false
sudo -n defaults write /Library/Preferences/com.apple.timezone.auto Active -bool false
sudo -n ln -sf "/var/db/timezone/zoneinfo/$1" /etc/localtime
"#;

/// No app reopened at macOS's next login: the box for it in loginwindow's shutdown dialog unticked
/// in both domains (its host's read first), the list it wrote deleted (27's file,
/// `TALAppsToRelaunchAtLogin` before); at the setup and each `stop`, for VMs made before it.
pub const MAC_NO_REOPEN: &str = r#"for x in '' -currentHost; do
  defaults $x write com.apple.loginwindow TALLogoutSavesState -bool false
done
defaults -currentHost delete com.apple.loginwindow TALAppsToRelaunchAtLogin 2>/dev/null || true
rm -f ~/Library/Group\ Containers/group.com.apple.loginwindow.persistent-apps/persistantApps
"#;

/// macOS 27's restart after its setup, at the boot that made the user only: a start stopped before
/// its end may have done it.
const MAC_MADE: &str = r#"boot=$(sysctl -n kern.boottime | sed 's/^{ sec = \([0-9]*\),.*/\1/')
[ "$(stat -f %B "$HOME")" -ge "$boot" ] || exit 0
"#;

/// loginwindow's mark of a locked screen, set when it locks and cleared when unlocked, so kept by a
/// shutdown while locked: the next boot's automatic login sees it and locks again at once. Deleted,
/// the boot after logs in unlocked.
const MAC_LOCKED: &str = r#"prefs=/Library/Preferences/com.apple.loginwindow
[ "$(defaults read $prefs autoLoginUserScreenLocked 2>/dev/null)" = 1 ] || exit 0
sudo -n defaults delete $prefs autoLoginUserScreenLocked || exit 1
"#;

/// The first boot of a new macOS VM, which made the user: the key, then the tuning. macOS 27 made
/// it at this boot, logged in before `macos_idle` could write the screen saver's time, which macOS
/// reads at login: one boot more, as the setup script's of 15 and 26.
pub fn macos_setup(vm: &Vm) -> io::Result<()> {
  eprintln!("waiting for macOS to make the user and answer SSH (a few minutes)");
  let script =
    format!("sh -ec {} enroll {} {USER}", ssh::quote(MAC_ENROLL), ssh::quote(&ssh::public_key()?));
  ssh::with_password(vm, &script, Duration::from_secs(1800))?;
  ssh::wait(vm, Duration::from_secs(60))?;
  let tune = format!("{MAC_TUNE}{MAC_NO_REOPEN}");
  ssh::output(vm, &format!("sh -ec {} tune {}", ssh::quote(&tune), timezone()))?;
  if !vm.config.provisioned() {
    return Ok(());
  }

  macos_idle(vm)?;
  macos_restart(vm, MAC_MADE, "after its setup")?;
  Ok(())
}

/// A screen locked at shutdown locks again at each boot, until someone types the password: at a
/// boot that came up so, `MAC_LOCKED`'s mark goes and macOS restarts unlocked. No API unlocks a
/// session; the password typed through the display needs the lock screen's field to take the keys.
pub fn macos_unlock(vm: &Vm) -> io::Result<bool> {
  macos_restart(vm, MAC_LOCKED, "to unlock its screen")
}

/// Restarts macOS unless `check`, a script, exits first, and waits for the new boot, told by
/// `kern.boottime`; true if it did. The shutdown runs in the background: one stalled times out.
fn macos_restart(vm: &Vm, check: &str, why: &str) -> io::Result<bool> {
  let boot = || ssh::output(vm, "sysctl -n kern.boottime");
  let was = boot()?;
  let script = format!("{check}sudo -n nohup shutdown -r now >/dev/null 2>&1 &\necho restarting");
  if ssh::output(vm, &script)? != "restarting" {
    return Ok(false);
  }

  eprintln!("restarting {} {why}", vm.name);
  let t = Instant::now();
  while t.elapsed() < Duration::from_secs(300) {
    ssh::wait(vm, Duration::from_secs(300))?;
    if boot().is_ok_and(|x| x != was) {
      return Ok(true);
    }

    thread::sleep(Duration::from_secs(2));
  }

  Err(bad(format!("{} didn't restart {why}", vm.name)))
}

/// No screen saver or lock, at each start: macOS keeps both per host, lost to a clone (a new one).
/// The screen saver's time also goes in any host's prefs, for clones, read at the next login; the
/// lock goes off at once, as the user (sudo's stays on), first: a changed password isn't fatal.
pub fn macos_idle(vm: &Vm) -> io::Result<()> {
  let lock = format!("sysadminctl -screenLock off -password {PASSWORD} 2>/dev/null");
  let idle = "write com.apple.screensaver idleTime -int 0";
  ssh::output(vm, &format!("{lock}; defaults {idle} && defaults -currentHost {idle}"))?;
  Ok(())
}

// MARK: Linux

fn linux(vm: &Vm, sys: &System, qcow2: &Path) -> io::Result<()> {
  let image = qcow2.with_extension("raw");
  let _lock = lock(&image)?;
  if !image.exists() {
    let name = qcow2.file_name().unwrap_or_default().to_string_lossy();
    let (dir, step) = (vm::cache_dir(), format!("converting {name} to a raw disk"));
    let need = qcow2::data_size(qcow2)?;
    room(&dir, need, &step)?;
    eprintln!("converting {} to a raw disk", qcow2.display());
    // Not the download's `.part`, which the next download would resume.
    let tmp = image.with_extension("raw.part");
    if let Err(e) = qcow2::to_raw(qcow2, &tmp) {
      let _ = fs::remove_file(&tmp);
      return Err(ran_out(&step, &dir, Some(need), e));
    }

    fs::rename(&tmp, &image)?;
  }

  // An APFS clone: instant, and the image stays as it was.
  run(Command::new("cp").arg("-c").arg(&image).arg(vm.path("disk.img")))?;
  sparse(&vm.path("disk.img"), vm.config.disk_bytes())?;
  vz::linux_platform(vm)?;

  let seed = vm.path("seed");
  fs::create_dir_all(&seed)?;
  fs::write(seed.join("user-data"), user_data(sys, &ssh::public_key()?, &timezone()))?;
  fs::write(seed.join("meta-data"), meta_data(&vm.name, &vm.mac))?;
  fs::write(seed.join("network-config"), NETWORK_CONFIG)?;
  if sys.desktop == Desktop::Cinnamon {
    cinnamon_seed(&seed.join("mint"))?;
  }

  let mut hdiutil = Command::new("hdiutil");
  hdiutil.args(["makehybrid", "-quiet", "-iso", "-joliet", "-default-volume-name", "cidata", "-o"]);
  run(hdiutil.arg(vm.path("seed.iso")).arg(&seed).stdin(Stdio::null()))?;
  fs::remove_dir_all(&seed)
}

/// The seed's `mint` folder: the script that builds and installs Cinnamon, Mint's packages for any
/// architecture, and the packages built for an earlier VM, else the sources to build them from.
fn cinnamon_seed(dir: &Path) -> io::Result<()> {
  let copy = |from: &Path, to: &Path| -> io::Result<()> {
    fs::create_dir_all(to)?;
    fs::copy(from, to.join(from.file_name().unwrap_or_default()))?;
    Ok(())
  };

  fs::create_dir_all(dir)?;
  fs::write(dir.join("build.sh"), cinnamon::script())?;
  for (url, sha256) in cinnamon::ALL {
    copy(&download(url, sha256)?, &dir.join("all"))?;
  }

  let cached = cinnamon::cached();
  if cached.exists() {
    for x in fs::read_dir(&cached)? {
      copy(&x?.path(), &dir.join("debs"))?;
    }

    return Ok(());
  }

  for (url, sha256) in cinnamon::SOURCES {
    copy(&download(url, sha256)?, &dir.join("src"))?;
  }

  eprintln!("Linux Mint's Cinnamon is built in the VM this once (about 20 minutes), then kept");
  Ok(())
}

/// After the first boot: the packages the guest built kept in the cache, and its folder gone.
fn cinnamon_keep(vm: &Vm) -> io::Result<()> {
  let cached = cinnamon::cached();
  let _lock = lock(&cached)?;
  if !cached.exists() {
    let part = cached.with_extension("part");
    let _ = fs::remove_dir_all(&part);
    let from = format!("{}:{}/debs", vm.name, cinnamon::BUILT);
    if !ssh::cp(&from, &part.to_string_lossy())?.success() {
      return Err(bad(format!("copying Cinnamon's packages from {} failed", vm.name)));
    }

    fs::rename(&part, &cached)?;
  }

  ssh::output(vm, &format!("sudo -n rm -rf {}", cinnamon::BUILT))?;
  Ok(())
}

fn hostname(name: &str) -> String {
  name.chars().map(|x| if x.is_ascii_alphanumeric() { x } else { '-' }).collect()
}

/// The VM's name as Windows' computer name, which is 15 characters at most and not digits only.
fn computer_name(name: &str) -> String {
  let short = |x: &str| x.chars().take(15).collect::<String>().trim_matches('-').to_string();
  let host = short(hostname(name).trim_matches('-'));
  match host.chars().all(|x| x.is_ascii_digit()) {
    true => short(&format!("win-{host}")),
    false => host,
  }
}

fn meta_data(name: &str, mac: &str) -> String {
  let host = hostname(name);
  format!("instance-id: {host}-{}\nlocal-hostname: {host}\n", mac.replace(':', ""))
}

/// DHCP on the virtio NIC, matched by its driver: a clone has another MAC address than the one
/// the VM was made with. The MAC address as the client's: Ubuntu's networkd sends a DUID by
/// default, which bootpd writes in its leases in place of the address trivm looks the guest up by.
const NETWORK_CONFIG: &str = r#"version: 2
ethernets:
  nic:
    match:
      driver: virtio_net
    dhcp4: true
    dhcp-identifier: mac
"#;

/// cloud-init's config: the desktop, logged in automatically, never blanked, locked or asleep;
/// SSH sessions on X11's display, so an app started over SSH shows on it. The display manager
/// starts at the end, so no reboot.
fn user_data(sys: &System, key: &str, tz: &str) -> String {
  let (dm, files, run) = match sys.desktop {
    Desktop::Xfce => ("lightdm", XFCE.to_string(), String::new()),
    Desktop::Plasma => ("sddm", PLASMA.to_string(), String::new()),
    Desktop::Gnome => ("gdm3", [GNOME, DCONF, NM].concat(), [GNOME_RUN, NM_RUN].concat()),
    Desktop::Cinnamon => {
      ("lightdm", [CINNAMON, DCONF].concat(), [CINNAMON_RUN, NM_UBUNTU].concat())
    }
    Desktop::GnomeWayland => {
      ("gdm3", [GNOME_WAYLAND, DCONF, &gnome_extension()].concat(), [GNOME_RUN, NM_UBUNTU].concat())
    }
    Desktop::PlasmaWayland => ("sddm", PLASMA_WAYLAND.to_string(), NM_UBUNTU.to_string()),
    Desktop::Hyprland => ("sddm", HYPRLAND.to_string(), HYPRLAND_RUN.to_string()),
    Desktop::Own => ("", String::new(), String::new()),
  };

  let files = if sys.desktop.wayland() { files } else { format!("{GTK_MOUSE}{files}") };
  let (files, run) = (files.replace("{user}", USER), run.replace("{user}", USER));
  let packages: Vec<_> =
    sys.packages.iter().chain(&["xdotool"]).map(|x| format!("'{x}'")).collect();
  let packages = packages.join(", ");
  format!(
    r#"#cloud-config
users:
  - name: {USER}
    gecos: User
    shell: /bin/bash
    groups: [adm, sudo, autologin]
    sudo: ALL=(ALL) NOPASSWD:ALL
    lock_passwd: false
    plain_text_passwd: "{PASSWORD}"
    ssh_authorized_keys: ["{key}"]
groups: [autologin]
ssh_pwauth: false
timezone: {tz}
package_update: true
packages: [{packages}]
write_files:
  - path: /etc/ssh/sshd_config.d/50-trivm.conf
    content: |
      SetEnv DISPLAY=:0
{files}runcmd:
  - [sh, -c, "systemctl try-restart ssh || systemctl try-restart sshd"]
  - [systemctl, mask, sleep.target, suspend.target, hibernate.target, hybrid-sleep.target]
{run}  - [systemctl, set-default, graphical.target]
  - [systemctl, enable, {dm}]
  - [systemctl, start, --no-block, {dm}]
"#
  )
}

/// GTK 3 on X11 takes a pointer with absolute axes for a touchscreen when its name has neither
/// "mouse" nor "pointer", as VZ's "Apple Inc. Virtual USB Digitizer": a press and a move then
/// scroll the view instead of dragging. GTK 3 reads X's core events then, which are a mouse's.
const GTK_MOUSE: &str = r#"  - path: /etc/environment
    append: true
    content: |
      GDK_CORE_DEVICE_EVENTS=1
"#;

/// Fedora's Xfce comes with its screen saver, which locks, and its power manager, which blanks;
/// their defaults for every user are written after the packages, which bring some of their own.
const XFCE: &str = r#"  - path: /etc/lightdm/lightdm.conf.d/50-trivm.conf
    content: |
      [Seat:*]
      autologin-user={user}
      autologin-user-timeout=0
      autologin-session=xfce
      user-session=xfce
      xserver-command=X -s 0 -dpms
  - path: /etc/xdg/xfce4/xfconf/xfce-perchannel-xml/xfce4-screensaver.xml
    defer: true
    content: |
      <?xml version="1.0" encoding="UTF-8"?>
      <channel name="xfce4-screensaver" version="1.0">
        <property name="saver" type="empty">
          <property name="enabled" type="bool" value="false"/>
          <property name="idle-activation" type="empty">
            <property name="enabled" type="bool" value="false"/>
          </property>
        </property>
        <property name="lock" type="empty">
          <property name="enabled" type="bool" value="false"/>
        </property>
      </channel>
  - path: /etc/xdg/xfce4/xfconf/xfce-perchannel-xml/xfce4-power-manager.xml
    defer: true
    content: |
      <?xml version="1.0" encoding="UTF-8"?>
      <channel name="xfce4-power-manager" version="1.0">
        <property name="xfce4-power-manager" type="empty">
          <property name="dpms-enabled" type="bool" value="false"/>
          <property name="blank-on-ac" type="int" value="0"/>
        </property>
      </channel>
"#;

/// Plasma's defaults for every user: no screen locker, and a power profile with no actions, so
/// PowerDevil makes none of its own (it would dim and switch off the screen).
const PLASMA: &str = r#"  - path: /etc/sddm.conf.d/50-trivm.conf
    content: |
      [Autologin]
      User={user}
      Session=plasma
      [X11]
      ServerArguments=-nolisten tcp -s 0 -dpms
  - path: /etc/xdg/kscreenlockerrc
    content: |
      [Daemon]
      Autolock=false
      LockOnResume=false
  - path: /etc/xdg/powermanagementprofilesrc
    content: |
      [AC]
      icon=battery-charging
"#;

/// GDM's own config comes with its package, so it is written after the packages (`defer`).
/// GNOME Shell starts on its overview, which the autostart entry closes.
const GNOME: &str = r#"  - path: /etc/gdm3/daemon.conf
    defer: true
    content: |
      [daemon]
      AutomaticLoginEnable=true
      AutomaticLogin={user}
      WaylandEnable=false
  - path: /etc/dconf/db/local.d/00-trivm
    content: |
      [org/gnome/desktop/session]
      idle-delay=uint32 0
      [org/gnome/desktop/screensaver]
      lock-enabled=false
      [org/gnome/settings-daemon/plugins/power]
      sleep-inactive-ac-type='nothing'
  - path: /etc/xdg/autostart/trivm-desktop.desktop
    content: |
      [Desktop Entry]
      Type=Application
      Name=Desktop
      Exec=sh -c "for i in 1 2 3 4 5; do sleep 2; gdbus call -e -d org.gnome.Shell -o /org/gnome/Shell -m org.freedesktop.DBus.Properties.Set org.gnome.Shell OverviewActive '<false>'; done"
      OnlyShowIn=GNOME;
      NoDisplay=true
"#;

/// Ubuntu's GDM reads `custom.conf`, Wayland on by default.
const GNOME_WAYLAND: &str = r#"  - path: /etc/gdm3/custom.conf
    defer: true
    content: |
      [daemon]
      AutomaticLoginEnable=true
      AutomaticLogin={user}
  - path: /etc/dconf/db/local.d/00-trivm
    content: |
      [org/gnome/desktop/session]
      idle-delay=uint32 0
      [org/gnome/desktop/screensaver]
      lock-enabled=false
      [org/gnome/settings-daemon/plugins/power]
      sleep-inactive-ac-type='nothing'
      [org/gnome/shell]
      enabled-extensions=['trivm@vladkens.github.io']
"#;

/// trivm's GNOME Shell extension for `ui` on Wayland (`ui.rs`): the windows the shell shows, top
/// to bottom, with their places, and one raised. A Wayland app doesn't know where its window is,
/// and GNOME's `org.gnome.Shell.Introspect` gives no places and answers only callers it allows.
const EXTENSION_METADATA: &str = r#"{
  "uuid": "trivm@vladkens.github.io",
  "name": "trivm",
  "description": "The windows' places for trivm's ui and click --name.",
  "url": "https://github.com/vladkens/trivm",
  "shell-version": ["50"]
}
"#;

const EXTENSION: &str = r#"// Copyright (c) vladkens | MIT License | https://github.com/vladkens/trivm
import Gio from 'gi://Gio';
import Meta from 'gi://Meta';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const IFACE = `<node><interface name="trivm.Windows">
  <method name="List"><arg type="s" direction="out"/></method>
  <method name="Activate"><arg type="t" direction="in"/><arg type="b" direction="out"/></method>
</interface></node>`;

const T = Meta.WindowType;
const POPUPS = [T.MENU, T.DROPDOWN_MENU, T.POPUP_MENU, T.COMBO, T.TOOLTIP];
const rect = r => [r.x, r.y, r.width, r.height];

// Where a window's own coordinates start: a Wayland toolkit's at its surface, its own shadow in;
// an X11 client's inside Mutter's title bar, or at its shadow.
const client = w => w.get_client_type() === Meta.WindowClientType.WAYLAND
    ? w.get_buffer_rect() : w.frame_rect_to_client_rect(w.get_frame_rect());

export default class Trivm extends Extension {
    enable() {
        this._dbus = Gio.DBusExportedObject.wrapJSObject(IFACE, this);
        this._dbus.export(Gio.DBus.session, '/trivm');
    }

    disable() {
        this._dbus.unexport();
        this._dbus = null;
    }

    List() {
        const display = global.display;
        const workspace = global.workspace_manager.get_active_workspace();
        const all = display.sort_windows_by_stacking(display.list_all_windows()).reverse();
        return JSON.stringify(all.map(w => ({
            id: String(w.get_id()),
            pid: w.get_pid(),
            title: w.get_title() ?? '',
            frame: rect(w.get_frame_rect()),
            client: rect(client(w)),
            popup: POPUPS.includes(w.get_window_type()),
            shown: w.showing_on_its_workspace() && w.located_on_workspace(workspace),
            focused: w === display.focus_window,
            owner: String(w.get_transient_for()?.get_id() ?? ''),
        })));
    }

    Activate(id) {
        const w = global.display.list_all_windows().find(x => x.get_id() === id);
        if (w)
            Main.activateWindow(w);
        return !!w;
    }
}
"#;

/// trivm's GNOME Shell extension for every user: GNOME Shell finds a new one only as it starts, so
/// it is there before the first login.
fn gnome_extension() -> String {
  let dir = "/usr/share/gnome-shell/extensions/trivm@vladkens.github.io";
  let file = |name: &str, content: &str| {
    let lines: String =
      content.lines().map(|x| format!("      {x}").trim_end().to_string() + "\n").collect();
    format!("  - path: {dir}/{name}\n    content: |\n{lines}")
  };

  [file("metadata.json", EXTENSION_METADATA), file("extension.js", EXTENSION)].concat()
}

/// Plasma 6's defaults for every user: no screen locker, and PowerDevil's AC profile with no
/// dimming, no display off and no suspend.
const PLASMA_WAYLAND: &str = r#"  - path: /etc/sddm.conf.d/50-trivm.conf
    content: |
      [Autologin]
      User={user}
      Session=plasma
  - path: /etc/xdg/kscreenlockerrc
    content: |
      [Daemon]
      Autolock=false
      LockOnResume=false
  - path: /etc/xdg/powerdevilrc
    content: |
      [AC][Display]
      DimDisplayWhenIdle=false
      TurnOffDisplayWhenIdle=false
      [AC][SuspendAndShutdown]
      AutoSuspendAction=0
"#;

/// SDDM logs in to Hyprland, again after a logout, as no greeter can show here. Hyprland's config
/// in `/etc/xdg`: scale 1 (it picks 2), no animations or blur (llvmpipe), no warps (the VM's tablet
/// doesn't see them), no nags; the session's environment to the user's systemd, for `desktop`.
const HYPRLAND: &str = r#"  - path: /etc/sddm.conf.d/50-trivm.conf
    content: |
      [Autologin]
      User={user}
      Session=hyprland
      Relogin=true
      [Theme]
      Current=maya
  - path: /etc/xdg/hypr/hyprland.conf
    content: |
      monitor = , preferred, auto, 1
      env = QT_ACCESSIBILITY,1
      exec-once = dbus-update-activation-environment --systemd --all
      animations {
        enabled = false
      }
      decoration {
        blur {
          enabled = false
        }
        shadow {
          enabled = false
        }
      }
      misc {
        disable_hyprland_logo = true
        disable_splash_rendering = true
        disable_hyprland_guiutils_check = true
        background_color = 0xffd0d0d0
      }
      ecosystem {
        no_update_news = true
        no_donation_nag = true
      }
      cursor {
        no_warps = true
      }
      bind = SUPER, Q, exec, foot
      bind = SUPER, C, killactive
      bind = SUPER, V, togglefloating
      bind = SUPER, M, exit
"#;

/// PipeWire's sockets, which the user's systemd, up since trivm's first SSH login, would load only
/// at the next boot: the first session's apps have sound too.
const HYPRLAND_RUN: &str = r#"  - [sh, -c, "systemctl --user -M {user}@ daemon-reload && systemctl --user -M {user}@ start sockets.target || true"]
"#;

/// LightDM logs in to Cinnamon, its greeter Mint's slick-greeter, which sets itself as the greeter;
/// Cinnamon's screen saver, which locks, and its power manager, which blanks, off for every user.
const CINNAMON: &str = r#"  - path: /etc/lightdm/lightdm.conf.d/50-trivm.conf
    content: |
      [Seat:*]
      autologin-user={user}
      autologin-user-timeout=0
      autologin-session=cinnamon
      user-session=cinnamon
      xserver-command=X -s 0 -dpms
  - path: /etc/dconf/db/local.d/00-trivm
    content: |
      [org/cinnamon/desktop/session]
      idle-delay=uint32 0
      [org/cinnamon/desktop/screensaver]
      idle-activation-enabled=false
      lock-enabled=false
      [org/cinnamon/settings-daemon/plugins/power]
      sleep-display-ac=0
"#;

/// Cinnamon built or installed from the seed, which holds Mint's packages, then its defaults. Linux
/// reads hdiutil's Rock Ridge before its Joliet, and its Rock Ridge has no names, so `norock`.
const CINNAMON_RUN: &str = r#"  - "mkdir -p /run/seed && mount -o ro,norock LABEL=cidata /run/seed && sh /run/seed/mint/build.sh /run/seed/mint && umount /run/seed || exit 1"
  - [dconf, update]
"#;

/// Cinnamon and 26.04's GNOME and Plasma bring NetworkManager, which netplan won't give a NIC
/// matched by its driver (`NM`): it takes every NIC as on Ubuntu's desktop, by DHCP with the MAC
/// address too, once netplan's rule against it and networkd go, with networkd's address.
const NM_UBUNTU: &str = r#"  - [rm, -f, /etc/netplan/50-cloud-init.yaml, /run/udev/rules.d/90-netplan.rules]
  - [netplan, set, --origin-hint, 90-trivm, renderer=NetworkManager]
  - [systemctl, disable, --now, systemd-networkd-wait-online.service, systemd-networkd.service, systemd-networkd.socket]
  - [netplan, apply]
  - [ip, address, flush, scope, global]
  - [systemctl, restart, NetworkManager]
"#;

/// dconf's system database `local` under the user's, for a desktop's defaults for every user.
const DCONF: &str = r#"  - path: /etc/dconf/profile/user
    content: |
      user-db:user
      system-db:local
"#;

/// GNOME brings the user's D-Bus under systemd, which the user's systemd, up since trivm's first
/// SSH login, gets when it starts again: GNOME and SSH sessions then share `/run/user/<uid>/bus`.
const GNOME_RUN: &str = r#"  - [dconf, update]
  - [su, {user}, -c, "mkdir -p ~/.config && echo yes > ~/.config/gnome-initial-setup-done"]
  - [sh, -c, "systemctl restart user@$(id -u {user})"]
"#;

/// GNOME brings NetworkManager, which sees no network while netplan gives the NIC to networkd, so
/// apps asking it think they are offline: once it is installed, netplan hands the NIC over, on the
/// same lease. Plasma comes without it here, and netplan would then hand the NIC to nothing.
const NM: &str = r#"  - path: /etc/netplan/90-trivm.yaml
    defer: true
    permissions: "0600"
    content: |
      network:
        version: 2
        renderer: NetworkManager
"#;

const NM_RUN: &str = "  - [netplan, apply]\n";

/// Root's, as Fedora's `/run/cloud-init` is root's only. 2 is done with recoverable errors, such
/// as Fedora's hostname, which cloud-init sets only on a later try.
const CLOUD_INIT_WAIT: &str =
  "sudo cloud-init status --wait >/dev/null; [ $? != 1 ] || sudo cloud-init status --long";

/// The first boot of a new Linux VM: cloud-init done. The seed goes then, or the desktop would
/// show it as a disk from the next boot on.
pub fn linux_setup(vm: &Vm) -> io::Result<()> {
  eprintln!("waiting for cloud-init to install the desktop (several minutes)");
  ssh::wait(vm, Duration::from_secs(600))?;
  ssh::output(vm, CLOUD_INIT_WAIT)?;
  if find(&vm.config.system)?.desktop == Desktop::Cinnamon {
    cinnamon_keep(vm)?;
  }

  match fs::remove_file(vm.path("seed.iso")) {
    Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
    _ => Ok(()),
  }
}

// MARK: Windows

/// Fails unless Homebrew's tools for Windows are on `PATH`, before the downloads they need.
fn tools() -> io::Result<()> {
  let path = env::var_os("PATH").unwrap_or_default();
  for x in ["qemu-system-aarch64", "swtpm", "wimlib-imagex"] {
    if !env::split_paths(&path).any(|p| p.join(x).is_file()) {
      return Err(bad(format!("{x} not found; brew install qemu swtpm wimlib")));
    }
  }

  Ok(())
}

/// Windows' install media in the cache, named after the ESD it is made from.
fn media(sys: &System) -> PathBuf {
  let name = sys.url.rsplit('/').next().unwrap_or(sys.name);
  vm::cache_dir().join(name).with_extension("pro.iso")
}

/// Windows' install media, made once from the ESD with wimlib as the Media Creation Tool makes it:
/// image 1's files, Windows PE and Setup (2, 3) as `sources/boot.wim`, Pro as `install.esd`, in an
/// ISO booted by its El Torito image for UEFI, which asks for no key. The ESD goes then.
fn windows_media(sys: &System) -> io::Result<PathBuf> {
  let iso = media(sys);
  vm::made(&vm::cache_dir())?;
  let _lock = lock(&iso)?;
  if iso.exists() {
    return Ok(iso);
  }

  let esd = download(sys.url, sys.sha256)?;
  // The media and the folder it is made of, at once: each 5.2 GB from the 4.5 GB ESD.
  let (cache, step) = (vm::cache_dir(), "making Windows' install media");
  let need = fs::metadata(&esd)?.len() * 5 / 2;
  room(&cache, need, step)?;
  eprintln!("making Windows' install media from {}", esd.display());
  // A make cut short left its folder.
  let dir = iso.with_extension("part");
  let part = iso.with_extension("part.iso");
  let _ = fs::remove_dir_all(&dir);
  if let Err(e) = make_media(&esd, &dir, &part) {
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_file(&part);
    return Err(ran_out(step, &cache, Some(need), e));
  }

  fs::rename(&part, &iso)?;
  fs::remove_dir_all(&dir)?;
  fs::remove_file(&esd)?;
  Ok(iso)
}

/// The media's files from the ESD in `dir`, then the ISO of them, `part`.
fn make_media(esd: &Path, dir: &Path, part: &Path) -> io::Result<()> {
  let wimlib = |cmd: &str, image: u32, to: &Path, opts: &[&str]| -> io::Result<()> {
    let mut c = Command::new("wimlib-imagex");
    run(c.arg(cmd).arg(esd).arg(image.to_string()).arg(to).args(opts)).map(|_| ())
  };

  wimlib("apply", 1, dir, &[])?;
  let boot = dir.join("sources/boot.wim");
  wimlib("export", 2, &boot, &["--compress=LZX"])?;
  wimlib("export", 3, &boot, &["--boot"])?;
  wimlib("export", WINDOWS_PRO, &dir.join("sources/install.esd"), &["--solid"])?;

  // UDF for install.esd, past ISO9660's 4 GiB; El Torito's image as its own sectors of 512 bytes.
  let efi = dir.join("efi/microsoft/boot/efisys_noprompt.bin");
  let sectors = fs::metadata(&efi)?.len() / 512;
  let mut hdiutil = Command::new("hdiutil");
  hdiutil.args(["makehybrid", "-quiet", "-iso", "-udf", "-default-volume-name", "WIN11_ARM64"]);
  hdiutil.arg("-eltorito-boot").arg(&efi).args(["-no-emul-boot", "-eltorito-platform", "0xEF"]);
  hdiutil.args(["-boot-load-size", &sectors.to_string(), "-ov", "-o"]);
  run(hdiutil.arg(part).arg(dir).stdin(Stdio::null())).map(|_| ())
}

/// The CDs of a Windows VM being set up: the install media and the seed.
pub fn windows_cds(vm: &Vm) -> io::Result<Vec<PathBuf>> {
  let cds = [media(find(&vm.config.system)?), vm.path("seed.iso")];
  Ok(match vm.setup {
    true => cds.into_iter().filter(|x| x.exists()).collect(),
    false => Vec::new(),
  })
}

/// The disk, the firmware's variables and the seed: `autounattend.xml`, the setup script its first
/// logon runs, trivm's key, Win32-OpenSSH's MSI, and virtio-net's and virtio-gpu's drivers from
/// virtio-win, the display's where Setup loads it (the `gpu` mark says the disk will have it).
fn windows(vm: &Vm) -> io::Result<()> {
  let virtio = download(VIRTIO.0, VIRTIO.1)?;
  let msi = download(OPENSSH.0, OPENSSH.1)?;
  sparse(&vm.path("disk.img"), vm.config.disk_bytes())?;
  qemu::platform(vm)?;

  let seed = vm.path("seed");
  fs::create_dir_all(&seed)?;
  fs::write(seed.join("autounattend.xml"), windows::autounattend(&computer_name(&vm.name)))?;
  fs::write(seed.join(windows::SETUP), windows::setup_script())?;
  fs::write(seed.join("key.pub"), ssh::public_key()? + "\n")?;
  fs::copy(&msi, seed.join("openssh.msi"))?;

  // The ISO's files are hard links across a driver's folders, read-only once extracted.
  let tmp = vm.path("virtio");
  fs::create_dir_all(&tmp)?;
  let mut tar = Command::new("tar");
  run(tar.arg("-xf").arg(&virtio).arg("-C").arg(&tmp).args(["NetKVM", "viogpudo"]))?;
  run(Command::new("chmod").arg("-R").arg("u+w").arg(&tmp))?;
  fs::rename(tmp.join("NetKVM/w11/ARM64"), seed.join("netkvm"))?;
  // Setup looks for `$WinPEDriver$` at each drive's root: it loads its drivers in Windows PE and
  // adds them to the system it installs.
  let gpu = seed.join("$WinPEDriver$/viogpudo");
  fs::create_dir_all(&gpu)?;
  for x in ["viogpudo.inf", "viogpudo.sys", "viogpudo.cat"] {
    fs::rename(tmp.join("viogpudo/w11/ARM64").join(x), gpu.join(x))?;
  }

  fs::remove_dir_all(&tmp)?;
  fs::write(vm.path(vm::GPU), "")?;

  let mut hdiutil = Command::new("hdiutil");
  hdiutil.args(["makehybrid", "-quiet", "-iso", "-joliet", "-default-volume-name", "TRIVM", "-o"]);
  run(hdiutil.arg(vm.path("seed.iso")).arg(&seed).stdin(Stdio::null()))?;
  fs::remove_dir_all(&seed)
}

/// The first boot of a new Windows VM: Setup installs from the media unattended, the first logon's
/// script starts sshd last; the desktop up, a restart without the media and the seed, and on
/// virtio-gpu, whose driver Setup added, not on ramfb, which Setup draws on.
pub fn windows_setup(vm: &mut Vm) -> io::Result<()> {
  eprintln!("installing Windows on {}, unattended (about 15 minutes)", vm.name);
  ssh::wait(vm, Duration::from_secs(5400))?;
  // The first sign-in finished first: it sets up the user's desktop.
  desktop(vm)?;
  eprintln!("restarting {} on virtio-gpu", vm.name);
  crate::stop(vm, false)?;
  vm::gone(fs::remove_file(vm.path("seed.iso")))?;
  crate::spawn_qemu(vm, &[])?;
  ssh::wait(vm, Duration::from_secs(300))
}

// MARK: All

/// Waits for the desktop: its processes running, then the screen lit, which takes macOS up to
/// half a minute more while it is busy starting.
pub fn desktop(vm: &Vm) -> io::Result<()> {
  let desktop = find(&vm.config.system)?.desktop;
  let names = match (vm.config.os(), desktop) {
    (Os::Macos, _) => "Dock Finder WallpaperAgent",
    (_, Desktop::Xfce) => "xfce4-session xfce4-panel xfdesktop",
    (_, Desktop::Plasma) => "ksmserver kwin_x11 plasmashell",
    (_, Desktop::Gnome | Desktop::GnomeWayland) => "gnome-shell",
    (_, Desktop::Cinnamon) => "cinnamon nemo-desktop",
    (_, Desktop::PlasmaWayland) => "kwin_wayland plasmashell",
    (_, Desktop::Hyprland) => "Hyprland",
    _ => "",
  };

  // Cinnamon now and then crashes within a second of its start, in Mesa's llvmpipe copying a
  // window's pixmap (`dri_set_tex_buffer2`), and its launcher runs Metacity: LightDM logs in
  // again. So Cinnamon is up once it has run for 3 seconds.
  let (again, steady) = match desktop {
    Desktop::Cinnamon => (
      format!("pgrep -u {USER} -x metacity >/dev/null && sudo -n systemctl restart lightdm; "),
      format!("sleep 3 && pgrep -u {USER} -x cinnamon >/dev/null && "),
    ),
    _ => (String::new(), String::new()),
  };

  let script = match vm.config.os() {
    Os::Windows => windows::DESKTOP.to_string(),
    _ => format!(
      "for i in $(seq 150); do {again}up=1; for x in {names}; do pgrep -u {USER} -x $x >/dev/null \
      || up=; done; [ $up ] && {steady}exit 0; sleep 2; done; echo 'no desktop in 5 minutes'; exit 1"
    ),
  };

  ssh::output(vm, &script)?;

  // A dark wallpaper would never count as lit, hence no error. Mint's is dark (a third of it lit),
  // and Cinnamon draws its desktop as it starts.
  let wait = match desktop {
    Desktop::Cinnamon => 0,
    _ => 60,
  };

  for _ in 0..wait {
    let lit = crate::ask(vm, "lit", "").ok().and_then(|x| x.parse::<f64>().ok());
    if lit.is_some_and(|x| x > 0.5) {
      break;
    }

    thread::sleep(Duration::from_secs(1));
  }

  thread::sleep(Duration::from_secs(2));
  Ok(())
}

/// Xfce at scale `$s`: GTK's windows at it, GTK's fonts at 96 dpi of its points, Qt's and X's
/// cursors at `Xft.dpi` (xfsettingsd puts it in X's resources), and xfwm4's frames from its
/// theme for the scale, unless the person chose another.
const XFCE_SCALE: &str = r#"x() { xfconf-query -c "$1" -p "$2" -n -t "$3" -s "$4"; }
x xsettings /Gdk/WindowScalingFactor int $s
x xsettings /Gdk/UnscaledDPI int $((96 * 1024))
x xsettings /Xft/DPI int $((96 * s))
t=Default; [ $s = 1 ] || t=Default-xhdpi
case $(xfconf-query -c xfwm4 -p /general/theme 2>/dev/null || echo Default) in
  Default | Default-xhdpi) x xfwm4 /general/theme string $t ;;
esac
"#;

/// GNOME at scale `$s`: its scaling factor, which it takes at its next login, as the scale of a
/// monitor it has no config of, and the monitor's scale now, as a temporary config: a persistent
/// one has GNOME Shell revert it in 20 seconds unless someone clicks Keep Changes.
const GNOME_SCALE: &str = r#"gsettings set org.gnome.desktop.interface scaling-factor $s
m=$(gdctl show | sed -n 's/^.*Monitor \([^ ]*\) (.*/\1/p' | head -1)
gdctl show | grep -q "Scale: $s.0" || gdctl set -L -M "$m" -p -s $s
"#;

/// Cinnamon at scale `$s` from its next login, which `linux_scale` asks for when Muffin's scale
/// differs: Muffin keeps the scale it logged in with, but for a monitor config sent over D-Bus.
const CINNAMON_SCALE: &str = r#"gsettings set org.cinnamon.desktop.interface scaling-factor $s
gdbus call --session --dest org.cinnamon.Muffin.DisplayConfig \
  --object-path /org/cinnamon/Muffin/DisplayConfig \
  --method org.cinnamon.Muffin.DisplayConfig.GetCurrentState |
  grep -q "'legacy-ui-scaling-factor': <$s>" || echo relogin
"#;

/// Plasma on X11 at scale `$s`: Qt's, GTK's and the fonts' from the next login, which
/// `linux_scale` asks for by printing `relogin`. A panel's thickness is in pixels at any scale: set
/// to Plasma's default, 44 pixels at 1x, times the scale, before a logout, which saves it.
const PLASMA_SCALE: &str = r#"[ "$(kreadconfig5 --file kdeglobals --group KScreen --key ScaleFactor --default 1)" = $s ] &&
  exit
o=$(xrandr | awk '/ connected/ { print $1; exit }')
kwriteconfig5 --file kdeglobals --group KScreen --key ScaleFactor $s
kwriteconfig5 --file kdeglobals --group KScreen --key ScreenScaleFactors "$o=$s;"
kwriteconfig5 --file kcmfonts --group General --key forceFontDPI $((96 * s))
qdbus org.kde.plasmashell /PlasmaShell org.kde.PlasmaShell.evaluateScript \
  "panels().forEach(p => p.height = 44 * $s)" >/dev/null 2>&1
qdbus org.kde.ksmserver /KSMServer logout 0 0 0 >/dev/null 2>&1
for _ in $(seq 30); do pgrep -u "$(id -u)" -x ksmserver >/dev/null || break; sleep 1; done
echo relogin
"#;

/// Plasma on Wayland at scale `$s`, at once, kept in KWin's config.
const PLASMA_WAYLAND_SCALE: &str = r#"o() { kscreen-doctor -o 2>/dev/null | sed 's/\x1b\[[0-9;]*m//g'; }
o | grep -q "Scale: $s$" ||
  kscreen-doctor "output.$(o | awk '/^Output:/ { print $3; exit }').scale.$s" >/dev/null 2>&1
"#;

/// Hyprland at scale `$s`, over its config's 1, until it reads its config again.
const HYPRLAND_SCALE: &str = r#"hyprctl monitors | grep -q "scale: $s.00" ||
  hyprctl keyword monitor ,preferred,auto,$s >/dev/null
"#;

/// Sets the desktop's scale to the screen's, at a start that boots the VM: VZ gives Linux no
/// density, so a desktop draws a 2x screen at 1x until told. Each keeps it in its settings, so a
/// VM started again at the same scale changes nothing.
pub fn linux_scale(vm: &Vm) -> io::Result<()> {
  // The session's process, for a desktop that takes its scale at a login.
  let (script, session) = match find(&vm.config.system)?.desktop {
    Desktop::Xfce => (XFCE_SCALE, ""),
    Desktop::Gnome | Desktop::GnomeWayland => (GNOME_SCALE, ""),
    Desktop::Cinnamon => (CINNAMON_SCALE, "cinnamon"),
    Desktop::Plasma => (PLASMA_SCALE, "ksmserver"),
    Desktop::PlasmaWayland => (PLASMA_WAYLAND_SCALE, ""),
    Desktop::Hyprland => (HYPRLAND_SCALE, ""),
    Desktop::Own => return Ok(()),
  };

  let s = vm.config.screen().scale;
  if ssh::output(vm, &format!("{}s={s}\n{script}", ssh::LINUX_SESSION))? == "relogin" {
    ssh::output(vm, &RELOGIN.replace("{user}", USER).replace("{session}", session))?;
    desktop(vm)?;
  }

  Ok(())
}

/// The desktop's session ended and begun again, the display manager logging in again: the old
/// session gone first, or its processes would pass for the new one's, killed after 30 seconds.
const RELOGIN: &str = r#"sudo -n systemctl stop display-manager
for _ in $(seq 30); do pgrep -u {user} -x {session} >/dev/null || break; sleep 1; done
sudo -n pkill -KILL -u {user} -x {session}
sudo -n systemctl start display-manager
"#;

/// The host's time zone, such as `Europe/Sofia`, for the guest.
fn timezone() -> String {
  let link = fs::read_link("/etc/localtime").unwrap_or_default();
  let link = link.to_string_lossy();
  link.split_once("zoneinfo/").map_or("UTC", |x| x.1).to_string()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn systems() {
    assert_eq!(find("macos-27").unwrap().os, Os::Macos);
    assert_eq!(find("windows-11").unwrap().os, Os::Windows);
    assert!(find("windows-10").is_err());
    let create = crate::args::help(Some("create"));
    assert!(SYSTEMS.iter().all(|x| crate::args::HELP.contains(x.name) && create.contains(x.name)));
    for x in SYSTEMS.iter().map(|x| (x.url, x.sha256)).chain([VIRTIO, OPENSSH]) {
      assert_eq!(x.1.len(), 64, "{}", x.0);
      assert!(x.1.chars().all(|x| x.is_ascii_hexdigit() && !x.is_ascii_uppercase()), "{}", x.0);
      let cdn = x.0.starts_with("http://dl.delivery.mp.microsoft.com/");
      assert!(x.0.starts_with("https://") || cdn, "{}", x.0);
    }

    // The media's lock isn't the ESD's, which its make takes too.
    let (sys, lock) = (find("windows-11").unwrap(), |x: &Path| x.with_extension("lock"));
    let esd = vm::cache_dir().join(sys.url.rsplit('/').next().unwrap());
    assert_eq!(esd.extension().unwrap(), "esd");
    assert_ne!(lock(&media(sys)), lock(&esd));
    assert!(media(sys).to_string_lossy().ends_with("_A64FRE_en-us.pro.iso"));
  }

  #[test]
  fn disk_room() {
    let redirect = "HTTP/2 302\r\ncontent-length: 0\r\nlocation: /x\r\n\r\n";
    let file = "HTTP/2 200\r\nContent-Length: 943232000\r\n\r\n";
    assert_eq!(content_length(&format!("{redirect}{file}")), Some(943232000));
    assert_eq!(content_length(&format!("{file}{}", "HTTP/1.1 200 OK\r\n")), None);
    assert_eq!(content_length("HTTP/2 200\r\ncontent-length: soon\r\n"), None);

    let dir = Path::new("/");
    let free = vm::free(dir).unwrap();
    assert!(free > 0 && room(dir, free / 2, "x").is_ok());
    let err = room(dir, free * 2, "converting a.img to a raw disk").unwrap_err().to_string();
    assert!(err.starts_with("converting a.img to a raw disk needs ") && err.contains("; / has "));
    let full = io::Error::from_raw_os_error(28);
    let err = ran_out("downloading a.img", dir, None, full).to_string();
    assert!(err.starts_with("downloading a.img: the disk is full; / has "), "{err}");
    assert_eq!(ran_out("x", dir, None, bad("other")).to_string(), "other");
    assert_eq!(vm::gb(25_595_669_503), "25.6 GB");
  }

  fn lint(cmd: &str, args: &[&str], text: &str) -> bool {
    use std::io::Write;

    let mut child = Command::new(cmd).args(args).stdin(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    child.wait().unwrap().success()
  }

  #[test]
  fn mac_files() {
    // The bytes that logged in on macOS 26.
    let kc = r"\114\273\141\027\322\274\335\352\243\271\037\175";
    assert_eq!(kcpassword("1234"), kc);
    assert_eq!(kcpassword("12345678901").len(), 12 * 4);
    assert_eq!(kcpassword("123456789012").len(), 24 * 4);

    let script = mac_script();
    assert!(script.contains(&format!("printf '{kc}' > /etc/kcpassword\n")));
    assert!(script.contains("rm -f /Library/LaunchDaemons/trivm.setup.plist /private/var/db/"));
    assert!(script.contains("shutdown -r now\n"));
    assert!(script.contains("defaults write $prefs/com.apple.screensaver idleTime -int 0\n"));
    assert!(lint("sh", &["-n"], &script));
    assert!(lint("plutil", &["-lint", "-s", "-"], &mac_daemon()));
    assert!(mac_daemon().contains("<string>/private/var/db/trivm-setup.sh</string>"));
    assert!(lint("sh", &["-n"], MAC_TUNE));
    assert!(lint("sh", &["-n"], MAC_MADE));
    assert!(lint("sh", &["-n"], MAC_LOCKED));
  }

  #[test]
  fn seed() {
    let linux = SYSTEMS.iter().filter(|x| x.os == Os::Linux);
    for sys in linux {
      let text = user_data(sys, "ssh-ed25519 AAAA trivm", "Europe/Sofia");
      assert!(text.starts_with("#cloud-config\n"));
      assert!(text.contains(r#"ssh_authorized_keys: ["ssh-ed25519 AAAA trivm"]"#));
      assert!(text.contains("timezone: Europe/Sofia\n"));
      assert!(text.contains("SetEnv DISPLAY=:0\n"));
      assert!(text.contains("'xdotool']\n"), "{}", sys.name);
      assert!(!text.contains('\t') && !text.contains("{user}"), "{}", sys.name);

      let (dm, login, nm) = match sys.desktop {
        Desktop::Xfce => ("lightdm", "autologin-user=user\n", false),
        Desktop::Plasma => ("sddm", "[Autologin]\n      User=user\n", false),
        Desktop::Gnome => ("gdm3", "AutomaticLogin=user\n", true),
        Desktop::Cinnamon => ("lightdm", "autologin-session=cinnamon\n", true),
        Desktop::GnomeWayland => ("gdm3", "AutomaticLogin=user\n", true),
        Desktop::PlasmaWayland => ("sddm", "[Autologin]\n      User=user\n", true),
        Desktop::Hyprland => ("sddm", "User=user\n      Session=hyprland\n", false),
        Desktop::Own => unreachable!(),
      };

      assert!(text.contains(&format!("[systemctl, enable, {dm}]\n")), "{}", sys.name);
      assert!(text.contains(login), "{}", sys.name);
      assert_eq!(text.contains("[netplan, apply]\n"), nm, "{}", sys.name);
      let mint =
        text.contains("norock LABEL=cidata /run/seed && sh /run/seed/mint/build.sh /run/seed/mint");
      assert_eq!(mint, sys.desktop == Desktop::Cinnamon, "{}", sys.name);
      let ubuntu = text.contains("renderer=NetworkManager]\n");
      assert_eq!(ubuntu, nm && sys.desktop != Desktop::Gnome, "{}", sys.name);
      assert_eq!(text.contains("renderer: NetworkManager\n"), nm && !ubuntu, "{}", sys.name);
      let dconf = nm && sys.desktop != Desktop::PlasmaWayland;
      assert_eq!(text.contains("system-db:local\n"), dconf, "{}", sys.name);

      let extension = "/usr/share/gnome-shell/extensions/trivm@vladkens.github.io/extension.js\n";
      let wayland = sys.desktop == Desktop::GnomeWayland;
      assert_eq!(text.contains(extension), wayland, "{}", sys.name);
      assert_eq!(text.contains("enabled-extensions=['trivm@vladkens.github.io']\n"), wayland);
      let hyprland = sys.desktop == Desktop::Hyprland;
      assert_eq!(text.contains("path: /etc/xdg/hypr/hyprland.conf\n"), hyprland, "{}", sys.name);
      assert_eq!(text.contains("--systemd --all\n"), hyprland, "{}", sys.name);
      assert_eq!(text.contains("-M user@ start sockets.target"), hyprland, "{}", sys.name);
      let x11 = !sys.desktop.wayland();
      assert_eq!(text.contains("GDK_CORE_DEVICE_EVENTS=1\n"), x11, "{}", sys.name);
    }

    // The extension as GNOME Shell reads it, out of the seed's YAML.
    let gnome = SYSTEMS.iter().find(|x| x.desktop == Desktop::GnomeWayland).unwrap();
    let text = user_data(gnome, "ssh-ed25519 AAAA trivm", "UTC");
    let js = text.split("extension.js\n    content: |\n").nth(1).unwrap();
    let js = js.split("runcmd:\n").next().unwrap();
    let js: Vec<&str> = js.lines().map(|x| x.strip_prefix("      ").unwrap_or(x)).collect();
    assert_eq!(js.join("\n").trim_end(), EXTENSION.trim_end());
    assert!(EXTENSION_METADATA.contains(r#""uuid": "trivm@vladkens.github.io""#));

    assert_eq!(
      meta_data("ubuntu-24.04", "02:aa:00:00:00:01"),
      "instance-id: ubuntu-24-04-02aa00000001\nlocal-hostname: ubuntu-24-04\n"
    );
    assert!(NETWORK_CONFIG.contains("driver: virtio_net\n"));
    assert!(NETWORK_CONFIG.contains("dhcp-identifier: mac\n"));
    assert!(!NETWORK_CONFIG.contains('\t'));
  }

  #[test]
  fn numbers() {
    let (cpus, memory) = limits(Os::Linux);
    let fit = |n, gib| {
      let c =
        Config { system: "ubuntu-24.04".into(), cpus: n, memory: gib, disk: 32, screen: None };
      fits(&c, &cpus, &memory).map_err(|e| e.to_string())
    };

    // 1 CPU where memory is tested: GitHub's macOS runner has 3 cores.
    assert_eq!(fit(1, 4), Ok(()));
    assert_eq!(fit(1, 0), Err("--memory 0: ubuntu-24.04 needs 1 GiB at least".into()));
    assert_eq!(fit(0, 4), Err("--cpus 0: ubuntu-24.04 needs 1 at least".into()));
    let most = NSProcessInfo::processInfo().physicalMemory() / vm::GIB;
    assert!(fit(1, most as u32).is_ok());
    let err = format!("--memory {}: {most} GiB at most on this Mac", most + 1);
    assert_eq!(fit(1, most as u32 + 1), Err(err));
    assert!(fit(64, 4).unwrap_err().ends_with(" at most on this Mac"));
    assert_eq!(*cpus.end(), NSProcessInfo::processInfo().processorCount() as u64);
    assert_eq!(limits(Os::Windows).0, 1..=*cpus.end());
  }

  #[test]
  fn computer_names() {
    for (name, host) in [
      ("windows-11", "windows-11"),
      ("windows-11-run-1", "windows-11-run"),
      ("my.test_vm-number-2", "my-test-vm-numb"),
      ("123", "win-123"),
      ("123456789012345a", "win-12345678901"),
      ("_", "win"),
      ("-x-", "x"),
    ] {
      assert_eq!(computer_name(name), host, "{name}");
    }
  }
}
