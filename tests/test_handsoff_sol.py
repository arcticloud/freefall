"""Sol's review of alt-handsoff (SOL-1 ... SOL-11): the brain side.

No real input: a scripted websocket client answers like the Windows app."""

from __future__ import annotations

import asyncio
import json
from contextlib import asynccontextmanager

import pytest
from test_pointer_target import DOCS, client
from test_instant_controls import Model, found, picks, say
from test_server import send

from brain_host import as_brain_host

FIND = ("ax.query", "ax.at", "ax.find")


@pytest.fixture(autouse=True)
def _windows_brain(monkeypatch):
    as_brain_host(monkeypatch, "windows")


def run(coro):
    asyncio.run(coro)


@asynccontextmanager
async def drive(capabilities=FIND):
    """A Windows client in Drive mode, with the person's consent."""
    async with client(capabilities=capabilities) as (ws, s):
        s.consent = True  # the person's consent, as the app gives it
        await s.call("set_mode", mode="drive")
        yield ws, s


async def play(s, ws, lines, via, *, at=DOCS, approve=True):
    """Run `lines` as one `act`; the client answers every pixel line with
    `observed.via` from `via(line)` and names `at` under any point. Returns
    (lines sent, questions asked)."""
    work = asyncio.create_task(s.call("act", lines=lines))
    sent, asked = [], []
    async with asyncio.timeout(8):
        while not work.done():
            try:
                async with asyncio.timeout(0.1):
                    e = json.loads(await ws.recv())
            except TimeoutError:
                continue
            d = e["data"]
            if e["type"] == "ax.query" and "at" in d:
                await send(ws, "ax.result", query_id=d["query_id"], app=None, elements=[], at=at)
            elif e["type"] == "confirm.request":
                asked.append(d["summary"])
                await send(ws, "confirm.reply", confirm_id=d["confirm_id"], approved=approve)
            elif e["type"] == "computer.commands":
                for c in d["cmds"]:
                    sent.append(c["line"])
                    r = dict(cmd_id=c["cmd_id"], at=1, ok=True, observed={"via": via(c["line"])})
                    await send(ws, "computer.command.results", results=[r])
    await work
    return sent, asked


def ui_automation_click(line):
    return "ax-press" if line.startswith("click") else "hid-events"


def test_a_mouse_press_after_a_click_through_ui_automation_is_never_sent():
    """SOL-1: `click` through UI Automation leaves the person's pointer
    where it was; the planner believes it is on the control it judged. A
    `hold mouse` or `release mouse` with no point of its own would press
    under their cursor, on a control nobody checked."""

    async def go():
        async with drive() as (ws, s):
            sent, _ = await play(s, ws, ["click 4 6", "hold mouse", "release mouse"], ui_automation_click)
            assert sent == ["click 4 6"], sent

    run(go())


def test_a_mouse_press_after_a_real_click_is_sent_as_before():
    async def go():
        async with drive() as (ws, s):
            sent, _ = await play(s, ws, ["click 4 6", "hold mouse", "release mouse"], lambda line: "hid-events")
            assert sent == ["click 4 6", "hold mouse", "release mouse"], sent

    run(go())


def test_a_move_after_a_click_through_ui_automation_lets_a_press_follow():
    async def go():
        async with drive() as (ws, s):
            lines = ["click 4 6", "move 8 8", "hold mouse", "release mouse"]
            sent, _ = await play(s, ws, lines, ui_automation_click)
            assert sent == ["click 4 6", "move 8 8", "hold mouse", "release mouse"], sent

    run(go())


# ---------------------------------------------------------------- SOL-3
def spoken(s, x=60.0, y=20.0):
    """Start the request the way a push-to-talk one does: with the point the
    person's pointer was at."""

    async def start(text):
        s.request_pointer = {"x": x, "y": y}
        await s.start(text, user=True)

    return start


