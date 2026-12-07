# Plugins: worksheet functions from a helper process

> **Last reviewed:** 2026-12-07 · **Last updated:** 2026-12-07 · **Change:** major (created) · **Target:** Microsoft Excel (Microsoft 365)

A plugin adds worksheet functions to GridCraft. It is a program you declare in a manifest:
GridCraft starts it, asks which functions it serves, and from then on a formula such as
`=DEMO_DF(B2, 2)` is one line of JSON to the plugin and one line back.

The plugin is a separate process, so it can be written in any language, link any library, and
keep its own state between calls. A fault in it cannot take the spreadsheet down: a call that
outlives its time limit, or a plugin that crashes, shows `#N/A` and the plugin is started
again. Excel's equivalent is an XLL or automation add-in loaded into Excel's own process;
GridCraft does not load foreign code (`unsafe` is forbidden in this repository).

Plugins work in the desktop app, `gridcraft-cli` (`eval`, `run`, `cat`, `convert`, `check`,
`functions`) and the headless MCP server. The web app has no processes, so it has no plugins:
their functions are `#NAME?` there.

## Try it

The reference plugin ships inside the CLI. Save this as `demo.toml`:

```toml
name = "demo"
command = "gridcraft-cli"
args = ["plugin-demo"]
protocol = 1
```

```sh
gridcraft-cli functions --search DEMO_ --plugin demo.toml
gridcraft-cli eval '=DEMO_DF(DEMO_CURVE("mxn", 0.07), 2)' --plugin demo.toml   # 0.8693582353988059
gridcraft-cli eval '=DEMO_GRID(2, 3)' --plugin demo.toml                        # a 2×3 dynamic array
```

Its source, `crates/plugin/src/demo.rs`, is the whole protocol in one file.

## The manifest

| Key | | |
|---|---|---|
| `name` | required | Shown as the origin of the plugin's functions (1 to 64 characters). |
| `command` | required | The program to start. A bare name is looked up on `PATH`; a relative path is relative to the manifest's folder. |
| `args` | optional | Arguments for the program. |
| `protocol` | required | Must be `1`. |
| `timeout_ms` | optional | Time limit of one call in milliseconds: 1 to 600000, default 30000. |

Any other key is an error. Manifests are read from two places only:

- every `*.toml` file in the `plugins` folder of GridCraft's settings folder
  (`~/.config/gridcraft/plugins` on Linux and BSD, `~/Library/Application Support/GridCraft/plugins`
  on macOS, `%APPDATA%\GridCraft\plugins` on Windows), at most 32; skipped when
  `GRIDCRAFT_NO_PREFS` is set;
- `--plugin FILE.toml` on the command line of `gridcraft` or `gridcraft-cli` (repeatable).

A plugin that fails to load is reported (standard error for the CLI, the log file for the app)
and skipped; the program starts without it.

### A workbook can never start a program

Opening a file must not run code. Nothing in a workbook can declare a plugin or name a command:
the plugin host does not read workbooks at all. `cargo xtask layers` enforces this: the `plugin`
crate sits beside `model` in the layering and may depend only on `core` and `functions`. A
workbook whose formulas call a plugin's functions shows `#NAME?` until the user installs that
plugin themselves.

## Functions

- A name is letters, digits, `_` and `.`, starts with a letter, and is at most 64 characters;
  it is matched without regard to case. Use a prefix of your own (`DEMO_`, `QL_`).
- A built-in always wins: a plugin function with the name of a built-in is not registered (the
  refusal is logged).
- `_xludf.NAME(...)`, which LibreOffice and Excel write for add-in and user-defined calls,
  resolves to the plugin function `NAME`, and never to a built-in.
- Arguments arrive as they are: a range is a matrix, not one call per cell. The number of
  arguments is checked against the declared ones before the plugin is called.
- An answer that is a matrix is a dynamic array and spills.
- Plugin functions are listed by `gridcraft-cli functions`, the function wizard and formula
  autocomplete, under the category Add-in, with their plugin.

## Objects and handles

A plugin's state lives in its process, which is what makes the object-handle pattern of
financial add-ins possible: build an object in one cell, use it from others.

```
B1: =DEMO_CURVE("mxn", A1)     →  mxn#1988abe9
C1: =DEMO_DF(B1, 2)            →  0.8521437889662113
```

`DEMO_CURVE` builds a curve, keeps it in the plugin and returns a handle, plain text. `DEMO_DF`
takes the *cell* that holds the handle, which is what makes `C1` depend on `B1` and so
recalculate after it. The contract the reference plugin follows, and that we recommend:

