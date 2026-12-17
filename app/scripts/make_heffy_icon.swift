#!/usr/bin/env swift
// Heffy's macOS icon from the Heffy mark in site/favicon.svg (viewBox 64:
// a #191919 rounded square, rx 18, with a #ff8fab dot, r 11, in the middle).
// The square sits on the macOS icon grid (100 px margin at 1024), keeps the
// favicon's proportions, and gets the usual soft drop shadow. No new art.
// Usage: swift app/scripts/make_heffy_icon.swift OUT.icns   (needs iconutil)
// HEFFY_ICON_PREVIEW=path.png also writes the 1024 px picture.
import AppKit
import CoreGraphics
import Foundation

guard CommandLine.arguments.count > 1 else {
    fputs("usage: make_heffy_icon.swift OUT.icns\n", stderr)
    exit(2)
}
let outPath = CommandLine.arguments[1]

func color(_ hex: UInt32, alpha: CGFloat = 1) -> CGColor {
    CGColor(colorSpace: CGColorSpace(name: CGColorSpace.sRGB)!,
            components: [CGFloat((hex >> 16) & 0xFF) / 255, CGFloat((hex >> 8) & 0xFF) / 255, CGFloat(hex & 0xFF) / 255, alpha])!
}

func drawIcon(size px: Int) -> NSBitmapImageRep {
    let s = CGFloat(px)
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
                               samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                               bytesPerRow: 0, bitsPerPixel: 0)!
    rep.size = NSSize(width: s, height: s)
    NSGraphicsContext.saveGraphicsState()
    let ctx = NSGraphicsContext(bitmapImageRep: rep)!.cgContext
    ctx.setShouldAntialias(true)
    // The macOS grid: the shape is 824 of 1024.
    let inset = s * 100 / 1024
    let box = CGRect(x: inset, y: inset, width: s - 2 * inset, height: s - 2 * inset)
    let unit = box.width / 64  // favicon units
    let square = CGPath(roundedRect: box, cornerWidth: 18 * unit, cornerHeight: 18 * unit, transform: nil)
    // Soft shadow under the square, as macOS icons have.
    if px >= 64 {
        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: 0, height: -s * 0.012), blur: s * 0.03, color: color(0x000000, alpha: 0.35))
        ctx.addPath(square)
        ctx.setFillColor(color(0x191919))
        ctx.fillPath()
        ctx.restoreGState()
    }
    ctx.addPath(square)
    ctx.setFillColor(color(0x191919))
    ctx.fillPath()
    // A hairline edge so the square reads on a dark Dock too.
    ctx.addPath(square)
    ctx.setStrokeColor(color(0xFFFFFF, alpha: 0.10))
    ctx.setLineWidth(max(1, s / 512))
    ctx.strokePath()
    // The dot.
    let r = 11 * unit
    ctx.setFillColor(color(0xFF8FAB))
    ctx.fillEllipse(in: CGRect(x: box.midX - r, y: box.midY - r, width: 2 * r, height: 2 * r))
    NSGraphicsContext.restoreGraphicsState()
    return rep
}

let fm = FileManager.default
let set = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("Heffy-\(ProcessInfo.processInfo.processIdentifier).iconset")
try? fm.removeItem(at: set)
try fm.createDirectory(at: set, withIntermediateDirectories: true)
for pt in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let name = "icon_\(pt)x\(pt)\(scale == 2 ? "@2x" : "").png"
        try drawIcon(size: pt * scale).representation(using: .png, properties: [:])!.write(to: set.appendingPathComponent(name))
    }
}
let out = URL(fileURLWithPath: outPath)
try fm.createDirectory(at: out.deletingLastPathComponent(), withIntermediateDirectories: true)
let p = Process()
p.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
p.arguments = ["-c", "icns", set.path, "-o", out.path]
try p.run()
p.waitUntilExit()
guard p.terminationStatus == 0 else {
    fputs("iconutil failed (\(p.terminationStatus))\n", stderr)
    exit(1)
}
if let preview = ProcessInfo.processInfo.environment["HEFFY_ICON_PREVIEW"], !preview.isEmpty {
    try? fm.removeItem(atPath: preview)
    try fm.copyItem(at: set.appendingPathComponent("icon_512x512@2x.png"), to: URL(fileURLWithPath: preview))
}
try? fm.removeItem(at: set)
print("wrote \(out.path)")