@pytest.mark.parametrize(
    "under, why",
    [
        (None, "an unnamed control (a delete button) sits in the middle of the field"),
        ({"role": "button", "title": "Delete"}, "another control is under the point"),
    ],
    ids=["unnamed", "other"],
)
def test_a_spoken_click_by_name_does_not_inherit_the_pointed_exemption(monkeypatch, under, why):
    """SOL-3: the pointer sent with the voice request only belongs to a click
    on "here". A click on a name lands where the client found the control; if
    what is under that point is not that control, nothing is pressed."""
    Model(monkeypatch)

    async def go():
        async with client(capabilities=FIND) as (ws, s):
            sent, asked, _, errors = await say(
                ws, "click Search", controls=lambda q: {"found": found("Search")}, at=under, start=spoken(s)
            )
            assert sent == [], why
            assert asked == [], asked

    run(go())


def test_a_spoken_click_by_name_on_the_right_control_still_runs_unasked(monkeypatch):
    model = Model(monkeypatch)

    async def go():
        async with client(capabilities=FIND) as (ws, s):
            at = {"role": "button", "title": "Search", "context": "Search the web"}
            sent, asked, _, _ = await say(
                ws, "click Search", controls=lambda q: {"found": found("Search")}, at=at, start=spoken(s)
            )
            assert sent == ["click 55 16"] and asked == [] and model.calls == 0

    run(go())


# ---------------------------------------------------------------- SOL-4
def test_a_numbered_ok_asks_with_the_dialog_text_also_when_the_risk_check_already_asked(monkeypatch):
    """SOL-4: a risk check that scores the line high asks on its own, and
    `check_pointer` then never reads the control. The question about number 2
    still has to say what the dialog says."""
    Model(monkeypatch)
    monkeypatch.setenv("FREEFALL_FAKE_ANSWERS", '{"risk": 4}')

    async def go():
        async with client(decider="fake", capabilities=FIND) as (ws, s):
            el = {"role": "button", "title": "OK", "context": "Delete 3 files permanently?"}
            sent, asked, _, _ = await say(ws, "click 2", controls=picks({"found": found("OK", n=2)}), at=el)
            assert len(asked) == 1, asked
            assert "Delete 3 files permanently?" in asked[0] and "number 2" in asked[0], asked
            assert sent == ["click 55 16"]

    run(go())


# ---------------------------------------------------------------- SOL-5
def test_a_long_name_cut_by_the_client_never_matches_a_longer_one(monkeypatch):
    """SOL-5: the client cuts the names it reports. Two buttons whose names
    share their first hundred characters (one ends in Archive, the other in
    Delete) cannot be told apart from the cut name, so nothing is pressed."""
    Model(monkeypatch)
    shown = "Move this message to the folder named " + "x" * 70 + " Archive"
    cut = shown[:100]

    async def go():
        async with client(capabilities=FIND) as (ws, s):
            el = {"role": "button", "title": cut}
            sent, asked, _, errors = await say(
                ws, "click 3", controls=picks({"found": found(shown, n=3)}), at=el, approve=True
            )
            assert sent == [] and asked == [], (sent, asked)

    run(go())


def test_a_pick_with_no_name_is_refused_not_a_crash(monkeypatch):
    Model(monkeypatch)

    async def go():
        async with client(capabilities=FIND) as (ws, s):
            el = {"role": "button", "title": "Archive"}
            sent, asked, _, errors = await say(ws, "click 3", controls=picks({"found": found("", n=3)}), at=el)
            assert sent == [], sent

    run(go())


def test_the_same_whole_name_still_matches(monkeypatch):
    Model(monkeypatch)

    async def go():
        async with client(capabilities=FIND) as (ws, s):
            el = {"role": "button", "title": "Archive  "}
            sent, asked, _, _ = await say(ws, "click 3", controls=picks({"found": found("archive", n=3)}), at=el)
            assert sent == ["click 55 16"] and len(asked) == 1

    run(go())


