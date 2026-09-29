# Niri Display Manager

Standalone terminal-first display manager for the [Niri](https://github.com/YaLTeR/niri) Wayland compositor.

It can:

- inspect connected outputs
- apply runtime (live) changes
- write persistent Niri configuration and reload it
- do both, in that order
- open an interactive TUI

The TUI and CLI are frontends over the same Core. Neither talks to `niri` or config files directly.

## Commands

```text
niri-display-manager              # open the TUI
niri-display-manager tui          # same
niri-display-manager list
niri-display-manager get <OUTPUT>
niri-display-manager set <OUTPUT> ... --apply live|save|both
niri-display-manager enable <OUTPUT> --apply live|save|both
niri-display-manager disable <OUTPUT> --apply live|save|both
niri-display-manager refresh
```

Mutating commands require `--apply` so live vs save is never implicit.

### Apply modes

| Mode | Meaning |
|------|---------|
| `live` | Change the running Niri session only. Does not write config files. |
| `save` | Write the Niri config and reload it. Does not send live output commands. |
| `both` | Apply live first, then write the config and reload. |

If live succeeds but saving fails, the CLI reports that runtime changed and the file was not saved. If the file is written but reload fails, that distinction is reported too.

Exit status is `0` on success and non-zero on failure.

## Examples

```bash
niri-display-manager list
niri-display-manager list --json
niri-display-manager get eDP-1
niri-display-manager get eDP-1 --json

niri-display-manager set eDP-1 --scale 1.25 --apply live
niri-display-manager set eDP-1 --position 0 0 --apply save
niri-display-manager set eDP-1 \
    --mode 2560x1440@143.981 \
    --scale 1.25 \
    --transform normal \
    --apply both

niri-display-manager disable HDMI-A-1 --apply live
niri-display-manager enable HDMI-A-1 --apply both
niri-display-manager refresh
```

`--mode` accepts `WIDTHxHEIGHT` or `WIDTHxHEIGHT@REFRESH` (for example `1920x1080` or `2560x1440@143.981`). `--transform` accepts `normal`, `90`, `180`, `270`, `flipped`, `flipped-90`, `flipped-180`, and `flipped-270`.

## TUI

With no subcommand (or with `tui`), the interactive manager opens. Keyboard and mouse both work. See in-app help (`?`) for bindings.
