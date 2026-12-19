# ADR 0003: Opt-in diagnostics telemetry with anonymous crash reports

Status: Accepted. The owner decided to send anonymous crash reports only after explicit opt-in, with
the checkbox in onboarding unchecked by default, to the project's own server, covered by a privacy
policy.

## Context

Heffy currently promises that nothing is sent to the project. `src/heffy/telemetry.py` is a local JSONL
log of timings and events under `runs/`, and its module docstring says that nothing ever leaves the
machine. It does say that typed text is stored there, so the local files are private. `SECURITY.md`
has the line "No remote telemetry" and explains that timing logs are local files and that data goes
only to the providers the user configures. `README.md` says "No telemetry" and that Heffy sends
nothing to the team. `CONTRIBUTING.md` rule 4 says there is no remote telemetry or analytics, ever,
and that only local JSONL is allowed.

The Windows app keeps local logs in `%LOCALAPPDATA%\Heffy\logs\app.log` through
`clients/windows-app/src/controller/applog.rs`, which records errors by code and length rather than
their text, and `brain.log` holds the brain's output with keys redacted. History, planner memory and
settings stay local as described in `SECURITY.md`. This is strong for privacy, but the team learns
about install, update and task failures mostly when a user reports them. Issue #16 asks whether Heffy
should add optional opt-in diagnostics, and the owner has now decided to add anonymous crash reports
that are sent only after an explicit opt-in. The issue is tracked as issue #16 at
https://github.com/arcticloud/heffy/issues/16.

## Options

### Option 1: Keep local-only logging and send nothing remote

The status quo keeps the current promise and documentation unchanged. Local JSONL logs, `app.log` and
`brain.log` remain on the PC, and a user can export or copy diagnostics by hand when reporting a
problem.

- **What it costs.** Almost no new code, no server, no privacy policy or consent screen, and no new
  network host or secret. Support depends on users finding and sending logs themselves.
- **What it protects against.** It gives the strongest privacy position because there is no remote
  request at all and no telemetry setting to misunderstand. A bug in a telemetry client cannot leak
  anything because there is no telemetry client.
- **What the user sees (Rule zero).** No question, no click, no wait and no change at all. The downside
  is that a user with a failure must do manual work to report it.
- **What changes in code and CI.** No production code changes. Documentation stays as it is. CI only
  needs the existing leak tests that keep local logs private. The team still cannot measure how often
  installs or updates fail across users.

### Option 2: Opt-in anonymous crash reports to the project's own server (chosen)

Onboarding gets one checkbox that is unchecked by default, and Settings gets the same switch later.
Only when the user ticks it does Heffy send a small allowlisted payload to the project's own HTTPS
endpoint. The payload contains app version, Windows build and architecture, an error code, the
install or update stage, and anonymized timing or counts. It never contains screen content, voice,
clipboard text, typed text, window titles, API keys or file paths beyond coarse stage names. Events
wait in a bounded offline queue, opt-out stops sending and clears the queue, and with the checkbox off
there are zero network requests. A privacy policy describes exactly what is sent, why and for how
long it is kept.

- **What it costs.** The project must run a small own server or static collector, keep its HTTPS
  endpoint and certificate, store and delete received reports, publish a privacy policy, and maintain
  the allowlisted schema and tests. The code needs an onboarding checkbox, a Settings switch, a
  bounded queue, retry logic, an allowlisted host in `src/heffy/net.py` and
  `src/heffy/safety/egress.py`, and an opt-out path that clears queued data. Documentation updates are
  needed in `README.md`, `SECURITY.md`, `CONTRIBUTING.md`, the privacy policy and the PR template.
- **What it protects against.** It gives the team real visibility into crash and failure rates, update
  stages and Windows versions while keeping the default install fully private. Because the server is
  the project's own and the schema is an allowlist, it avoids a third-party SDK and limits accidental
  data collection. The privacy test can assert that no secret, screen, voice, clipboard or typed text
  field exists in the payload.
- **What the user sees (Rule zero).** The onboarding checkbox is unchecked by default, so a normal user
  can finish setup without clicking it and without any extra wait or question beyond the step that
  already exists. With it unchecked, nothing changes and no network request is made. A user who opts
  in sees plain language about what is sent, and can turn it off in Settings at any time even offline.
- **What changes in code and CI.** New diagnostics client code builds only allowlisted events, stores
  them in a bounded local queue, sends them over HTTPS to the single allowed host, and deletes the
  queue when the user opts out. The onboarding UI in `clients/windows-app/ui/app.js` and the settings
  model in `clients/windows-app/src/contracts.rs` gain the opt-in field with default false, and the
  protected settings copy in `clients/windows-app/src/seal.rs` may carry the choice so an external
  edit cannot turn it on. `SECURITY.md`, `README.md` and `CONTRIBUTING.md` rule 4 are updated to say
  the default is still no remote data and telemetry is opt-in only. Tests use a fake HTTPS or HTTP
  server on 127.0.0.1, prove zero requests when off, prove persistence of opt-in and opt-out offline,
  check queue behaviour and assert the payload contains no secret, screen, voice, clipboard or typed
  text fields.

### Option 3: Opt-out telemetry on by default with a managed third-party crash service

Heffy sends anonymous crash reports by default and the user can turn them off in Settings, and the
reports go to a hosted crash or analytics service with a dashboard and grouping.

- **What it costs.** A vendor account and subscription or free tier, a third-party host and SDK or API,
  a data processing agreement, and a privacy policy that names the vendor. The app must send or store
  an installation id for grouping, and the default install makes a network request even when the user
  never opts in. Migration must handle existing settings and the previous "No telemetry" promise.
- **What it protects against.** It gives the broadest failure coverage because almost every install
  reports crashes without user action, and a hosted dashboard groups crashes, shows trends and sends
  alerts with less server work for the team. It protects against silent failures best, at the cost of
  sending data by default to a third party and changing the current privacy promise.
- **What the user sees (Rule zero).** No question and no click, because telemetry is already on, but a
  privacy-conscious user must find Settings and switch it off. The onboarding copy and Settings need
  clear opt-out wording, and the first report can go out without any action from the user.
- **What changes in code and CI.** The app gains the vendor SDK or API, an installation identifier, a
  default-on setting that is migrated carefully for existing installs, retry and queue logic, and a
  new allowed host. The protected safety copy must prevent an external edit from turning telemetry off
  or on unexpectedly. Documentation and the privacy policy change more broadly, and tests need to prove
  that opting out stops requests and clears queued data. CI may add vendor SDK compatibility and
  dependency pinning checks.

## Recommendation

Accept Option 2, the owner's decision: anonymous crash reports are sent only after an explicit opt-in,
with the onboarding checkbox unchecked by default, to the project's own server, and a privacy policy
explains the data. It gives the team useful failure and update visibility without changing the default
no-network behaviour, it keeps the payload under an allowlist the project controls, and it does not add
a third-party crash SDK or send data before consent. Option 1 is the fallback if the team does not want
to run even a small collector, and Option 3 gives the most data but breaks the current default privacy
promise and adds a vendor.
