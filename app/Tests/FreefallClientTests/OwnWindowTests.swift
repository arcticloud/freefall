import CoreGraphics
import Foundation
import Testing
@testable import FreefallClient
@testable import FreefallCore

/// S14c: the agent never drives Heffy itself. In Drive a click or scroll
/// that would land on one of Heffy's own windows, or keys while Heffy is in
/// front, are refused before anything is posted.
@Suite struct OwnWindowTests {
    func row(pid: pid_t, number: Int, _ r: CGRect, alpha: Double = 1) -> [String: Any] {
        [kCGWindowOwnerPID as String: NSNumber(value: pid), kCGWindowNumber as String: NSNumber(value: number),
         kCGWindowAlpha as String: NSNumber(value: alpha),
         kCGWindowBounds as String: ["X": r.minX, "Y": r.minY, "Width": r.width, "Height": r.height] as [String: CGFloat]]
    }

    @Test func heffysWindowsThatTakeClicksDecide() {
        let own: pid_t = 10
        let info = [
            row(pid: own, number: 1, CGRect(x: 0, y: 0, width: 2000, height: 1200)),  // the overlay, click-through
            row(pid: own, number: 2, CGRect(x: 100, y: 100, width: 300, height: 200)),  // Settings
            row(pid: 20, number: 3, CGRect(x: 0, y: 0, width: 1000, height: 800)),  // another app
        ]
        func at(_ x: CGFloat, _ y: CGFloat, taking: [CGRect] = []) -> Bool {
            Executor.ownWindowOnTop(info, at: CGPoint(x: x, y: y), own: own, ownClickThrough: [1], ownTakingClicks: taking)
        }
        #expect(at(150, 150))  // on Settings
        #expect(!at(600, 600))  // on the other app, under the click-through overlay
        #expect(!at(1500, 1000))  // nothing but the overlay there
        #expect(at(600, 600, taking: [CGRect(x: 590, y: 590, width: 40, height: 20)]))  // the pill takes clicks there
    }

    /// Another app's transparent window on top (a recording border, a cursor
    /// highlighter) may let the click through to Heffy underneath, so any
    /// Heffy window that takes clicks under the point refuses it.
    @Test func anotherAppsWindowOnTopDoesNotHideHeffy() {
        let own: pid_t = 10
        let info = [
            row(pid: 30, number: 7, CGRect(x: 0, y: 0, width: 2000, height: 1200)),  // a click-through recording overlay
            row(pid: 20, number: 3, CGRect(x: 500, y: 500, width: 400, height: 300)),  // an opaque app window
            row(pid: own, number: 1, CGRect(x: 0, y: 0, width: 2000, height: 1200)),  // Heffy's overlay, click-through
            row(pid: own, number: 2, CGRect(x: 100, y: 100, width: 300, height: 200)),  // the popover
            row(pid: own, number: 4, CGRect(x: 550, y: 550, width: 100, height: 100), alpha: 0),  // invisible
        ]
        func at(_ x: CGFloat, _ y: CGFloat) -> Bool {
            Executor.ownWindowOnTop(info, at: CGPoint(x: x, y: y), own: own, ownClickThrough: [1], ownTakingClicks: [])
        }
        #expect(at(150, 150))  // under the other app's overlay: still Heffy's popover
        #expect(!at(600, 600))  // the other app's window, Heffy's invisible window does not count
        #expect(!at(1500, 1000))  // nothing of Heffy's that takes clicks
    }

    @Test func driveRefusesClicksOnHeffyAndKeysWhileItIsInFront() {
        let poster = RecordingPoster()
        let ex = Executor(mode: .drive, poster: poster)
        ex.ownWindowAt = { _ in true }
        ex.frontmostPID = { 999_999 }
        let m = Mapping(shotW: 1000, shotH: 800, display: DisplayGeometry(id: 1, x: 0, y: 0, widthPt: 1000, heightPt: 800, scale: 1))
        let click = ex.execute(.click(x: 10, y: 10, button: .left, count: 1), mapping: m)
        #expect(!click.ok && click.error == Executor.ownWindowRefused)
        #expect(poster.log.isEmpty)
        ex.ownWindowAt = { _ in false }
        ex.frontmostPID = { ProcessInfo.processInfo.processIdentifier }
        let typed = ex.execute(.type(text: "hello"), mapping: m)
        #expect(!typed.ok && typed.error == Executor.ownKeysRefused)
        #expect(poster.log.isEmpty)
    }
}
