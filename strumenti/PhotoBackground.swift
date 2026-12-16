// On-device foreground segmentation. This bridge never writes an image, sends
// data over the network, or returns modified RGB. Call from a background worker.
// Public Vision SDK: VNGenerateForegroundInstanceMaskRequest (macOS 14+),
// VNInstanceMaskObservation.allInstances/generateScaledMaskForImage.
import Foundation
import CoreVideo
import Vision

private enum PhotoFailure: Error {
    case invalidInput, noForeground, invalidMask, vision(Int)
    var status: Int32 {
        switch self { case .invalidInput: return 2; case .noForeground: return 3; default: return 4 }
    }
    var message: String {
        switch self {
        case .invalidInput: return "Immagine non valida o troppo grande (massimo 40 milioni di pixel)."
        case .noForeground: return "Nessun soggetto riconosciuto. La foto non è stata modificata; puoi usare gli strumenti manuali."
        case .invalidMask: return "Vision ha restituito una maschera non valida. La foto non è stata modificata."
        case .vision(let code): return "Rimozione sfondo non disponibile per questa foto (Vision \(code)). Puoi usare gli strumenti manuali."
        }
    }
}

private func errorText(_ text: String, _ destination: UnsafeMutablePointer<CChar>?, _ capacity: Int) {
    guard let destination, capacity > 0 else { return }
    let bytes = Array(text.utf8.prefix(capacity - 1))
    for (index, byte) in bytes.enumerated() { destination[index] = CChar(bitPattern: byte) }
    destination[bytes.count] = 0
}

private func shape(width: Int, height: Int, inputCount: Int, outputCount: Int) -> Bool {
    guard width > 0, height > 0, width <= 32_768, height <= 32_768 else { return false }
    let count = width * height // Both dimensions bounded before multiplication.
    return count <= 40_000_000 && inputCount == count * 4 && outputCount == count
}

private func alpha(_ value: Float) -> UInt8 {
    guard value.isFinite else { return 0 }
    return UInt8((max(0, min(1, value)) * 255).rounded())
}

// CVPixelBuffer rows, like the supplied RGBA bytes, run top to bottom. No crop,
// Core Graphics coordinate transform, or model-resolution resize occurs here.
private func copyMask(_ mask: CVPixelBuffer, width: Int, height: Int,
                      destination: UnsafeMutablePointer<UInt8>) throws {
    guard CVPixelBufferGetWidth(mask) == width, CVPixelBufferGetHeight(mask) == height,
          !CVPixelBufferIsPlanar(mask) else { throw PhotoFailure.invalidMask }
    let format = CVPixelBufferGetPixelFormatType(mask)
    let stride: Int
    switch format {
    case kCVPixelFormatType_OneComponent8: stride = 1
    case kCVPixelFormatType_OneComponent32Float: stride = MemoryLayout<Float>.stride
    default: throw PhotoFailure.invalidMask
    }
    guard CVPixelBufferLockBaseAddress(mask, .readOnly) == kCVReturnSuccess else { throw PhotoFailure.invalidMask }
    defer { CVPixelBufferUnlockBaseAddress(mask, .readOnly) }
    guard let base = CVPixelBufferGetBaseAddress(mask),
          CVPixelBufferGetBytesPerRow(mask) >= width * stride else { throw PhotoFailure.invalidMask }
    var visible = false
    for y in 0..<height {
        let row = base.advanced(by: y * CVPixelBufferGetBytesPerRow(mask))
        for x in 0..<width {
            let value = stride == 1 ? row.load(fromByteOffset: x, as: UInt8.self)
                : alpha(row.load(fromByteOffset: x * stride, as: Float.self))
            destination[y * width + x] = value
            visible = visible || value != 0
        }
    }
    guard visible else { throw PhotoFailure.noForeground }
}

private func rgbaBuffer(_ input: UnsafePointer<UInt8>, width: Int, height: Int) throws -> CVPixelBuffer {
    var result: CVPixelBuffer?
    guard CVPixelBufferCreate(nil, width, height, kCVPixelFormatType_32BGRA, nil, &result) == kCVReturnSuccess,
          let result, CVPixelBufferLockBaseAddress(result, []) == kCVReturnSuccess else { throw PhotoFailure.invalidInput }
    defer { CVPixelBufferUnlockBaseAddress(result, []) }
    guard let base = CVPixelBufferGetBaseAddress(result), CVPixelBufferGetBytesPerRow(result) >= width * 4 else {
        throw PhotoFailure.invalidInput
    }
    for y in 0..<height {
        let row = base.advanced(by: y * CVPixelBufferGetBytesPerRow(result)).assumingMemoryBound(to: UInt8.self)
        for x in 0..<width {
            let source = input.advanced(by: (y * width + x) * 4)
            row[x * 4] = source[2]; row[x * 4 + 1] = source[1]
            row[x * 4 + 2] = source[0]; row[x * 4 + 3] = source[3]
        }
    }
    return result
}

