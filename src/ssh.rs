// Copyright (c) vladkens | MIT License | https://github.com/vladkens/trivm
//! Commands and files through the system's `ssh` and `scp` with trivm's own key, `exec`'s with
//! `desktop` on macOS and Linux; the password for a guest's first login comes from trivm itself
//! as `SSH_ASKPASS`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};

use crate::vm::{self, Os, Vm};
use crate::{bad, run, run_with, windows};

/// Set when trivm runs as `ssh`'s askpass program: it prints the guest's password.
pub const ASKPASS: &str = "TRIVM_ASKPASS";

/// trivm's key, made on first use beside its place, then moved there, the public half last: a
/// public half there is whole.
pub fn key() -> io::Result<PathBuf> {
  let path = vm::data_dir().join("id_ed25519");
  if path.with_extension("pub").exists() {
    return Ok(path);
  }

  // Two first uses at once make one key.
  vm::made(&vm::data_dir())?;
  let lock = fs::File::create(path.with_extension("lock"))?;
  lock.lock()?;
  if !path.with_extension("pub").exists() {
    let new = path.with_extension(format!("new{}", process::id()));
    let public = |x: &Path| PathBuf::from(format!("{}.pub", x.display()));
    let _ = fs::remove_file(&new);
    let _ = fs::remove_file(public(&new));
    run(
      Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "trivm", "-f"])
        .arg(&new),
    )?;
    fs::rename(&new, &path)?;
    fs::rename(public(&new), public(&path))?;
  }

  Ok(path)
}

pub fn public_key() -> io::Result<String> {
  Ok(fs::read_to_string(key()?.with_extension("pub"))?.trim().to_string())
}

/// The guest's address and SSH's forwarded port, if any, of a running VM: a stopped VM's may be
/// another VM's by now. The port is read once the VM runs, as a start saves it before that.
pub fn ip(vm: &Vm) -> io::Result<(String, Option<u16>)> {
  if vm.pid().is_none() {
    return Err(bad(format!("{} isn't running; trivm start {}", vm.name, vm.name)));
  }

  let port = vm.saved_port();
  let ip = match port {
    Some(_) => Some("127.0.0.1".to_string()),
    None => vm.ip(),
  };

  Ok((ip.ok_or_else(|| bad(format!("{} has no address yet", vm.name)))?, port))
}

/// Whether the guest's SSH port takes a connection now.
pub fn answers(vm: &Vm) -> bool {
  let addr = ip(vm).ok().and_then(|(ip, port)| format!("{ip}:{}", port.unwrap_or(22)).parse().ok());
  addr.is_some_and(|x: SocketAddr| TcpStream::connect_timeout(&x, Duration::from_secs(2)).is_ok())
}

/// The guest's SSH as `ip` or `ip:port`.
pub fn address(vm: &Vm) -> io::Result<String> {
  Ok(match ip(vm)? {
    (ip, Some(port)) => format!("{ip}:{port}"),
    (ip, None) => ip,
  })
}

/// Options for both `ssh` and `scp`: trivm's key, kept out of the user's agent (`AddKeysToAgent`
/// in their config would add each data folder's key), the guest's host key neither checked nor
/// kept (a new VM has a new one at the same address).
fn options(key: &Path) -> Vec<String> {
  let key = key.to_string_lossy();
  let opts = [
    "StrictHostKeyChecking=no",
    "UserKnownHostsFile=/dev/null",
    "LogLevel=ERROR",
    "ConnectTimeout=5",
    "ServerAliveInterval=10",
    "IdentitiesOnly=yes",
    "AddKeysToAgent=no",
  ];
  let mut args = vec!["-i".to_string(), key.into_owned()];
  args.extend(opts.iter().flat_map(|x| ["-o".to_string(), x.to_string()]));
  args
}

/// `ssh` to the guest, its command line to add.
pub fn ssh(vm: &Vm) -> io::Result<Command> {
  let mut cmd = Command::new("ssh");
  cmd.args(options(&key()?)).args(["-o", "BatchMode=yes"]);
  let (ip, port) = ip(vm)?;
  if let Some(port) = port {
    cmd.args(["-p", &port.to_string()]);
  }

  cmd.arg(format!("{}@{ip}", vm::USER));
  Ok(cmd)
}