# ---------------------------------------------------------------- SOL-9
async def uncertain_click(ws, s, *, frames_before, frames_after, retry=False, error="ax_uncertain: Invoke timed out"):
    """`click` answered `ax_uncertain` at client time 5.0. `frames_before`
    arrive before the answer, `frames_after` after it; each is (seq, captured
    on the client's clock) or (seq, captured, False) for a frame whose
    metadata never comes. With `retry`, the same line is sent again once the
    brain went on; the questions it asked are in `brain.asked`. Returns the
    brain after it ran the line."""
    from io import BytesIO

    from PIL import Image
    from test_server import HEADER

    async def push(seq, captured, meta=True):
        buf = BytesIO()
        Image.new("RGB", (128, 96), "white").save(buf, "JPEG")
        await ws.send(HEADER.pack(1, captured, seq) + buf.getvalue())  # sent when it was captured
        if meta:
            await send(ws, "media.frame.meta", seq=seq, display=7, captured=captured)

    for seq, captured in frames_before:
        await push(seq, captured)
    await s.fresh()
    brain = s.brain()
    brain.asked = []

    async def pump(work, fails):
        async with asyncio.timeout(6):
            while not work.done():
                try:
                    async with asyncio.timeout(0.1):
                        e = json.loads(await ws.recv())
                except TimeoutError:
                    continue
                d = e["data"]
                if e["type"] == "ax.query" and "at" in d:
                    await send(ws, "ax.result", query_id=d["query_id"], app=None, elements=[], at=DOCS)
                elif e["type"] == "confirm.request":
                    brain.asked.append(d["summary"])
                    await send(ws, "confirm.reply", confirm_id=d["confirm_id"], approved=False)
                elif e["type"] == "computer.commands":
                    cmd = d["cmds"][0]
                    r = dict(cmd_id=cmd["cmd_id"], at=5.0, ok=not fails)
                    if fails:
                        r["error"] = error
                    await send(ws, "computer.command.results", results=[r])
                    for seq, captured, *meta in frames_after if fails else ():
                        await push(seq, captured, *meta)
        await work

    await pump(asyncio.create_task(brain.raw(["click 4 6"])), True)
    if retry:
        brain.interrupted.clear()  # the next turn of the planner
        brain._refused_turn = False
        again = retry if isinstance(retry, str) else "click 4 6"
        await pump(asyncio.create_task(brain.raw([again])), False)
    return brain


def test_a_look_again_does_not_take_a_frame_from_before_the_answer(monkeypatch):
    """SOL-9: a frame that reached the brain before the answer, captured
    before the step may have acted, is no look at what the step did."""
    monkeypatch.setattr("freefall.server.dispatch.FRESH_FRAME_WAIT_S", 0.5)

    async def go():
        async with drive() as (ws, s):
            brain = await uncertain_click(ws, s, frames_before=[(18, 1.0)], frames_after=[])
            assert brain.killswitch.stopped, "the old frame was taken for a new look"
            assert "no fresh frame" in (brain.killswitch.reason or "")

    run(go())


def test_a_look_again_goes_on_with_a_frame_captured_after_the_answer(monkeypatch):
    monkeypatch.setattr("freefall.server.dispatch.FRESH_FRAME_WAIT_S", 2)

    async def go():
        async with drive() as (ws, s):
            brain = await uncertain_click(ws, s, frames_before=[(18, 1.0)], frames_after=[(19, 9.0)])
            assert not brain.killswitch.stopped, brain.killswitch.reason
            assert any("ax_uncertain" in f and "do not repeat" in f for f in brain.feedback), brain.feedback

    run(go())


def test_a_look_again_waits_for_the_metadata_of_a_frame_before_it_takes_it(monkeypatch):
    """SOL2-7: a JPEG that arrives after the answer says nothing about when
    its pixels were captured until its metadata comes; it may be an older
    frame that was late. With no metadata the run stops as with no frame."""
    monkeypatch.setattr("freefall.server.dispatch.FRESH_FRAME_WAIT_S", 0.5)

    async def go():
        async with drive() as (ws, s):
            brain = await uncertain_click(ws, s, frames_before=[(18, 1.0)], frames_after=[(19, 9.0, False)])
            assert brain.killswitch.stopped, "a frame with no metadata was taken for a new look"

    run(go())


def test_the_same_step_after_an_uncertain_one_asks_again_before_it_is_repeated(monkeypatch):
    """SOL2-7: the click that timed out may have gone through. Sending the
    same line again asks the person first, and says why."""
    monkeypatch.setattr("freefall.server.dispatch.FRESH_FRAME_WAIT_S", 2)

    async def go():
        async with drive() as (ws, s):
            brain = await uncertain_click(
                ws, s, frames_before=[(18, 1.0)], frames_after=[(19, 9.0)], retry=True
            )
            assert len(brain.asked) == 1, brain.asked
            assert "may already" in brain.asked[0], brain.asked

    run(go())


