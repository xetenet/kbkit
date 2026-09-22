import AppKit
import CoreText
import Foundation

let paper = CGColor(red: 0xFA / 255.0, green: 0xF9 / 255.0, blue: 0xF6 / 255.0, alpha: 1)
let accent = CGColor(red: 0x2F / 255.0, green: 0x5D / 255.0, blue: 0x50 / 255.0, alpha: 1)
let mural = CGColor(red: 0xEE / 255.0, green: 0xEC / 255.0, blue: 0xE5 / 255.0, alpha: 1)
let W = 1200
let H = 800

let out = URL(fileURLWithPath: CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "dmg-background.png")
if CommandLine.arguments.count > 2 {
    let fonts = URL(fileURLWithPath: CommandLine.arguments[2])
    for name in ["SourceSerif4-Variable.ttf", "Inter-Variable.ttf"] {
        var err: Unmanaged<CFError>?
        if !CTFontManagerRegisterFontsForURL(fonts.appendingPathComponent(name) as CFURL, .process, &err) {
            FileHandle.standardError.write("could not register \(name)\n".data(using: .utf8)!)
            exit(1)
        }
    }
}

func font(_ family: String, _ size: CGFloat, weight: NSFont.Weight) -> CTFont {
    guard let f = NSFont(name: family, size: size) else {
        FileHandle.standardError.write("font \(family) is not available; pass the fonts directory as the second argument\n".data(using: .utf8)!)
        exit(1)
    }
    let desc = f.fontDescriptor.addingAttributes([.traits: [NSFontDescriptor.TraitKey.weight: weight]])
    return CTFontCreateWithFontDescriptor(desc as CTFontDescriptor, size, nil)
}

let ctx = CGContext(data: nil, width: W, height: H, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
ctx.setFillColor(paper)
ctx.fill(CGRect(x: 0, y: 0, width: W, height: H))

func draw(_ s: String, _ f: CTFont, _ color: CGColor, x: CGFloat, yFromTop: CGFloat, tracking: CGFloat = 0) {
    let line = CTLineCreateWithAttributedString(NSAttributedString(string: s, attributes: [.font: f, .foregroundColor: color, .kern: tracking]))
    ctx.textPosition = CGPoint(x: x, y: CGFloat(H) - yFromTop)
    CTLineDraw(line, ctx)
}

func width(_ s: String, _ f: CTFont, tracking: CGFloat = 0) -> CGFloat {
    let line = CTLineCreateWithAttributedString(NSAttributedString(string: s, attributes: [.font: f, .kern: tracking]))
    return CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil))
}

draw("kb", font("Source Serif 4", 470, weight: .semibold), mural, x: -130, yFromTop: 130)
draw("kb", font("Source Serif 4", 680, weight: .semibold), mural, x: 596, yFromTop: 810)
draw("kbkit", font("Source Serif 4", 62, weight: .semibold), accent, x: 60, yFromTop: 100)

let shaftLeft: CGFloat = 250
let headStart: CGFloat = 690
let tip: CGFloat = 812
let midY = CGFloat(H) - 300
let shaftHalf: CGFloat = 46
let headHalf: CGFloat = 96
ctx.setFillColor(accent)
ctx.beginPath()
ctx.move(to: CGPoint(x: shaftLeft, y: midY - shaftHalf))
ctx.addLine(to: CGPoint(x: headStart, y: midY - shaftHalf))
ctx.addLine(to: CGPoint(x: headStart, y: midY - headHalf))
ctx.addLine(to: CGPoint(x: tip, y: midY))
ctx.addLine(to: CGPoint(x: headStart, y: midY + headHalf))
ctx.addLine(to: CGPoint(x: headStart, y: midY + shaftHalf))
ctx.addLine(to: CGPoint(x: shaftLeft, y: midY + shaftHalf))
ctx.closePath()
ctx.fillPath()

let labelFace = font("Inter", 38, weight: .semibold)
let label = "DOUBLE-CLICK"
let tracking: CGFloat = 3.5
let lw = width(label, labelFace, tracking: tracking)
draw(label, labelFace, paper, x: (shaftLeft + headStart) / 2 - lw / 2, yFromTop: CGFloat(H) - midY + 13, tracking: tracking)

let image = ctx.makeImage()!
let dest = CGImageDestinationCreateWithURL(out as CFURL, "public.png" as CFString, 1, nil)!
CGImageDestinationAddImage(dest, image, [kCGImagePropertyDPIWidth: 144, kCGImagePropertyDPIHeight: 144] as CFDictionary)
guard CGImageDestinationFinalize(dest) else {
    FileHandle.standardError.write("could not write \(out.path)\n".data(using: .utf8)!)
    exit(1)
}
print("wrote \(out.path) \(W)x\(H) at 144 dpi")
