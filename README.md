# niri-screen

Standalone terminal-first display manager for the [Niri](https://github.com/YaLTeR/niri) Wayland compositor.

It can:

- inspect connected outputs
- apply runtime (live) changes
- write persistent Niri configuration and reload it
- do both, in that order
- open an interactive TUI

The TUI and CLI are frontends over the same Core. Neither talks to `niri` or config files directly.

![nscr TUI: outputs, layout canvas, and settings](assets/clean.png)

Pending changes are marked `~`, overlaps `!`, with the old → new values in the
settings pane and a dashed ghost of the current rectangle on the canvas:

![nscr TUI with pending refresh and scale changes](assets/pending.png)

Mirror mode (`c`) picks a target to stack onto the source:

![nscr TUI in mirror mode](assets/mirror.png)

## Installation

```bash
cargo install niri-screen
```

This installs the `nscr` binary to `~/.cargo/bin` (make sure it is in your `PATH`), then run `nscr` to open the TUI.

## Commands

```text
nscr              # open the TUI
nscr tui          # same
nscr list
nscr get <OUTPUT>
nscr set <OUTPUT> ... --apply live|save|both
nscr mirror <SOURCE> <TARGET> --apply live|save|both
nscr enable <OUTPUT> --apply live|save|both
nscr disable <OUTPUT> --apply live|save|both
nscr refresh

# Global TUI flags (also accepted after the subcommand)
nscr --color always --palette ansi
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
nscr list
nscr list --json
nscr get eDP-1
nscr get eDP-1 --json

nscr set eDP-1 --scale 1.25 --apply live
nscr set eDP-1 --position 0 0 --apply save
nscr set eDP-1 \
    --mode 2560x1440@143.981 \
    --scale 1.25 \
    --transform normal \
    --apply both

nscr disable HDMI-A-1 --apply live
nscr mirror eDP-1 HDMI-A-1 --apply live
nscr enable HDMI-A-1 --apply both
nscr refresh
```

`--mode` accepts `WIDTHxHEIGHT` or `WIDTHxHEIGHT@REFRESH` (for example `1920x1080` or `2560x1440@143.981`). `--transform` accepts `normal`, `90`, `180`, `270`, `flipped`, `flipped-90`, `flipped-180`, and `flipped-270`.

## TUI

With no subcommand (or with `tui`), the interactive manager opens. Keyboard and mouse both work. See in-app help (`?`) for bindings.

### Color and palette

Two global flags control TUI color; both have environment equivalents.

| Flag | Env | Values | Default |
|------|-----|--------|---------|
| `--color` | `NDM_COLOR` | `always`, `auto`, `never` | `auto` |
| `--palette` | `NDM_PALETTE` | `rgb`, `ansi` | `rgb` |

Color resolution, highest first: `--color` flag, then `NDM_COLOR`, then the
`NO_COLOR` veto (any non-empty value; `NO_COLOR=""` does not disable), then
`TERM=dumb`, then whether stdout is a TTY. Forcing `always` also removes
`NO_COLOR` from the process environment so the terminal backend honors it.

The default palette is the fixed truecolor (`rgb`) palette: exact colors on
every terminal, independent of terminal theme. When `COLORTERM` is not
`truecolor`/`24bit`, it falls back to the ANSI-16 (`ansi`) palette, whose
rendering depends on the terminal theme. `--palette ansi` (or
`NDM_PALETTE=ansi`) opts into ANSI-16 explicitly. Color-off rules always win
over the palette choice.