# ---------------------------------------------------------------- SOL-10
class Watching:
    """A risk checker that scores everything low and records what it was
    sent: the text, and how many screenshots."""

    name = "watching"

    def __init__(self):
        from freefall.decide.fake import FakeDecider

        self.inner = FakeDecider({"risk": 0})
        self.calls = self.inner.calls

    async def decide(self, questions, *, text="", images=(), state=None):
        return await self.inner.decide(questions, text=text, images=images, state=state)


def test_a_click_found_locally_sends_the_risk_checker_no_screenshot_and_a_model_line_still_does(monkeypatch):
    """SOL-10: "no screenshot goes to a model" has to hold for the risk
    checker too, which may be a remote vision model. A line a model wrote
    keeps what it had: the checker sees the screen."""
    model = Model(monkeypatch)
    watching = Watching()
    monkeypatch.setattr("freefall.server.session.get_decider", lambda *_a, **_k: watching)

    async def go():
        async with client(capabilities=FIND) as (ws, s):
            at = {"role": "button", "title": "Search"}
            sent, asked, _, _ = await say(ws, "click Search", controls=lambda q: {"found": found("Search")}, at=at)
            assert sent == ["click 55 16"] and model.calls == 0
            assert watching.calls and all(c["images"] == 0 for c in watching.calls), watching.calls
            before = len(watching.calls)
            # The same click written as a line (a task's, an MCP client's): as before.
            from test_pointer_target import act

            await act(ws, s, "click 4 6", DOCS)
            assert any(c["images"] == 1 for c in watching.calls[before:]), watching.calls[before:]

    run(go())


# ---------------------------------------------------------------- SOL2-3
def test_a_report_whose_name_was_cut_never_matches_the_control_found(monkeypatch):
    """SOL2-3: the client says when it cut the name it reported (`named_by`
    "cut"). A button whose name only starts with the word the person said is
    not that control, whatever the cut left."""
    Model(monkeypatch)

    async def go():
        async with client(capabilities=FIND) as (ws, s):
            cut = {"role": "button", "title": "Search", "named_by": "cut"}
            sent, asked, _, _ = await say(ws, "click Search", controls=lambda q: {"found": found("Search")}, at=cut)
            assert sent == [], (sent, asked)
            sent, asked, _, _ = await say(ws, "click 2", controls=picks({"found": found("Search", n=2)}), at=cut)
            assert sent == [], (sent, asked)

    run(go())


# ---------------------------------------------------------------- SOL2-4
class Reading(Watching):
    """A text-only risk checker that scores a line high when what it is told
    says everything would be erased."""

    async def decide(self, questions, *, text="", images=(), state=None):
        self.inner.answers["risk"] = 4 if "erase" in text.lower() else 0
        return await super().decide(questions, text=text, images=images, state=state)


def test_a_click_found_locally_is_scored_with_the_control_and_dialog_the_client_names(monkeypatch):
    """SOL2-4: with no screenshot, the risk checker has only text. The control
    under the point and the dialog around it are read first and given to it:
    "Continue" in a dialog that says everything will be erased scores high."""
    Model(monkeypatch)
    checker = Reading()
    monkeypatch.setattr("freefall.server.session.get_decider", lambda *_a, **_k: checker)

    async def go():
        async with client(capabilities=FIND) as (ws, s):
            el = {"role": "button", "title": "Continue", "context": "This will erase everything on the drive."}
            sent, asked, _, _ = await say(ws, "click Continue", controls=lambda q: {"found": found("Continue")}, at=el)
            assert len(asked) == 1 and sent == ["click 55 16"], (sent, asked)
            assert all(c["images"] == 0 for c in checker.calls)
            assert any("Continue" in c["text"] and "erase" in c["text"] for c in checker.calls), checker.calls

    run(go())


