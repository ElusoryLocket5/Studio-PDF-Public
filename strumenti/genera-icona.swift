#!/usr/bin/env swift
// Icona propria di Studio PDF. Riproduce StudioPDF.svg con CoreGraphics,
// conserva alpha/sRGB e genera ogni risoluzione da tracciati, senza ricampionare.
// Dalla radice del progetto: swift -module-cache-path /tmp/studio-pdf-icon-cache strumenti/genera-icona.swift
import Foundation
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers

let base = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
let iconset = base.deletingLastPathComponent().appendingPathComponent("target/StudioPDF.iconset")
try FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)
let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!

func color(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(colorSpace: colorSpace, components: [
        CGFloat((hex >> 16) & 255) / 255, CGFloat((hex >> 8) & 255) / 255,
        CGFloat(hex & 255) / 255, alpha
    ])!
}
func rounded(_ rect: CGRect, _ radius: CGFloat) -> CGPath {
    CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil)
}
func gradient(_ ctx: CGContext, path: CGPath, colors: [UInt32], locations: [CGFloat], from: CGPoint, to: CGPoint) {
    ctx.saveGState()
    ctx.addPath(path)
    ctx.clip()
    let g = CGGradient(colorsSpace: colorSpace, colors: colors.map { color($0) } as CFArray, locations: locations)!
    ctx.drawLinearGradient(g, start: from, end: to, options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    ctx.restoreGState()
}
func line(_ ctx: CGContext, _ points: [CGPoint], _ hex: UInt32, _ width: CGFloat, _ alpha: CGFloat = 1) {
    ctx.beginPath()
    ctx.addLines(between: points)
    ctx.setStrokeColor(color(hex, alpha))
    ctx.setLineWidth(width)
    ctx.setLineCap(.round)
    ctx.strokePath()
}
func fill(_ ctx: CGContext, _ path: CGPath, _ hex: UInt32) {
    ctx.addPath(path); ctx.setFillColor(color(hex)); ctx.fillPath()
}
func paperPath() -> CGPath {
    let p = CGMutablePath()
    p.move(to: CGPoint(x: 324, y: 206)); p.addLine(to: CGPoint(x: 566, y: 206))
    p.addLine(to: CGPoint(x: 706, y: 346)); p.addLine(to: CGPoint(x: 706, y: 773))
    p.addQuadCurve(to: CGPoint(x: 674, y: 805), control: CGPoint(x: 706, y: 805))
    p.addLine(to: CGPoint(x: 324, y: 805))
    p.addQuadCurve(to: CGPoint(x: 292, y: 773), control: CGPoint(x: 292, y: 805))
    p.addLine(to: CGPoint(x: 292, y: 238))
    p.addQuadCurve(to: CGPoint(x: 324, y: 206), control: CGPoint(x: 292, y: 206))
    p.closeSubpath(); return p
}
func draw(_ size: Int) -> CGImage {
    let ctx = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8,
        bytesPerRow: size * 4, space: colorSpace,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ctx.setAllowsAntialiasing(true); ctx.setShouldAntialias(true)
    let scale = CGFloat(size) / 1024
    ctx.translateBy(x: 0, y: CGFloat(size)); ctx.scaleBy(x: scale, y: -scale)

    let tile = rounded(CGRect(x: 102, y: 102, width: 820, height: 820), 180)
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -17 * scale), blur: 34 * scale, color: color(0x1c1120, 0.2))
    fill(ctx, tile, 0xc52c41)
    ctx.restoreGState()
    gradient(ctx, path: tile, colors: [0xed4c55, 0xd52c41, 0xac1732], locations: [0, 0.48, 1],
             from: CGPoint(x: 512, y: 102), to: CGPoint(x: 512, y: 922))
    ctx.addPath(rounded(CGRect(x: 103, y: 103, width: 818, height: 818), 179))
    ctx.setStrokeColor(color(0xffffff, 0.2)); ctx.setLineWidth(2); ctx.strokePath()

    let paper = paperPath()
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -11 * scale), blur: 24 * scale, color: color(0x6c0a23, 0.28))
    fill(ctx, paper, 0xffffff); ctx.restoreGState()
    gradient(ctx, path: paper, colors: [0xffffff, 0xedf1f7], locations: [0, 1],
             from: CGPoint(x: 292, y: 206), to: CGPoint(x: 416, y: 805))
    let fold = CGMutablePath()
    fold.move(to: CGPoint(x: 566, y: 206)); fold.addLine(to: CGPoint(x: 566, y: 318))
    fold.addQuadCurve(to: CGPoint(x: 594, y: 346), control: CGPoint(x: 566, y: 346))
    fold.addLine(to: CGPoint(x: 706, y: 346)); fold.closeSubpath()
    gradient(ctx, path: fold, colors: [0xe1e7f0, 0xffffff], locations: [0, 1],
             from: CGPoint(x: 566, y: 206), to: CGPoint(x: 706, y: 346))
    let edge = CGMutablePath()
    edge.move(to: CGPoint(x: 566, y: 209)); edge.addLine(to: CGPoint(x: 566, y: 318))
    edge.addQuadCurve(to: CGPoint(x: 594, y: 346), control: CGPoint(x: 566, y: 346))
    edge.addLine(to: CGPoint(x: 702, y: 346))
    ctx.addPath(edge); ctx.setStrokeColor(color(0xbec8d7, 0.45)); ctx.setLineWidth(2); ctx.strokePath()
    line(ctx, [CGPoint(x: 357, y: 414), CGPoint(x: 605, y: 414)], 0xcd3349, 19)
    for (y, right) in [(482, 594), (550, 553), (618, 478)] {
        line(ctx, [CGPoint(x: 357, y: y), CGPoint(x: right, y: y)], 0xa9b5c5, 15)
    }

    ctx.saveGState()
    ctx.translateBy(x: 658, y: 550); ctx.rotate(by: 43 * .pi / 180)
    let body = CGMutablePath()
    body.move(to: CGPoint(x: -34, y: -144))
    body.addQuadCurve(to: CGPoint(x: -8, y: -170), control: CGPoint(x: -34, y: -170))
    body.addLine(to: CGPoint(x: 8, y: -170))
    body.addQuadCurve(to: CGPoint(x: 34, y: -144), control: CGPoint(x: 34, y: -170))
    body.addLine(to: CGPoint(x: 34, y: 136)); body.addLine(to: CGPoint(x: -34, y: 136)); body.closeSubpath()
    let silhouette = CGMutablePath()
    silhouette.addPath(body); silhouette.move(to: CGPoint(x: -34, y: 134))
    silhouette.addLine(to: CGPoint(x: 34, y: 134)); silhouette.addLine(to: CGPoint(x: 0, y: 222)); silhouette.closeSubpath()
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -7 * scale), blur: 14 * scale, color: color(0x261827, 0.25))
    fill(ctx, silhouette, 0x24364d); ctx.restoreGState()
    gradient(ctx, path: body, colors: [0x43546a, 0x2b3b50, 0x17263b], locations: [0, 0.42, 1],
             from: CGPoint(x: -34, y: 0), to: CGPoint(x: 34, y: 0))
    line(ctx, [CGPoint(x: -34, y: -114), CGPoint(x: 34, y: -114)], 0x8191a6, 3)
    line(ctx, [CGPoint(x: -21, y: -84), CGPoint(x: -21, y: 113)], 0xd5dfe9, 5, 0.19)
    let nib = CGMutablePath()
    nib.addLines(between: [CGPoint(x: -34, y: 134), CGPoint(x: 34, y: 134), CGPoint(x: 10, y: 198), CGPoint(x: -10, y: 198)])
    nib.closeSubpath(); fill(ctx, nib, 0xe9edf3)
    let facet = CGMutablePath()
    facet.addLines(between: [CGPoint(x: 10, y: 198), CGPoint(x: 34, y: 134), CGPoint(x: 6, y: 134), CGPoint(x: 0, y: 210)])
    facet.closeSubpath(); fill(ctx, facet, 0xbcc8d8)
    let tip = CGMutablePath()
    tip.addLines(between: [CGPoint(x: -10, y: 198), CGPoint(x: 10, y: 198), CGPoint(x: 0, y: 222)])
    tip.closeSubpath(); fill(ctx, tip, 0x1b2b40)
    line(ctx, [CGPoint(x: -34, y: 134), CGPoint(x: 34, y: 134)], 0xfbfcff, 3)
    ctx.restoreGState()
    return ctx.makeImage()!
}
func write(_ image: CGImage, to url: URL) throws {
    guard let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else {
        throw NSError(domain: "StudioPDFIcon", code: 1)
    }
    CGImageDestinationAddImage(destination, image, nil)
    guard CGImageDestinationFinalize(destination) else { throw NSError(domain: "StudioPDFIcon", code: 2) }
}
let names = [(16, "icon_16x16"), (32, "icon_16x16@2x"), (32, "icon_32x32"),
             (64, "icon_32x32@2x"), (128, "icon_128x128"), (256, "icon_128x128@2x"),
             (256, "icon_256x256"), (512, "icon_256x256@2x"), (512, "icon_512x512"),
             (1024, "icon_512x512@2x")]
for (size, name) in names { try write(draw(size), to: iconset.appendingPathComponent(name + ".png")) }
try write(draw(512), to: base.appendingPathComponent("StudioPDF.png"))
let iconutil = Process()
iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
iconutil.arguments = ["-c", "icns", "-o", base.appendingPathComponent("StudioPDF.icns").path, iconset.path]
try iconutil.run(); iconutil.waitUntilExit()
guard iconutil.terminationStatus == 0 else {
    fputs("iconutil non ha potuto creare il pacchetto. I PNG sono in target/StudioPDF.iconset. Esegui lo script da Terminale con accesso ai servizi macOS.\n", stderr)
    exit(iconutil.terminationStatus)
}
print("Icona creata: StudioPDF.png (512), StudioPDF.icns (16–1024), spazio colore sRGB e alpha.")