/// A script as the guest runs it: the command line and what goes to its input first; Windows'
/// as PowerShell, read from the input, others' by the user's shell.
fn remote(vm: &Vm, script: &str) -> (String, Vec<u8>) {
  match vm.config.os() {
    Os::Windows => (windows::POWERSHELL.into(), windows::input(script)),
    _ => (script.into(), Vec::new()),
  }
}

/// The remote command line: one argument is a shell line as it is, more are quoted each.
pub fn line(cmd: &[String]) -> String {
  match cmd {
    [one] => one.clone(),
    _ => cmd.iter().map(|x| quote(x)).collect::<Vec<_>>().join(" "),
  }
}

pub fn quote(x: &str) -> String {
  let safe =
    !x.is_empty() && x.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:@%+,".contains(c));
  match safe {
    true => x.to_string(),
    false => format!("'{}'", x.replace('\'', r"'\''")),
  }
}

/// `desktop <program> [args]` on macOS: a launchd job in the user's GUI session, as SSH has no API
/// to start one there; launchd's, the program has its own TCC grants, not sshd's. Booting a job out
/// kills its program: finished jobs go at a later call, once their folder, their call's, is gone.
const MACOS_DESKTOP: &str = r#"desktop() {
  if [ $# -eq 0 ]; then
    echo 'usage: desktop <program> [args]' >&2
    return 2
  fi
  local exe=$1 uid tmp d job s=0 x n=0 up=0 log
  case $exe in
    */*) ;;
    *) exe=$(whence -p -- "$exe") || exe= ;;
  esac
  case $exe in
    /*) ;;
    ?*) exe=$PWD/$exe ;;
  esac
  exe=${exe%/}
  log=$HOME/desktop-logs/${exe##*/}.log
  if [ -d "$exe" ] && [ "${exe%.app}" != "$exe" ]; then
    shift
    mkdir -p "${log%/*}" || return
    [ $# -eq 0 ] || set -- --args "$@"
    open -a "$exe" --stdout "$log" --stderr "$log" "$@"
    return
  fi
  if [ ! -f "$exe" ] || [ ! -x "$exe" ]; then
    echo "desktop: no program $1" >&2
    return 127
  fi
  shift
  mkdir -p "${log%/*}" || return
  uid=$(id -u)
  tmp=$(getconf DARWIN_USER_TEMP_DIR)
  launchctl print "gui/$uid" | awk '$1 == 0 && $3 ~ /^trivm\.desktop\./ { print $3 }' |
    while read -r x; do
      [ -d "$tmp/$x" ] || launchctl bootout "gui/$uid/$x" 2>/dev/null || :
    done
  d=$(mktemp -d "$tmp/trivm.desktop.XXXXXXXXXX") || return
  job=${d##*/}
  cat > "$d/job.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>$job</string>
<key>ProgramArguments</key><array/>
<key>EnvironmentVariables</key><dict/>
<key>ProcessType</key><string>Interactive</string>
<key>AbandonProcessGroup</key><true/>
<key>RunAtLoad</key><true/>
</dict></plist>
EOF
  for x in "$exe" "$@"; do
    plutil -insert ProgramArguments -string "$x" -append "$d/job.plist" || s=1
  done
  [ $s -eq 0 ] && plutil -insert WorkingDirectory -string "$PWD" "$d/job.plist" &&
    plutil -insert StandardOutPath -string "$log" "$d/job.plist" &&
    plutil -insert StandardErrorPath -string "$log" "$d/job.plist" &&
    plutil -insert EnvironmentVariables.PATH -string "$PATH" "$d/job.plist" &&
    launchctl bootstrap "gui/$uid" "$d/job.plist" || { rm -rf "$d"; return 1; }
  # The domain's line of the job: its pid and last status, not its arguments, which may say
  # anything. A pid may be there before the program fails to run: it counts once seen for 0.2 s.
  while [ $n -lt 100 ]; do
    s=$(launchctl print "gui/$uid" | awk -v job="$job" '$3 == job { print $1, $2 }')
    case $s in
      '' | '0 -') ;;
      0\ *) s=${s#0 } && break ;;
      *) up=$((up + 1)) && [ $up -eq 3 ] && s=up && break ;;
    esac
    n=$((n + 1))
    sleep 0.1
  done
  [ "$s" = up ] || launchctl bootout "gui/$uid/$job"
  rm -rf "$d"
  case $s in
    up | 0) return 0 ;;
    '' | '0 -') echo "desktop: $exe didn't start in 10 seconds" >&2 ;;
    78) echo "desktop: $exe exited: 78, launchd's EX_CONFIG when it can't run it" >&2 ;;
    -*) echo "desktop: $exe ended on signal ${s#-}" >&2 ;;
    *) echo "desktop: $exe exited: $s" >&2 ;;
  esac
  return 1
}
"#;

