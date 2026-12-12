# vibe-sheet

A small, fast CSV spreadsheet editor with vim keybindings, built with Rust and egui.

> **Heads up:** this was vibe-coded with Claude. I wrote basically none of it myself.
> It's for my own use (tracking music ratings). Use it if you like, but expect no
> support, stability or polish beyond what I personally need.

## Features

- Opens a CSV/TSV file, or a folder of them as tabs in one workbook
- Vim-style normal / insert / visual modes, `/` search, Space as the leader key
- Autosave
- Per-column colours, validation and dropdowns from a `vibe-sheet.toml` next to the sheets
- Sorting by column; a column's `one_of` list sets its sort order
- Clickable links (`gx` or Ctrl+click)

## Running

```sh
nix run github:kay-mw/vibe-sheet -- path/to/sheet.csv
```

## Rules file

`vibe-sheet.toml` sits in the same folder as the sheets. Its sections are named
after the sheet's file name (without `.csv`) and a column header:

```toml
[albums.Rating]
colour = "scale"
validate = { min = 0, max = 10 }

[albums.Priority]
validate = { one_of = ["Low", "Medium", "High"] }
```

## Licence

Bundled fonts: IBM Plex Sans and JetBrains Mono, both under the SIL Open Font
Licence (see `assets/fonts/`).
