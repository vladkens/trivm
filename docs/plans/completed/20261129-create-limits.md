Done: 2026-11-29

# create checks its numbers

`create --memory 0` passes the argument check, claims the VM, converts the disk, then fails at its
first start with VZ's raw "memorySize is less than minimumAllowedMemorySize", leaving the VM in
state `new` with 1.8 GB of data; `--cpus 64` on a 10-core Mac is accepted, and `list` shows 64.
Done when bad values are refused at once with a clear message and nothing in `list`, a create
whose first start fails leaves nothing, and a normal `create ubuntu-24.04` still works.

## Decisions

- The limits are what runs the VM allows and this Mac has: VZ's `minimumAllowedCPUCount` to
  `maximumAllowedCPUCount` and its memory's (1 to 64 CPUs, 4 MiB to 32 GiB here), QEMU's for
  Windows, each up to this Mac's cores and memory (`NSProcessInfo`). VZ and QEMU on
  Hypervisor.framework both take up to 64 CPUs whatever the cores: QEMU 11.1 started 64 and
  failed at 65 with `HV_NO_RESOURCES`; it takes any memory, even past the Mac's.
- macOS needs more than VZ's least, and only its IPSW says how much
  (`VZMacOSConfigurationRequirements`: 2 CPUs and 4 GiB for 27). VZ's limits are checked before
  anything, the IPSW's download included, so 0 is refused at once; the IPSW's least once it is in
  the cache, before the VM is claimed. The IPSW's requirements are read by one routine for both
  this and the hardware model, its completion handler `Send`, as VZ calls it on any thread.
- The message says the side that is wrong, in `create`'s units: "--memory 0: ubuntu-24.04 needs 1
  GiB at least", "--cpus 64: 10 at most on this Mac".
- A create whose install fails already removes the VM; one whose first start fails (VZ refusing
  the VM, the setup failing) now removes it too, stopped at once as `delete` does, and says so:
  only while it is this create's VM (its data folder's inode) and still new, not one another
  start set up or another create made again of its name meanwhile.
  A create cut short, by Ctrl+C, still leaves a `new` VM that `start` sets up.
- Only `create`: `start` reads cpus and memory from the VM's config, which the person may edit,
  and VZ's own error says what is wrong there.

## Tasks

- [x] 1. The limits from VZ, QEMU, the Mac and the IPSW, checked before the VM is made.
- [x] 2. A failed first start removes the VM.
- [x] 3. The proof: bad values refused at once, `list` empty; a create killed in its setup gone;
  a normal `create ubuntu-24.04`.

## Checks

- `make check`, `make test`; a unit test of the limits' messages.
- On this Mac, scratch XDG folders: main's `create --memory 0` first; then each bad value for
  `ubuntu-24.04`, `macos-27` and `windows-11`, timed, `list` read; a create whose VM process is
  killed while cloud-init runs; a normal `create ubuntu-24.04`, a shot read.

## Result

On this Mac (10 cores, 32 GiB), scratch XDG folders beside the person's VMs:

- main's `create ubuntu-24.04 --memory 0`: VZ's "“memorySize” is less than
  “minimumAllowedMemorySize”" from the first start, and `list` showing the VM `new`, 0G, its 1.9 GB.
- This branch, each refused in 0.01 to 0.4 s, `list` and the data, config and state folders with
  nothing new: `ubuntu-24.04` with `--memory 0` ("needs 1 GiB at least"), `--memory 33` ("32 GiB at
  most on this Mac"), `--cpus 0`, `--cpus 64` ("10 at most on this Mac"); `macos-27` with
  `--memory 2` ("needs 4 GiB at least"), `--cpus 1` ("needs 2 at least"),
  `--memory 33`, `--cpus 11`; `windows-11` with `--cpus 64`, `--memory 0`, `--memory 40`.
- A create whose VM process was killed while cloud-init ran: "kt stopped; see …/log", then "kt
  removed", exit 1, nothing left.
- A normal `create ubuntu-24.04`: up in 53 s, Xfce's desktop in the shot.
- After an independent review (Codex was out of its usage): `macos-27` with `--memory 0` and
  `--cpus 0` refused before the IPSW is looked at ("needs 1 GiB at least", "needs 1 at least"),
  `--memory 2` after it as before; the killed create removed again ("ssh failed", "kt removed").