/// `exec`'s command in the desktop's session on Linux, once it is up: the environment the desktop
/// gave the user's systemd, which quotes it for `eval`, for SSH's tty session; SSH's own `PATH`,
/// `PWD` and `SSH_*` kept.
pub const LINUX_SESSION: &str = r#"_session=$(systemctl --user show-environment 2>/dev/null)
if grep -Eq '^(WAYLAND_)?DISPLAY=' <<<"$_session"; then
  while IFS= read -r _x; do
    case $_x in PATH=* | PWD=* | SSH_*) ;; *) eval "export $_x" ;; esac
  done <<<"$_session"
fi
unset _session _x
"#;

/// `desktop <program> [args]` on Linux: a service of the user's systemd, with the desktop's
/// environment and the variables the command exported or changed (sshd's `DISPLAY` if the desktop
/// gave none); `$` doubled against systemd's expansion; forks kept; failed units reset.
const LINUX_DESKTOP: &str = r#"_desktop_env=$(for k in $(compgen -e); do printf '%s=%q\n' "$k" "${!k}"; done)
desktop() {
  if [ $# -eq 0 ]; then
    echo 'usage: desktop <program> [args]' >&2
    return 2
  fi
  local exe=$1 unit k v state= code= status= log
  case $exe in
    */*) ;;
    *) exe=$(type -P -- "$exe") || exe= ;;
  esac
  case $exe in
    /*) ;;
    ?*) exe=$PWD/$exe ;;
  esac
  if [ ! -f "$exe" ] || [ ! -x "$exe" ]; then
    echo "desktop: no program $1" >&2
    return 127
  fi
  shift
  log=$HOME/desktop-logs/${exe##*/}.log
  mkdir -p "${log%/*}" || return
  set -- "$exe" "${@//\$/\$\$}"
  for k in $(compgen -e); do
    case $k in PWD | OLDPWD | SHLVL | _) continue ;; esac
    case $'\n'$_desktop_env$'\n' in
      *$'\n'"$k=$(printf %q "${!k}")"$'\n'*) ;;
      *) set -- -E "$k=${!k}" "$@" ;;
    esac
  done
  if ! systemctl --user show-environment | grep -Eq '^(WAYLAND_)?DISPLAY='; then
    set -- -E "DISPLAY=$DISPLAY" "$@"
  fi
  unit=trivm-desktop-$(date +%s%N)
  systemctl --user list-units --state=failed --plain --no-legend 'trivm-desktop-*' |
    while read -r k v; do
      k=${k#trivm-desktop-}
      if [ "${k%.service}" -lt "$((${unit#trivm-desktop-} - 10000000000))" ]; then
        systemctl --user reset-failed "trivm-desktop-$k" 2>/dev/null || true
      fi
    done
  systemd-run --user --quiet --unit="$unit" --service-type=exec --same-dir -E "PATH=$PATH" \
    -p KillMode=process -p "StandardOutput=append:$log" -p "StandardError=append:$log" "$@" || {
    systemctl --user reset-failed "$unit" 2>/dev/null || true
    echo "desktop: $exe couldn't be executed" >&2
    return 1
  }
  sleep 0.2
  while IFS== read -r k v; do
    case $k in
      ActiveState) state=$v ;;
      ExecMainCode) code=$v ;;
      ExecMainStatus) status=$v ;;
    esac
  done <<EOF
$(systemctl --user show -p ActiveState -p ExecMainCode -p ExecMainStatus "$unit")
EOF
  [ "$state" = active ] && return
  systemctl --user reset-failed "$unit" 2>/dev/null || true
  case $code:$status in
    *:0) return 0 ;;
    1:*) echo "desktop: $exe exited: $status" >&2 ;;
    *) echo "desktop: $exe ended on signal $status" >&2 ;;
  esac
  return 1
}
"#;

