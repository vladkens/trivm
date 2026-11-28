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
  the VM not set up), marked `WouldBlock`; any other error, such as the file's write, comes back at
  once with the path. A file named other than `.png` (any case) is refused: a shot is a PNG, and
  trivm converts to no other format.
- `cp`: refused unless a side is `<vm>:<path>`, by the rule `cp` itself reads a side with. A host
  file that isn't there fails before scp, "<path>: No such file or directory", exit 1, as scp
  fails for a VM's.
- `click --name` refuses an empty or blank name, which every element's name holds.
- `create` looks the system up before it signs the binary; `stop`'s usage has `[--force]`; a bad
  VM name's message says what a name is (letters, digits, '-', '_' and '.', not first '-' or '.').

## Tasks

- [ ] 1. The eight messages; unit tests for the arguments (`args.rs`), the `cp` side and the name.
- [ ] 2. The proof on the CLI, main's build first, a running `ubuntu-24.04`.

## Checks

- `make check`, `make test`.
- On this Mac, a scratch `ubuntu-24.04`: each command with main's build, then this branch's, its
  output and exit code read; the VM started by this branch's build for `shot`'s write error.