@_cdecl("studio_photo_abi_version")
public func studioPhotoABIVersion() -> UInt32 { 1 }

@_cdecl("studio_photo_available")
public func studioPhotoAvailable() -> Bool {
    if #available(macOS 14.0, *) { return true }
    return false
}

// Status 0=success, 1=OS unavailable, 2=invalid input, 3=no subject, 4=Vision
// failure, 5=wrong thread. All pointers belong to the caller for this call only.
@_cdecl("studio_photo_remove_background")
public func studioPhotoRemoveBackground(_ input: UnsafePointer<UInt8>?, _ inputCount: Int,
    _ width: Int, _ height: Int, _ output: UnsafeMutablePointer<UInt8>?, _ outputCount: Int,
    _ error: UnsafeMutablePointer<CChar>?, _ errorCapacity: Int) -> Int32 {
    errorText("", error, errorCapacity)
    guard !Thread.isMainThread else {
        errorText("La rimozione dello sfondo deve essere eseguita nel processo di lavoro.", error, errorCapacity)
        return 5
    }
    guard #available(macOS 14.0, *) else {
        errorText("La rimozione automatica dello sfondo richiede macOS 14 o successivo. Puoi usare gli strumenti manuali.", error, errorCapacity)
        return 1
    }
    guard let input, let output, shape(width: width, height: height, inputCount: inputCount, outputCount: outputCount) else {
        errorText(PhotoFailure.invalidInput.message, error, errorCapacity)
        return 2
    }
    return autoreleasepool {
        do {
            let buffer = try rgbaBuffer(input, width: width, height: height)
            let handler = VNImageRequestHandler(cvPixelBuffer: buffer, orientation: .up, options: [:])
            let request = VNGenerateForegroundInstanceMaskRequest()
            // Let Vision select supported CPU/GPU/Neural Engine devices. All
            // processing is local and is not dispatched onto the main thread.
            try handler.perform([request])
            guard let observation = request.results?.first, !observation.allInstances.isEmpty else {
                throw PhotoFailure.noForeground
            }
            let mask = try observation.generateScaledMaskForImage(forInstances: observation.allInstances, from: handler)
            try copyMask(mask, width: width, height: height, destination: output)
            return 0
        } catch let failure as PhotoFailure {
            errorText(failure.message, error, errorCapacity)
            return failure.status
        } catch let failure as NSError {
            errorText(PhotoFailure.vision(failure.code).message, error, errorCapacity)
            return 4
        }
    }
}

// Deterministic native policy probe, no Vision model, photos, UI or credentials.
@_cdecl("studio_photo_policy_probe")
public func studioPhotoPolicyProbe() -> Bool {
    guard shape(width: 3, height: 2, inputCount: 24, outputCount: 6),
          !shape(width: 0, height: 2, inputCount: 0, outputCount: 0),
          !shape(width: Int.max, height: 1, inputCount: 4, outputCount: 1),
          !shape(width: 32_768, height: 32_768, inputCount: 0, outputCount: 0),
          alpha(-1) == 0, alpha(0.5) == 128, alpha(2) == 255, alpha(.nan) == 0 else { return false }
    var mask: CVPixelBuffer?
    guard CVPixelBufferCreate(nil, 3, 2, kCVPixelFormatType_OneComponent32Float, nil, &mask) == kCVReturnSuccess,
          let mask, CVPixelBufferLockBaseAddress(mask, []) == kCVReturnSuccess,
          let base = CVPixelBufferGetBaseAddress(mask) else { return false }
    let values: [[Float]] = [[0, 0.25, 0.5], [0.75, 1, .nan]]
    for y in 0..<2 {
        let row = base.advanced(by: y * CVPixelBufferGetBytesPerRow(mask)).assumingMemoryBound(to: Float.self)
        for x in 0..<3 { row[x] = values[y][x] }
    }
    CVPixelBufferUnlockBaseAddress(mask, [])
    var bytes = [UInt8](repeating: 0, count: 6)
    do {
        try bytes.withUnsafeMutableBufferPointer { try copyMask(mask, width: 3, height: 2, destination: $0.baseAddress!) }
        guard bytes == [0, 64, 128, 191, 255, 0] else { return false }
        do {
            try bytes.withUnsafeMutableBufferPointer { try copyMask(mask, width: 2, height: 3, destination: $0.baseAddress!) }
            return false
        } catch PhotoFailure.invalidMask { }
        return true
    } catch { return false }
}