/// `exec`'s command line: `desktop` defined, on Linux in the desktop's session, then the command,
/// which ends with `tag`'s code.
fn exec_line(os: Os, cmd: &[String], tag: &str) -> String {
  match os {
    Os::Macos => format!("{MACOS_DESKTOP}{}", tagged(&line(cmd), tag)),
    Os::Linux => format!("{LINUX_SESSION}{LINUX_DESKTOP}{}", tagged(&line(cmd), tag)),
    Os::Windows => windows::line(cmd),
  }
}

/// The command in a subshell, so an `exit` in it ends only that, then its code after the tag,
/// `\036<tag>\036`, on stdout and stderr: `printf` makes the `\036`s, so the tag is in no command
/// line that `ps` in the command would print.
fn tagged(line: &str, tag: &str) -> String {
  let tag = format!(r"printf '\036%s\036%03d' {tag} $trivm_code");
  format!("(\n{line}\n)\ntrivm_code=$?\n{tag}\n{tag} >&2\nexit $trivm_code\n")
}

/// A command through SSH, done at its tags: sshd waits for all that holds its output, such as the
/// program `wl-copy` leaves serving the clipboard. Windows' sshd ends with its shell: no tags.
pub fn exec(vm: &Vm, cmd: &[String]) -> io::Result<ExitStatus> {
  let mut tag = [0u8; 8];
  fs::File::open("/dev/urandom")?.read_exact(&mut tag)?;
  let tag: String = tag.iter().map(|x| format!("{x:02x}")).collect();
  let (line, input) = remote(vm, &exec_line(vm.config.os(), cmd, &tag));
  let mut cmd = ssh(vm)?;
  cmd.arg("--").arg(line);
  let tag = format!("\x1e{tag}\x1e");
  ended(&mut cmd, &input, tag.as_bytes(), &mut io::stdout(), &mut io::stderr())
}

const SIGPIPE: i32 = 13;