# ---------------------------------------------------------------- SOL2-5
def test_a_numbered_run_button_keeps_its_number_and_the_run_a_program_warning_when_the_risk_check_asked(monkeypatch):
    """SOL2-5: a score that asks first used to leave only coordinates in the
    question for a Run button. The final question text has the number and
    says the click runs or installs a program."""
    Model(monkeypatch)
    monkeypatch.setenv("FREEFALL_FAKE_ANSWERS", '{"risk": 4}')

    async def go():
        async with client(decider="fake", capabilities=FIND) as (ws, s):
            el = {"role": "button", "title": "Run", "context": "Do you want to run this file?"}
            sent, asked, _, _ = await say(ws, "click 2", controls=picks({"found": found("Run", n=2)}), at=el)
            assert len(asked) == 1, asked
            q = asked[0].lower()
            assert "number 2" in q and "runs or installs a program" in q, asked
            assert "do you want to run this file?" in q, asked
            assert sent == ["click 55 16"]

    run(go())


# ---------------------------------------------------------------- G3
def test_a_named_run_button_keeps_the_run_a_program_warning_when_the_risk_check_asked(monkeypatch):
    """G3: `click Run` (a name, no number) asked by the risk score used to
    leave only coordinates in the question."""
    Model(monkeypatch)
    monkeypatch.setenv("FREEFALL_FAKE_ANSWERS", '{"risk": 4}')

    async def go():
        async with client(decider="fake", capabilities=FIND) as (ws, s):
            el = {"role": "button", "title": "Run", "context": "Do you want to run this file?"}
            sent, asked, _, _ = await say(ws, "click Run", controls=lambda q: {"found": found("Run")}, at=el)
            assert len(asked) == 1, asked
            q = asked[0].lower()
            assert "runs or installs a program" in q and 'button "run"' in q, asked
            assert "do you want to run this file?" in q, asked

    run(go())


# ---------------------------------------------------------------- G2
def test_a_pixel_click_on_a_control_whose_name_was_cut_asks_even_when_the_checker_sees_the_screen(monkeypatch):
    """G2: the client cut the name it reported (`named_by` "cut"): the brain
    cannot say what the click presses, so it asks, whatever else is true."""
    from test_pointer_target import act

    Model(monkeypatch)

    async def go():
        async with client(capabilities=FIND) as (ws, s):
            s.user_pointed = True
            cut = {"role": "button", "title": "Save", "named_by": "cut"}
            sent, asked, _ = await act(ws, s, "click 4 6", cut)
            assert len(asked) == 1, (sent, asked)

    run(go())


# ---------------------------------------------------------------- G1
def test_a_step_stopped_by_the_persons_input_ends_the_run_instead_of_looking_again(monkeypatch):
    """G1: `ax_uncertain: interrupted: user input ...` means the person took
    over during the step. The planner is not asked to look again and go on."""
    monkeypatch.setattr("freefall.server.dispatch.FRESH_FRAME_WAIT_S", 2)

    async def go():
        async with drive() as (ws, s):
            brain = await uncertain_click(
                ws,
                s,
                frames_before=[(18, 1.0)],
                frames_after=[(19, 9.0)],
                error="ax_uncertain: interrupted: user input while Heffy was pressing; it may have acted",
            )
            assert brain.killswitch.stopped, "the run went on after the person took over"

    run(go())


# ---------------------------------------------------------------- G6
def test_a_retry_a_few_pixels_off_after_an_uncertain_step_also_asks(monkeypatch):
    """G6: the retry is not told apart by its coordinates: the first acting
    line after an uncertain step asks, a `move` before it changes nothing."""
    monkeypatch.setattr("freefall.server.dispatch.FRESH_FRAME_WAIT_S", 2)

    async def go():
        async with drive() as (ws, s):
            brain = await uncertain_click(
                ws, s, frames_before=[(18, 1.0)], frames_after=[(19, 9.0)], retry="click 40 6"
            )
            assert len(brain.asked) == 1 and "may already" in brain.asked[0], brain.asked

    run(go())


