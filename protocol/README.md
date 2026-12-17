# Freefall protocol

`freefall-protocol.v1.json` is the client-brain wire contract as JSON Schema
(draft 2020-12). One WebSocket per session at `ws://127.0.0.1:8765/v1/session`.
Each text frame is one JSON envelope `{type, id, session, ts, data}` and
validates against the schema; binary frames carry media with a 13-byte header
(`x-media`).

`keys.v1.json` is the key-name table (generated from `src/freefall/act/keys.py`). The brain resolves
every alias the model may write once and sends each key in `press`, `hold` and `release` lines by its
wire name: the canonical name, except `backspace` for the Backspace key (canonical `delete`) and `=`
for `+`, so no line from the brain says `delete`. Clients accept the same aliases;
`tests/test_key_names.py` and `clients/windows/src/keys.rs` both walk the table.

## What the file holds

- `$defs/Envelope`: the envelope, the list of event types, and which `data`
  schema each type uses. Brain frames always carry `id`, `session` and `ts`.
- One `$defs` entry per payload, with `x-events` (the event names that use it),
  `x-direction` (`client-to-brain` or `brain-to-client`), `x-swift` (the
  Swift type) and `examples`.
- `x-media`, `x-modes` (`dry-run` is the default), `x-capabilities`,
  `x-client-errors` and `x-observed-via`: the enumerations clients share.
- `x-open`: `open "..."` (apps, folders, web links, mail drafts): what each mode does,
  `observed`, the errors, and how the Windows client resolves names. Clients other
  than the macOS app advertise the `open` capability when they can open; the brain
  plans open lines only for them.
- `x-draw`: drawing on screen (shapes, ink, the answer card): the lines, options,
  limits and user controls. The macOS client implements it; Windows and Linux
  are marked TODO there and do not send the `draw` capability yet.

Unknown fields are rejected (`additionalProperties: false`), so a field added
on one side and not here fails the tests.

## Who checks it

| Implementation | Test |
|---|---|
| Python brain | `tests/test_protocol_spec.py`: the events the brain receives and emits match the spec, emitted keyword fields are known, every frame of a fake dry-run session validates, the media header and modes match |
| Swift client | `tests/test_protocol_spec.py` reads `Protocol.swift` (events, fields, JSON types, what may be null); `ProtocolSpecTests.swift` decodes every example into the Swift types |
| Rust clients | `clients/core/tests/spec.rs`: events, media header, modes, client payload keys, brain examples parse |
| Rust brain | `clients/protocol/tests/spec.rs`: every client example decodes for each of its events, every payload accepts all of its schema's properties and rejects unknown ones |

`make test-protocol` runs all four.

## Changing the protocol

1. Edit the schema first, with an example for any new payload.
2. Update the brain, the Swift client and `clients/protocol/src/` (`lib.rs`
   for the clients, `brain.rs` for what the brain receives).
3. `make test-protocol`. A new optional field keeps v1; removing or renaming a
   field, or changing what a field means, needs v2 at a new path.

## Rules every client keeps

- Dry-run is the default mode: plan every event, post nothing.
- Guide mode never acts: the client itself refuses every input-posting line
  (click, press, type, element lines) in a guide session, whatever the brain sends.
- `session.create.platform` (`macos`, `windows`, `linux`; absent: the brain
  assumes its own OS) tells the brain which keyboard to plan for: ctrl
  shortcuts on Windows and Linux, where `cmd` is the Windows or Super key.
- Full-screen capture is the default; Private mode binds to one app instance
  (pid plus start time) and fails closed (no window, no frame; a foreign frame
  or a reused pid stops capture for good).
- `client.state.ax_focus` (the focused element: role, name, dialog text, never a
  value; a password field by its name only) comes from the bound target only, or
  from the app in front without one. `after_cmd` names the last command run.
  The Windows client adds `program`, the file name of the focused element's
  program (`WindowsTerminal.exe`, never a path): the brain asks before Return,
  Control+M or Control+J into a terminal. It only ever adds a confirmation, and
  it is optional, so older clients and the macOS and Linux ones need not send it.
- `ax.query` with `at` (capability `ax.at`, the Windows client): before a pixel
  click, double click, drag, mouse press or release goes out in a session
  without an element table (or on no entry of its table), the brain asks the client to name the control
  under the point (`ax.result.at`: role, name, dialog text, program; never a
  value, never Freefall's own windows, never another app than the target). The
  safety gate asks before a click on Send, Pay, Delete or OK in such a dialog;
  when nothing names the control and the checker does not see the screenshot,
  it asks too ("the target under the pointer is unknown"). Only a control role
  (button, link, tab, menuitem, checkbox, radio, combobox, field, securefield,
  slider, row, cell) with its own non-empty name names it: a pane (`group`), a
  window, a page (`document`), bare text or an image, another role, an empty
  name, or a name the client took from an ancestor (`named_by: "ancestor"`)
  leaves the target unknown. The Windows client reports the text or icon
  inside a button, link or menu item as that control. It only ever adds a
  confirmation; a client without the capability is never sent such a query.
- Accessibility reads only the bound target. Secure text fields and everything
  under them are never read or listed. Another app's name never goes to the
  brain (`client.state.frontmost_app` is the target's name or null).
- Esc twice stops everything (`computer.input.nack` with scope `escape`). A client
  that draws clears its drawings on one Esc and says so (`draw.event` cleared).
- Drawings never post input and are never drawn over a password field.
- A client without UI denies every `confirm.request`.
- The brain listens on loopback only unless the user opts into a remote brain.

## Saved routines

A client that owns local routines advertises `routines` in `session.create`.
Wait for `session.created.routines == true` before sending `routines.set`.
That message replaces the named plans in this session only. An empty list
clears them. Registration never starts a task or reads another client's files.

In Private mode, the last `task.updated` for a successful, user-started
planner task can include a `routine` candidate. Offer it for review before
saving. A done status alone is insufficient. Each step names a role and
label, or explicitly returns control to the planner. A search step references
a one-based word in the original request. No element numbers, coordinates,
field values or raw typing commands belong in a routine. A single left click
can become a press on the named element under it. For other gestures the
element, when known, is only a hint for the planner.

The user can type or say `run <name>` in the same target app. An explicit Run
button sets `input.text.append.routine_only` to reject a missing routine
instead of treating the stale name as a new request. A unique,
enabled target in the current table goes through normal safety checks,
confirmation and client acknowledgment. An unresolved step passes the
original request and progress to the configured planner. A denial, a stop
or an uncertain acknowledgment ends the run. Guide never acts. Clients
without this capability keep the ordinary task flow.