/// Runs `cmd` with its stdout and stderr copied to `out` and `err` up to `tag` on both, its code
/// after it, then kills it; or to their end with no tags. A closed `out` ends it as SIGPIPE. Its
/// stdin is trivm's, after `input`.
fn ended(
  cmd: &mut Command,
  input: &[u8],
  tag: &[u8],
  out: &mut (dyn Write + Send),
  err: &mut (dyn Write + Send),
) -> io::Result<ExitStatus> {
  if !input.is_empty() {
    cmd.stdin(Stdio::piped());
  }

  let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
  // On a thread left behind: a read of a terminal may never end, and the command ends without it.
  if let Some(mut x) = child.stdin.take() {
    let input = input.to_vec();
    thread::spawn(move || x.write_all(&input).and_then(|_| io::copy(&mut io::stdin(), &mut x)));
  }

  let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
  let (tx, rx) = mpsc::channel();
  thread::scope(|s| {
    let tx2 = tx.clone();
    s.spawn(move || tx.send(stdout.map_or(Ok(None), |x| copy_to_tag(x, out, tag))));
    s.spawn(move || tx2.send(stderr.map_or(Ok(None), |x| copy_to_tag(x, err, tag))));

    // A side that fails ends the other with the command.
    let (mut code, mut tags, mut failed) = (0, 0, None);
    for x in rx.iter().take(2) {
      match x {
        Ok(Some(x)) => (code, tags) = (x, tags + 1),
        Ok(None) => {}
        Err(e) => {
          let _ = child.kill();
          failed = Some(e);
        }
      }
    }

    if tags == 2 || failed.is_some() {
      let _ = child.kill();
      let _ = child.wait();
    }

    match failed {
      Some(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(ExitStatus::from_raw(SIGPIPE)),
      Some(e) => Err(e),
      None if tags == 2 => Ok(ExitStatus::from_raw(code << 8)),
      None => child.wait(),
    }
  })
}

/// Copies `from` to `to` up to `tag` and the 3 digits after it, returned as the code; or to the
/// end of `from`, returning none.
fn copy_to_tag(mut from: impl Read, to: &mut dyn Write, tag: &[u8]) -> io::Result<Option<i32>> {
  let (mut buf, mut chunk) = (Vec::new(), [0u8; 8192]);
  loop {
    let n = match from.read(&mut chunk) {
      Ok(n) => n,
      Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
      Err(e) => return Err(e),
    };

    if n == 0 {
      to.write_all(&buf)?;
      to.flush()?;
      return Ok(None);
    }

    buf.extend_from_slice(&chunk[..n]);
    let at = buf.windows(tag.len()).position(|x| x == tag);
    let code = at.and_then(|at| buf.get(at + tag.len()..at + tag.len() + 3));
    if let (Some(at), Some(code)) = (at, code) {
      let code = std::str::from_utf8(code).ok().and_then(|x| x.parse().ok()).unwrap_or(1);
      to.write_all(&buf[..at])?;
      to.flush()?;
      return Ok(Some(code));
    }

    // What may be the tag's start stays until the next read tells.
    let keep = match at {
      Some(at) => buf.len() - at,
      None => {
        (1..tag.len().min(buf.len() + 1)).rev().find(|&x| buf.ends_with(&tag[..x])).unwrap_or(0)
      }
    };

    to.write_all(&buf[..buf.len() - keep])?;
    to.flush()?;
    buf.drain(..buf.len() - keep);
  }
}

/// A shell script's output, which must succeed.
pub fn output(vm: &Vm, script: &str) -> io::Result<String> {
  let (line, input) = remote(vm, script);
  let out = run_with(ssh(vm)?.arg("--").arg(line), &input)?;
  Ok(String::from_utf8_lossy(&out).trim().to_string())
}

pub fn interactive(vm: &Vm) -> io::Result<ExitStatus> {
  let mut cmd = ssh(vm)?;
  cmd.arg("-t");
  if vm.config.os() == Os::Windows {
    cmd.arg("--").arg(windows::shell());
  }

  cmd.status()
}

/// The VM and the path of a `cp` side that names a VM's file, `<vm>:<path>`.
pub fn vm_path(x: &str) -> Option<(&str, &str)> {
  x.split_once(':').filter(|(name, _)| !name.is_empty() && !name.contains('/'))
}

/// `scp -r` between the host and VMs, `<vm>:<path>` naming a VM's file; a VM whose SSH is a
/// forwarded port is an `scp://` URL, whose path is from the user's home, or absolute after `/`.
/// A host's file that isn't there fails as a VM's does in scp, not with its 255.
pub fn cp(src: &str, dst: &str) -> io::Result<ExitStatus> {
  if vm_path(src).is_none() {
    match Path::new(src).try_exists() {
      Ok(true) => {}
      Ok(false) => return Err(bad(format!("{src}: No such file or directory"))),
      Err(e) => return Err(bad(format!("{src}: {e}"))),
    }
  }

  let side = |x: &str| -> io::Result<String> {
    let Some((name, path)) = vm_path(x) else { return Ok(x.to_string()) };
    let vm = Vm::open(name)?;
    let (ip, port) = ip(&vm)?;
    Ok(url(&ip, port, path))
  };

  let (src, dst) = (side(src)?, side(dst)?);
  Command::new("scp")
    .args(options(&key()?))
    .args(["-o", "BatchMode=yes", "-r", "-q", &src, &dst])
    .status()
}

/// The guest's side of `scp`: an `scp://` URL with a port, whose path scp decodes (`%` escapes,
/// `+` as a space), so all but plain characters are escaped. Windows' sshd finds no path with `\`
/// in it: `/` in its place.
fn url(ip: &str, port: Option<u16>, path: &str) -> String {
  let Some(port) = port else { return format!("{}@{ip}:{path}", vm::USER) };
  let path: String = path
    .bytes()
    .map(|x| match x {
      b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
        (x as char).to_string()
      }
      b'\\' => "/".to_string(),
      _ => format!("%{x:02X}"),
    })
    .collect();
  format!("scp://{}@{ip}:{port}/{path}", vm::USER)
}

/// Waits until the guest runs a command over SSH with trivm's key.
pub fn wait(vm: &Vm, timeout: Duration) -> io::Result<()> {
  let start = Instant::now();
  let mut last = "no address yet".to_string();
  while start.elapsed() < timeout {
    if vm.pid().is_none() {
      return Err(bad(format!("{} stopped; see {}", vm.name, vm.state("log").display())));
    }

    if vm.ip().is_some() {
      // `exit 0` runs in cmd, Windows' shell, too.
      match ssh(vm)?.args(["--", "exit 0"]).stdin(Stdio::null()).output() {
        Ok(x) if x.status.success() => return Ok(()),
        Ok(x) => last = String::from_utf8_lossy(&x.stderr).trim().to_string(),
        Err(e) => last = e.to_string(),
      }
    }

    thread::sleep(Duration::from_secs(3));
  }

  Err(bad(format!("{} doesn't answer SSH: {last}", vm.name)))
}

