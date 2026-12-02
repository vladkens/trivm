Done: 2026-12-02

# A short help

`trivm help` printed 90 lines, up to 97 columns: every command with its flags and paragraphs of detail, the guest's user, the files. The owner (2026-12-02): too much; make it short, as lodka's was made. Unlike lodka's, the details are what coding agents work from (ui's output, key's --down/--up, --screen, desktop, exec on Windows, os grant's services), and the readme is kept short, so they stay, a command away. Done when `trivm help` is the commands, a line each, the systems and the link, fitting 80 columns, and `trivm help <command>` prints that command's usage and its details.

## Decisions

- The top help: `trivm <version>: <what it is>` (the version `--version` prints), the usage, the commands under three of the old headings (VMs; Commands and files, through SSH; The desktop, the old "The screen, from the host" renamed as `mic` and `ui` joined it), the systems on two lines, `Details: trivm help <command>` and the readme's link. The headings separate the groups, with no blank lines between them; `os grant` and `os sip` share a line. 32 lines, the widest 79.
- The first line drops "on Apple silicon" to fit 80 columns with the version: trivm runs nowhere else. The systems are separated by spaces, not commas: with commas they don't fit two lines of 80.
- Each command's help is its usage, then the old text, reworded only to read on its own: a capital and a full stop, the intro of its old group folded in (the clones' APFS note in `clone` and `run`, "macOS only so far" in `os grant` and `os sip`, the microphone's in `mic`, agent-desktop's in `ui`, which `click --name` points to, "from the host" in the screen's, "through SSH" in `exec`, `ssh`, `cp`), wrapped to 80 columns. `help os` prints both of `os`'s.
- The guest's user and password go to `exec`'s and `ssh`'s help, where they are needed; the XDG files to `create`'s, which makes them and saves its flags in the `.conf` read at each start. `delete`'s says which it removes and that the downloads stay.
- `trivm help <command>`, `trivm <command> --help` and `-h` anywhere among its flags print the command's help, as `start <vm> --help` printed trivm's. `exec`, `run` and `type` take dashes as their text, so only a first argument asks: `exec --help` is help, `exec <vm> ls --help` runs it, `type <vm> --help` types it. A help flag on a command with no help (`version`, the hidden ones) prints trivm's, as before. `help foo` is an error: "unknown command foo; see trivm help".
- Errors: a bare `os` points at `trivm help os`; the usage errors and "unknown command …; see trivm help" stay.
- No colors: trivm's help had none, so a terminal and a pipe print the same.
- `agents.md` points at `trivm help <command>`; the readme's line on the help comes with the release PR, which rewrites the readme.

## Tasks

- [x] 1. The top help and each command's in `args.rs`, `help <command>` and `<command> --help` parsed; unit tests: the forms, an unknown command, every command's help listed, each line of all of them within 80 columns, the systems in `create`'s help too.
- [x] 2. `agents.md` points at `trivm help <command>`.

## Checks

- `make check`, `make test`.
- `make build`; `trivm help`, `--help`, `-h` and a bare `trivm`, in a terminal (`script`) and in a pipe: the same, 32 lines, the widest 79. `trivm help ui` and `trivm ui --help` the same; `trivm help os` both; each command's help 3 to 18 lines, the widest 80; `help foo`, `help os what`, a bare `os`: their errors, exit 1.

## Result

`trivm help`, `trivm --help`, `-h` and a bare `trivm` print the version line, the usage, the 20 commands in three groups, the systems, the details' pointer and the readme's link: 32 lines, the widest 79, where they were 90. `trivm help <command>` and `trivm <command> --help` print the command's usage and the old details: `create` 18 lines with the systems, `--screen` and the files, `exec` 15 with `desktop` and the user, `ui` 13 with its output's format.