1. **The handle is `name#hash`**, where the hash covers every input of the constructor. The
   same inputs give the same text; new inputs give a new text, so every cell that takes the
   handle sees a change.
2. **A consumer checks the hash** against the object currently under that name. A mismatch is a
   stale handle: answer `#N/A` rather than use another object in silence.
3. **Constructors are declared `"constructor": true`**, which makes them volatile: like `RAND`,
   they are evaluated again on every recalculation, in particular when a saved workbook is
   opened or the plugin has been restarted, when the plugin holds no objects yet.
4. **Constructors are memoized** by that hash, so re-evaluating one with unchanged inputs
   builds nothing.

The cells that depend on a volatile cell are evaluated on every recalculation too, so each
consumer of a handle is one call to the plugin per pass. That is tens of microseconds a call for
a memoized answer; a plugin whose consumers are expensive should cache their results by handle
and arguments.

Objects are per plugin process, not per workbook: two open workbooks that build different
objects under one name rebuild them on each other's recalculation. Name objects distinctly.

## Protocol 1

UTF-8, one JSON object per line in each direction, strictly request then answer. GridCraft
writes to the plugin's standard input and reads its standard output; standard error is passed
through.

```
→ {"op":"hello","protocol":1,"ns":"gridcraft"}
← {"ok":{"server":"my-plugin","version":"0.1.0","protocol":1}}

→ {"op":"describe"}
← {"ok":{"functions":[
     {"name":"DEMO_CURVE","summary":"Builds a flat discount curve and returns its handle.",
      "constructor":true,"args":[{"name":"name"},{"name":"rate"}]},
     {"name":"DEMO_EXIT","args":[{"name":"answer_first","optional":true}]}]}}

→ {"op":"call","id":7,"fn":"DEMO_DF","args":["mxn#1988abe9",2]}
← {"id":7,"ok":0.8521437889662113}
← {"id":7,"err":{"code":"NA","msg":"stale handle"}}        (instead, on failure)
```

- **`hello`**: the plugin answers with the protocol it speaks. Anything but `1` and it is not
  loaded.
- **`describe`**: each function has a `name`, and optionally a `summary`, `args` (each with a
  `name` and `"optional": true` for trailing optional ones), and `"constructor": true` or
  `"volatile": true`.
- **`call`**: the answer repeats the `id` and has either `ok` (a value) or `err`. `code` is one
  of `VALUE`, `NUM`, `NA`, `NAME`, `DIV0`, `REF`, `NULL`, `CALC`, `SPILL`, `GETTING_DATA` and
  becomes that error in the cell; `msg` goes to the log at debug level.
- **Values**: `null` (empty cell), a number, a string, `true`/`false`, an error `{"e":"NA"}`,
  or a matrix: a list of rows, each a list of cells, all rows the same length. A 1×1 matrix is
  a scalar. Numbers round-trip exactly (shortest representation that reads back to the same
  double); NaN and infinities are sent as `{"e":"NUM"}`.
- A plugin exits when its standard input ends. It may also be killed at any time.

The reference plugin also answers `free` (drop every object) and `bye` (exit), which
GridCraft does not send today.

### What GridCraft does when a plugin misbehaves

| The plugin… | The cell | Then |
|---|---|---|
| answers `err` | that error | nothing: it is a normal answer |
| is found dead (it exited between calls) | the answer, if the restart works | restarted and asked once more |
| dies during the call, twice | `#N/A` | rests |
| gives no answer within `timeout_ms` | `#N/A` | killed, rests |
| answers something that isn't JSON, or for another `id` | `#N/A` | killed, rests |
| answers a ragged or oversized matrix, or text over 32,767 characters | `#VALUE!` | nothing |

While a plugin rests (5 seconds) its functions are `#N/A` at once, so a recalculation of
thousands of cells waits for one time limit, not thousands. A failure is logged once, as a
warning. Calls are made one at a time: a slow call blocks the recalculation, and the interface
with it, until it answers or times out.

## For contributors

- `crates/functions/src/external.rs`: the run-time registry (`register_external`,
  `ExternalCaller`). `functions` stays pure: it stores declarations and forwards calls.
- `crates/plugin`: the manifest, the process host and the JSON codec; empty on `wasm32`.
- Tests: `crates/plugin/tests/host.rs` (time limit, restart, protocol errors),
  `apps/gridcraft-cli/tests/it/plugin.rs` (formulas, spill, save and reopen).
- To look at a workbook that uses a plugin: `cargo run -p gridcraft-ui-egui --example snapshot --
  --in book.xlsx --plugin demo.toml out.png`.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-07 | major | Created with the plugin host: manifest, protocol 1, handles, failure handling |