/// Runs `script` as the guest's user with the password, trivm answering ssh's prompt: a macOS
/// guest's first login, before it has trivm's key, or with the key once it has (a setup cut
/// short). `sudo -S` in it reads the password from stdin.
pub fn with_password(vm: &Vm, script: &str, timeout: Duration) -> io::Result<()> {
  let exe = env::current_exe()?;
  let start = Instant::now();
  let mut last = "no address yet".to_string();
  while start.elapsed() < timeout {
    if vm.pid().is_none() {
      return Err(bad(format!("{} stopped; see {}", vm.name, vm.state("log").display())));
    }

    if let Some(ip) = vm.ip() {
      let mut cmd = Command::new("ssh");
      cmd.args(options(&key()?));
      cmd.args(["-o", "BatchMode=no", "-o", "NumberOfPasswordPrompts=1"]);
      cmd.args(["-o", "PreferredAuthentications=publickey,password,keyboard-interactive"]);
      cmd.arg(format!("{}@{ip}", vm::USER)).arg("--").arg(script);
      cmd.env("SSH_ASKPASS", &exe).env("SSH_ASKPASS_REQUIRE", "force").env(ASKPASS, "1");
      cmd
        .env("DISPLAY", "trivm")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

      let mut child = cmd.spawn()?;
      if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "{}", vm::PASSWORD);
      }

      let out = child.wait_with_output()?;
      if out.status.success() {
        return Ok(());
      }

      last = String::from_utf8_lossy(&out.stderr).trim().to_string();
    }

    thread::sleep(Duration::from_secs(5));
  }

  Err(bad(format!("{} doesn't take the password over SSH: {last}", vm.name)))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn lines() {
    let v = |x: &[&str]| x.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(line(&v(&["ls -la | wc -l"])), "ls -la | wc -l");
    // zsh expands a word that starts with `=`; a first word with one sets a variable.
    assert_eq!(
      line(&v(&["echo", "a b", "it's", "x=1", "=ls"])),
      r"echo 'a b' 'it'\''s' 'x=1' '=ls'"
    );
    assert_eq!(quote(""), "''");
  }

  /// `exec`'s line run by a shell on the host, as the guest runs it: its stdout, stderr and code.
  fn exec_in(sh: &mut Command, os: Os, cmd: &str) -> (String, String, Option<i32>) {
    let line = exec_line(os, &[cmd.to_string()], "0123abcd");
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let tag = b"\x1e0123abcd\x1e";
    let status = ended(sh.args(["-c", &line]), &[], tag, &mut out, &mut err).unwrap();
    let text = |x: Vec<u8>| String::from_utf8_lossy(&x).into_owned();
    (text(out), text(err), status.code())
  }

  #[test]
  fn desktop() {
    // Each system's `desktop` in its shell, refusing no program and a missing one.
    let cmd = "desktop; echo $?; desktop /nope 2>&1; echo $?";
    for (shell, os) in [("zsh", Os::Macos), ("bash", Os::Linux)] {
      let (out, _, _) = exec_in(&mut Command::new(shell), os, cmd);
      assert_eq!(out, "2\ndesktop: no program /nope\n127\n", "{shell}");
    }
  }

  #[test]
  fn ends() {
    // An `exit`, output with no newline and a `\036` in it, and a program left holding the output:
    // the command ends with its own code, not when that program ends.
    let cmd = "printf 'a\\036b'; printf x >&2; sleep 9 & exit 3";
    for (shell, os) in [("zsh", Os::Macos), ("bash", Os::Linux)] {
      let start = Instant::now();
      let res = exec_in(&mut Command::new(shell), os, cmd);
      assert!(start.elapsed() < Duration::from_secs(5), "{shell}");
      assert_eq!(res, ("a\x1eb".to_string(), "x".to_string(), Some(3)), "{shell}");
    }
  }

  #[test]
  fn input() {
    // The input before trivm's own, which `read` needs no more of.
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut sh = Command::new("sh");
    sh.args(["-c", "read -r x; echo \"got $x\""]);
    let status = ended(&mut sh, b"a b\n", b"\x1etag\x1e", &mut out, &mut err).unwrap();
    assert_eq!((out, status.code()), (b"got a b\n".to_vec(), Some(0)));
  }

  #[test]
  fn tags() {
    // A byte a read, so the tag comes in pieces.
    struct Slow<'a>(&'a [u8]);
    impl Read for Slow<'_> {
      fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some((x, rest)) = self.0.split_first() else { return Ok(0) };
        (buf[0], self.0) = (*x, rest);
        Ok(1)
      }
    }

    let tag = b"\x1etag\x1e";
    let cases: &[(&[u8], &[u8], Option<i32>)] = &[
      (b"ab\x1etag\x1e007more", b"ab", Some(7)),
      (b"\x1etag\x1e255", b"", Some(255)),
      (b"a\x1eta\x1etag\x1e", b"a\x1eta\x1etag\x1e", None),
      (b"\x1eta", b"\x1eta", None),
    ];
    for (input, want, code) in cases {
      let mut out = Vec::new();
      assert_eq!(copy_to_tag(Slow(input), &mut out, tag).unwrap(), *code);
      assert_eq!(out, *want);
      let mut out = Vec::new();
      assert_eq!(copy_to_tag(*input, &mut out, tag).unwrap(), *code);
      assert_eq!(out, *want);
    }
  }

  #[test]
  fn session() {
    // The desktop's environment from systemd, its quoting read, SSH's own kept; none without a
    // desktop.
    let dir = env::temp_dir().join(format!("trivm-session-{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    let systemctl = dir.join("systemctl");
    let path = format!("{}:{}", dir.display(), env::var("PATH").unwrap());

    let cmd = r#"echo "$WAYLAND_DISPLAY|$XDG_SESSION_TYPE|$A|$PWD|$SSH_X|${PATH%%:*}""#;
    let env = "PATH=/no\nPWD=/no\nSSH_X=no\nWAYLAND_DISPLAY=wayland-0\nXDG_SESSION_TYPE=wayland\n";
    for (env, want) in [
      (
        format!("{env}A=$'a \\'b\\\\'\n"),
        format!("wayland-0|wayland|a 'b\\|/|ssh|{}", dir.display()),
      ),
      ("XDG_SESSION_TYPE=tty\n".into(), format!("|||/|ssh|{}", dir.display())),
    ] {
      fs::write(&systemctl, format!("#!/bin/sh\nprintf '%s' '{}'\n", env.replace('\'', r"'\''")))
        .unwrap();
      fs::set_permissions(&systemctl, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

      let mut sh = Command::new("bash");
      sh.current_dir("/").env("PATH", &path).env("SSH_X", "ssh");
      sh.env_remove("WAYLAND_DISPLAY").env_remove("XDG_SESSION_TYPE");
      assert_eq!(exec_in(&mut sh, Os::Linux, cmd).0.trim(), want);
    }

    fs::remove_dir_all(&dir).unwrap();
  }

  #[test]
  fn sides() {
    assert_eq!(vm_path("a:/x"), Some(("a", "/x")));
    assert_eq!(vm_path("a:"), Some(("a", "")));
    assert_eq!(vm_path("./a:b"), None);
    assert_eq!(vm_path(":x"), None);
    assert_eq!(vm_path("x"), None);

    // A host's file that isn't there, before any VM is looked up.
    let err = cp("/nonexistent-x", "nonexistent-vm:/tmp").unwrap_err();
    assert_eq!(err.to_string(), "/nonexistent-x: No such file or directory");
  }

  #[test]
  fn urls() {
    assert_eq!(url("192.168.64.2", None, "/tmp/"), "user@192.168.64.2:/tmp/");
    assert_eq!(url("127.0.0.1", Some(50022), "C:/x"), "scp://user@127.0.0.1:50022/C:/x");
    assert_eq!(url("127.0.0.1", Some(50022), ""), "scp://user@127.0.0.1:50022/");
    let path = "C:\\a+b 100%/é@x";
    assert_eq!(
      url("127.0.0.1", Some(1), path),
      "scp://user@127.0.0.1:1/C:/a%2Bb%20100%25/%C3%A9%40x"
    );
    assert_eq!(url("10.0.0.2", None, "/a+b 100%"), "user@10.0.0.2:/a+b 100%");
  }
}