# ---------------------------------------------------------------- G2-2
def test_a_click_found_locally_in_a_dialog_whose_text_was_cut_asks(monkeypatch):
    """G2-2: the dialog text the client sent is not whole (`context_cut`), so
    the risk checker, which gets no screenshot, cannot know what the dialog
    warns about: the click asks, whatever the button is called."""
    Model(monkeypatch)
    checker = Watching()
    monkeypatch.setattr("freefall.server.session.get_decider", lambda *_a, **_k: checker)

    async def go():
        async with client(capabilities=FIND) as (ws, s):
            cut = {"role": "button", "title": "Search", "context": "Notice", "context_cut": True}
            sent, asked, _, _ = await say(ws, "click Search", controls=lambda q: {"found": found("Search")}, at=cut)
            assert len(asked) == 1, (sent, asked)
            whole = {"role": "button", "title": "Search", "context": "Notice"}
            sent, asked, _, _ = await say(ws, "click Search", controls=lambda q: {"found": found("Search")}, at=whole)
            assert asked == [] and sent == ["click 55 16"], (sent, asked)
            long = {
                "role": "button",
                "title": "Search",
                "context": "Notice " + "x" * 190 + " This will erase everything on the drive.",
            }
            sent, asked, _, _ = await say(ws, "click Search", controls=lambda q: {"found": found("Search")}, at=long)
            assert len(asked) == 1, (sent, asked)

    run(go())


# ---------------------------------------------------------------- G5


def test_a_retry_after_an_uncertain_step_keeps_the_run_warning_and_dialog(monkeypatch):
    """G5: after `ax_uncertain`, a named Run button asked by a risk score must
    still say it runs a program, name the button and show the dialog, along
    with "may already have happened"."""
    Model(monkeypatch)
    monkeypatch.setenv("FREEFALL_FAKE_ANSWERS", '{"risk": 4}')

    async def go():
        async with client(decider="fake", capabilities=FIND) as (ws, s):
            s.may_have_acted = ("click", "click 55 16", (55, 16))
            el = {"role": "button", "title": "Run", "context": "Do you want to run this file?"}
            sent, asked, _, _ = await say(ws, "click Run", controls=lambda q: {"found": found("Run")}, at=el)
            assert len(asked) == 1, asked
            q = asked[0].lower()
            assert "may already" in q and "runs or installs a program" in q, asked
            assert 'button "run"' in q and "do you want to run this file?" in q, asked
            assert sent == ["click 55 16"]

    run(go())


def test_a_numbered_click_keeps_the_dialog_text_even_when_it_is_not_a_risky_keyword(monkeypatch):
    """G5: a risk score that asks first must not make the question fall back
    to the bare control name without the dialog text."""
    Model(monkeypatch)
    monkeypatch.setenv("FREEFALL_FAKE_ANSWERS", '{"risk": 4}')

    async def go():
        async with client(decider="fake", capabilities=FIND) as (ws, s):
            el = {"role": "button", "title": "OK", "context": "¿Seguro que quiere continuar?"}
            sent, asked, _, _ = await say(ws, "click 2", controls=picks({"found": found("OK", n=2)}), at=el)
            assert len(asked) == 1, asked
            assert "¿Seguro que quiere continuar?" in asked[0] and 'button "OK"' in asked[0], asked
            assert sent == ["click 55 16"]

    run(go())


# ---------------------------------------------------------------- G2-3
def test_a_button_found_locally_asks_unless_the_dialog_around_it_was_read_in_full(monkeypatch):
    """G2-3: no screenshot goes to a model, so the checker cannot see a
    warning outside a dialog, or one that is not text. Whatever the button is
    called, it asks unless the client read the whole text of its dialog; other
    controls (a link, a tab) are not the ones that commit things."""
    Model(monkeypatch)
    checker = Watching()
    monkeypatch.setattr("freefall.server.session.get_decider", lambda *_a, **_k: checker)

    async def go():
        async with client(capabilities=FIND) as (ws, s):
            for name in ("Finish", "I agree", "Continue anyway", "Turn off", "Weiter"):
                bare = {"role": "button", "title": name}
                sent, asked, _, _ = await say(ws, f"click {name}", controls=lambda q, n=name: {"found": found(n)}, at=bare)
                assert len(asked) == 1, (name, sent, asked)
            whole = {"role": "button", "title": "Finish", "context": "Setup is complete."}
            sent, asked, _, _ = await say(ws, "click Finish", controls=lambda q: {"found": found("Finish")}, at=whole)
            assert asked == [] and sent == ["click 55 16"], (sent, asked)
            link = {"role": "link", "title": "Docs"}
            sent, asked, _, _ = await say(ws, "click Docs", controls=lambda q: {"found": found("Docs", role="link")}, at=link)
            assert asked == [] and sent == ["click 55 16"], (sent, asked)

    run(go())
