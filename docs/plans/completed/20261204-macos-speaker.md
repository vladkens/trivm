Done: 2026-12-04

# The guest's sound apart from the microphone on macOS

A meeting recorder takes two tracks, the microphone and the system's sound, and a test of one in a VM needs both: the other side, played in the guest, reaches the system's sound but not the microphone. On macOS BlackHole was the guest's only device, its default output too, so whatever the guest played went into the microphone; and an app records the system's sound with a Core Audio process tap, which macOS allows only with the System Audio Recording grant, which `os grant` didn't have. Done when, in a clone of `macos-27`, a file played in the guest reaches a process tap of an app `os grant` allowed and not the microphone, `mic`'s file reaches the microphone, and nothing plays on the Mac.

## Decisions

- A virtio sound device with one output stream and no sink (`VZVirtioSoundDeviceOutputStreamConfiguration`, `sink` left nil): the guest sees "Apple Virtual Sound Device", a built-in device, which macOS makes its default output over BlackHole, also when `mic` puts BlackHole in after it; it plays in real time and nothing of it reaches the Mac. The microphone plan's "its output would play the guest's sounds on the Mac" holds only with a sink. No input stream, as VZ's only source is the Mac's microphone. On every macOS VM, which gets it at its next start.
- `mic` plays into BlackHole by its UID, the default output being the speaker now: AVAudioPlayer's `currentDevice` through Fiddle in macOS's own Ruby 2.6. `afplay` takes no device; osascript's ObjC bridge plays into it, but macOS takes it for `sshd-keygen-wrapper` recording, BlackHole having an input, asks on the guest's screen for the microphone and holds coreaudiod until someone answers; a compiled helper needs a toolchain in the guest. Listed with the hacks in `agents.md`.
- `os grant`'s `audio`: TCC's `kTCCServiceAudioCapture`, System Audio Recording Only, in the user's database as the microphone is; in the default list, as every service.
- No `speaker` command: VZ's only sink is the Mac's speakers, so the guest's sound reaches the host only through the guest (a tap there, a file `cp`'d out).
- No echo of the speaker in the microphone, as a laptop's would hear: it takes a mix in the guest (an aggregate device, a second BlackHole), left until a test needs it.

## Tasks

- [x] 1. The speaker in `vz.rs`.
- [x] 2. `mic` into BlackHole by its UID.
- [x] 3. `os grant`'s `audio`.
- [x] 4. The proof in a clone of `macos-27`.

## Checks

- `make check`, `make test`; `mic`'s macOS player linted by `sh -n`.
- In a clone of `macos-27`: the devices and the defaults listed by a small Core Audio tool in the guest; recordings of the default input, of a process tap of every process and of a tap of the default output, by that tool started on the desktop with `os grant`'s microphone and audio, while `mic` played one 6-second speech file and then the guest played another with `afplay`; each second of the recordings matched with the two files on the host.

## Result

- BlackHole removed from the clone: after `start`, the speaker was the default output and system output; `mic` put BlackHole in, the default input, and the speaker stayed the default output.
- 18-second recordings: the microphone held `mic`'s file (a match of 0.99 in each second) and was silent, every sample 0, while the guest played the other file; the tap of the default output held the guest's file (1.000) and nothing of `mic`'s; the tap of every process held both, `mic`'s player being one of the guest's processes too.
- `mic` with the 6-second file returned in 7 seconds, with no prompt in the guest; no output device of the Mac's ran while the guest played.

Not proven on macOS 15 and 26, which get the speaker and the player too, as this Mac has no VM or IPSW of theirs: that the speaker wins over an installed BlackHole as the default output, that AVAudioPlayer's `isPlaying` ends with no run loop, and that no prompt comes.

Left: a grant written with no code requirement is pinned by macOS 27's tccd to the first binary that uses it, so a rebuilt app with an ad hoc signature is asked again until `os grant` runs again.
