Done: 2026-11-29

# Clearer CLI errors

Small errors an end-to-end test found, each saying the wrong thing or nothing: `shot <vm>
/nonexistent-dir/x.png` says "the screen has no frame yet" after 5 s; `shot <vm> out.jpg` writes
PNG under a .jpg name; `trivm cp a b` with no VM on either side runs the host's copy; `cp` of a
missing host file exits 255 with scp's "stat local", of a missing VM file 1; `click --name ''`
looks for an element; `stop`'s usage drops `[--force]`; `create macos-99` signs the binary before
it rejects the name; `clone <vm> 'bad name'` doesn't say what a name may be. Done when each says
what is wrong, on the CLI, a running Linux VM for `shot` and `cp`.

## Decisions

- `shot`: the VM process retries a shot for 5 s only while there is nothing to shoot yet (no frame,
  the VM not set up, no PNG of the frame), marked `WouldBlock`; any other error, such as the file's
  write, comes back at once with the path. A file named other than `.png` (any case) is refused: a
  shot is a PNG, and trivm converts to no other format.
- `cp`: refused unless a side is `<vm>:<path>`, by the rule `cp` itself reads a side with. A host
  file that isn't there fails before scp, "<path>: No such file or directory", exit 1, as scp
  fails for a VM's; one that can't be looked up, with the error ("Permission denied").
- `click --name` refuses an empty or blank name, which every element's name holds.
- `create` looks the system up and checks `--name` before it signs the binary; `stop`'s usage has
  `[--force]`; a bad VM name's message says what a name is (letters, digits, '-', '_' and '.', not
  first '-' or '.'), or, for the SSH key's files' names, that trivm's key has it.

## Tasks

- [x] 1. The eight messages; unit tests for the arguments (`args.rs`), the `cp` side and the name.
- [x] 2. The proof on the CLI, main's build first, a running `ubuntu-24.04`.

## Checks

- `make check`, `make test`.
- On this Mac, a scratch `ubuntu-24.04`: each command with main's build, then this branch's, its
  output and exit code read; the VM started by this branch's build for `shot`'s write error.

## Result

On this Mac, a scratch `ubuntu-24.04`, main's build, then this branch's (exit codes in brackets):

- `shot u24 /nonexistent-dir/x.png`: "the screen has no frame yet" after 8 s (1); now at once
  "/nonexistent-dir/x.png: can't be written: No such file or directory (os error 2)" (1), and
  "Operation not permitted" for `/System/x.png`; a shot to a writable `.png` as before.
- `shot u24 out.jpg`: a PNG named `out.jpg` (0); now "shot: a shot is a PNG; name its file .png"
  (1), no file.
- `cp a b`: the host's copy, silent (0); now "cp: neither side is a VM's; name one as
  <vm>:<path>" (1), no `b`. `cp nope u24:/tmp/`: scp's `stat local "nope"` (255); now "nope: No
  such file or directory" (1), as `cp u24:/tmp/nope .` gives scp's "/tmp/nope: No such file or
  directory" (1). An unreadable host file: scp's `stat local … Permission denied` (255); now
  "…: Permission denied (os error 13)" (1). Copies both ways as before.
- `click u24 --name ''`: agent-desktop put in, then "no element named \"\"" (1); now "--name: an
  empty name" (1) at once, `' '` too.
- `stop`: "usage: trivm stop <vm>"; now "usage: trivm stop <vm> [--force]".
- `create macos-99` with a fresh build: "signed … with the virtualization entitlement", then
  "unknown system"; now only "unknown system", the binary unsigned. `create ubuntu-24.04 --name
  'a b'` now refuses with the clone's message below, the binary still unsigned.
- `clone u24 'bad name'`: "not a VM name: bad name"; now "…; letters, digits, '-', '_' and '.',
  not first '-' or '.'". `clone u24 id_ed25519.lock`: "not a VM name: id_ed25519.lock"; now "…;
  taken by trivm's SSH key".
