import FreefallClient
import Testing
@testable import FreefallApp

@Test func connectedRestingLabelWithClosedMicShowsIdleTemplate() {
    let activity = MenuBarActivity(label: BuddyState(label: "Listening"), microphoneOpen: false)
    #expect(activity.displayLabel == .idle)
    #expect(!activity.isActive)
    #expect(StatusIcon.image(running: activity.isActive).isTemplate)
}

@Test(arguments: [BuddyState.idle, .listening])
func openMicShowsListeningEvenBeforeBrainUpdatesLabel(label: BuddyState) {
    let activity = MenuBarActivity(label: label, microphoneOpen: true)
    #expect(activity.displayLabel == .listening)
    #expect(activity.isActive)
}

@Test(arguments: [BuddyState.thinking, .working, .waiting])
func tasksKeepTheirStatusWithTheMicClosed(label: BuddyState) {
    let activity = MenuBarActivity(label: label, microphoneOpen: false)
    #expect(activity.displayLabel == label)
    #expect(activity.isActive)
}

@Test func pausedTaskKeepsItsLabelAndReflectsWhetherTheMicIsOpen() {
    let closed = MenuBarActivity(label: .paused, microphoneOpen: false)
    let open = MenuBarActivity(label: .paused, microphoneOpen: true)
    #expect(closed.displayLabel == .paused)
    #expect(!closed.isActive)
    #expect(open.isActive)
}

/// S14e: the menu bar icon opens Heffy only for the person's click. A posted
/// click never counts; an AXPress (no real click being handled) counts only
/// while VoiceOver runs. The agent acting does not matter.
@MainActor
@Test func theMenuBarIconAnswersOnlyThePersonsClick() {
    for voiceOver in [false, true] {
        #expect(AppDelegate.statusClickRefusal(.person(key: false), voiceOver: voiceOver) == nil)
        #expect(AppDelegate.statusClickRefusal(.posted("the event was posted by Heffy"), voiceOver: voiceOver)
            == "the event was posted by Heffy")
    }
    let ax = RealPress.Verdict.notAPress("no click or key is being handled (an accessibility action)")
    #expect(AppDelegate.statusClickRefusal(ax, voiceOver: false) == "no click or key is being handled (an accessibility action)")
    #expect(AppDelegate.statusClickRefusal(ax, voiceOver: true) == nil)
}

/// H1c, S14e: the talk and open shortcuts follow the press the input tap
/// saw. The person's press counts while the agent acts; a posted one never
/// does. Only when the tap did not see the press does Heffy's own activity decide.
@MainActor
@Test func theShortcutsAnswerThePersonsPressEvenWhileTheAgentActs() {
    #expect(AppDelegate.shortcutRefusal(.person, agentPosting: true) == nil)
    #expect(AppDelegate.shortcutRefusal(.posted("the key was posted by another program (process 9)"), agentPosting: false)
        == "the key was posted by another program (process 9)")
    #expect(AppDelegate.shortcutRefusal(.unseen, agentPosting: false) == nil)
    #expect(AppDelegate.shortcutRefusal(.unseen, agentPosting: true) != nil)
}
