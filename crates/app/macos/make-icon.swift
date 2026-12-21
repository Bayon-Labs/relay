// Draws Relay's app icon: the dashboard's 2×2 mark (white on the diagonal,
// grey off it) on a dark macOS squircle. Writes a 1024×1024 PNG.
//
//   swift crates/app/macos/make-icon.swift <out.png>
//
// bundle-macos.sh turns it into Relay.icns; only rerun this to redesign.

import AppKit

let size: CGFloat = 1024
let out = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "icon.png"

let rep = NSBitmapImageRep(
    bitmapDataPlanes: nil, pixelsWide: Int(size), pixelsHigh: Int(size),
    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
    colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)

func hex(_ v: Int, _ a: CGFloat = 1) -> NSColor {
    NSColor(srgbRed: CGFloat((v >> 16) & 0xff) / 255, green: CGFloat((v >> 8) & 0xff) / 255,
            blue: CGFloat(v & 0xff) / 255, alpha: a)
}

// Apple's icon grid: an 824pt squircle centred in 1024, radius ~185.
let plate = NSRect(x: 100, y: 100, width: 824, height: 824)
let squircle = NSBezierPath(roundedRect: plate, xRadius: 185, yRadius: 185)

// Soft drop shadow under the plate.
NSGraphicsContext.saveGraphicsState()
let shadow = NSShadow()
shadow.shadowColor = hex(0x000000, 0.45)
shadow.shadowOffset = NSSize(width: 0, height: -12)
shadow.shadowBlurRadius = 28
shadow.set()
hex(0x161618).setFill()
squircle.fill()
NSGraphicsContext.restoreGraphicsState()

// Plate: the app's card grey at the top fading to its canvas black.
NSGradient(starting: hex(0x26262a), ending: hex(0x0e0e10))!.draw(in: squircle, angle: -90)
hex(0xffffff, 0.08).setStroke()
squircle.lineWidth = 4
squircle.stroke()

// The mark: four rounded cells, as in ui::mark() (6px cells, 2px gap).
let cell: CGFloat = 228
let gap: CGFloat = 76
let start = (size - (cell * 2 + gap)) / 2
for row in 0..<2 {
    for col in 0..<2 {
        let on = row == col
        let rect = NSRect(x: start + CGFloat(col) * (cell + gap),
                          y: start + CGFloat(1 - row) * (cell + gap),
                          width: cell, height: cell)
        (on ? hex(0xffffff) : hex(0x8a8a92)).setFill()
        NSBezierPath(roundedRect: rect, xRadius: 38, yRadius: 38).fill()
    }
}

NSGraphicsContext.current = nil
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out))
