import AppKit
import Foundation

struct OCRCharacter: Decodable {
    let text: String
    let x: Double
    let y: Double
    let width: Double
    let height: Double

    func rect(in size: CGSize, imageSize: CGSize) -> CGRect {
        CGRect(x: x * size.width / imageSize.width,
               y: size.height - (y + height) * size.height / imageSize.height,
               width: width * size.width / imageSize.width,
               height: height * size.height / imageSize.height)
    }
}

struct OCRWord: Decodable {
    let text: String
    let x: Double
    let y: Double
    let width: Double
    let height: Double
    let line: [Int]
    let spaceBefore: Bool?
    let characters: [OCRCharacter]?

    init(text: String, x: Double, y: Double, width: Double, height: Double,
         line: [Int], spaceBefore: Bool? = nil, characters: [OCRCharacter]? = nil) {
        self.text = text
        self.x = x
        self.y = y
        self.width = width
        self.height = height
        self.line = line
        self.spaceBefore = spaceBefore
        self.characters = characters
    }

    func rect(in size: CGSize, imageSize: CGSize) -> CGRect {
        CGRect(x: x * size.width / imageSize.width,
               y: size.height - (y + height) * size.height / imageSize.height,
               width: width * size.width / imageSize.width,
               height: height * size.height / imageSize.height)
    }
}

private struct WorkerResponse: Decodable {
    let partial: Bool?
    let words: [OCRWord]?
    let error: String?
}

/// Keeps the native Rust OcrHelper (or Python dev fallback) warm across captures so warm requests
/// skip cold start, while the helper exits on its own after 60 s of inactivity to reclaim all memory.
private final class PersistentOcrWorker: @unchecked Sendable {
    private let lock = NSLock()
    private var process: Process?
    private var stdinHandle: FileHandle?
    private var stdoutHandle: FileHandle?
    private var readBuffer = Data()
    private var usingNativeHelper = false

    func reset() {
        lock.lock()
        defer { lock.unlock() }
        stopLocked()
    }

    func helperURL() -> URL? {
        if let override = ProcessInfo.processInfo.environment["SCREEN_TO_SEARCH_OCR_HELPER"],
           FileManager.default.isExecutableFile(atPath: override) {
            return URL(fileURLWithPath: override)
        }
        let packaged = OCRBridge.resources.appendingPathComponent("OcrHelper/OcrHelper")
        return FileManager.default.isExecutableFile(atPath: packaged.path) ? packaged : nil
    }

    func isNativeHelperAvailable() -> Bool {
        helperURL() != nil
    }

    func recognizeRaw(bytes: Data, width: Int, height: Int, stride: Int,
                      focus: CGPoint?, onPartial: (([OCRWord]) -> Void)?) throws -> [OCRWord] {
        lock.lock()
        defer { lock.unlock() }
        do {
            return try sendRawRequestLocked(bytes: bytes, width: width, height: height, stride: stride,
                                            focus: focus, onPartial: onPartial)
        } catch {
            // If the worker exited on its idle timeout between captures, restart once cleanly.
            stopLocked()
            return try sendRawRequestLocked(bytes: bytes, width: width, height: height, stride: stride,
                                            focus: focus, onPartial: onPartial)
        }
    }

    func recognize(imagePath: String) throws -> [OCRWord] {
        lock.lock()
        defer { lock.unlock() }
        do {
            return try sendPathRequestLocked(imagePath: imagePath)
        } catch {
            stopLocked()
            return try sendPathRequestLocked(imagePath: imagePath)
        }
    }

    private func sendRawRequestLocked(bytes: Data, width: Int, height: Int, stride: Int,
                                      focus: CGPoint?, onPartial: (([OCRWord]) -> Void)?) throws -> [OCRWord] {
        try ensureStartedLocked()
        guard let stdin = stdinHandle, let stdout = stdoutHandle else {
            throw NSError(domain: "ScreenToSearch", code: 2,
                          userInfo: [NSLocalizedDescriptionKey: "OCR worker pipes unavailable."])
        }
        var header: [String: Any] = [
            "rawBytes": bytes.count,
            "width": width,
            "height": height,
            "stride": stride,
            "format": "bgra",
            "stream": onPartial != nil,
            "includeCharacters": true,
            "maxSide": 2048,
        ]
        if let fp = focus {
            header["focus"] = [Int(fp.x.rounded()), Int(fp.y.rounded())]
        }
        var payload = try JSONSerialization.data(withJSONObject: header)
        payload.append(0x0A)
        try stdin.write(contentsOf: payload)
        try stdin.write(contentsOf: bytes)
        return try readResponsesLocked(from: stdout, onPartial: onPartial)
    }

    private func sendPathRequestLocked(imagePath: String) throws -> [OCRWord] {
        try ensureStartedLocked()
        guard let stdin = stdinHandle, let stdout = stdoutHandle else {
            throw NSError(domain: "ScreenToSearch", code: 2,
                          userInfo: [NSLocalizedDescriptionKey: "OCR worker pipes unavailable."])
        }
        guard let request = (imagePath + "\n").data(using: .utf8) else {
            throw NSError(domain: "ScreenToSearch", code: 2,
                          userInfo: [NSLocalizedDescriptionKey: "Invalid image path."])
        }
        try stdin.write(contentsOf: request)
        return try readResponsesLocked(from: stdout, onPartial: nil)
    }

    private func readResponsesLocked(from stdout: FileHandle,
                                     onPartial: (([OCRWord]) -> Void)?) throws -> [OCRWord] {
        while true {
            guard let line = readLineLocked(from: stdout) else {
                throw NSError(domain: "ScreenToSearch", code: 3,
                              userInfo: [NSLocalizedDescriptionKey: "OCR worker exited unexpectedly."])
            }
            let response = try JSONDecoder().decode(WorkerResponse.self, from: line)
            if let message = response.error {
                throw NSError(domain: "ScreenToSearch", code: 4,
                              userInfo: [NSLocalizedDescriptionKey: message])
            }
            if response.partial == true {
                if let words = response.words, !words.isEmpty {
                    onPartial?(words)
                }
                continue
            }
            return response.words ?? []
        }
    }

    private func ensureStartedLocked() throws {
        if let existing = process, existing.isRunning {
            return
        }
        stopLocked()
        guard let helper = helperURL() else {
            throw NSError(domain: "ScreenToSearch", code: 2,
                          userInfo: [NSLocalizedDescriptionKey: "Bundled native OcrHelper binary is missing."])
        }
        let proc = Process()
        proc.executableURL = helper
        proc.arguments = ["--serve"]
        usingNativeHelper = true
        var environment = ProcessInfo.processInfo.environment
        environment["PATH"] = "/opt/homebrew/bin:/usr/local/bin:" + (environment["PATH"] ?? "/usr/bin:/bin")
        environment["SCREEN_TO_SEARCH_MODEL_DIR"] = OCRBridge.resources.appendingPathComponent("models/v6").path
        let hwAccel = UserDefaults.standard.bool(forKey: "hardwareAcceleration")
        environment["SCREEN_TO_SEARCH_HW_ACCEL"] = hwAccel ? "1" : "0"
        proc.environment = environment
        let inPipe = Pipe()
        let outPipe = Pipe()
        proc.standardInput = inPipe
        proc.standardOutput = outPipe
        proc.standardError = FileHandle.nullDevice
        try proc.run()
        process = proc
        stdinHandle = inPipe.fileHandleForWriting
        stdoutHandle = outPipe.fileHandleForReading
        readBuffer.removeAll(keepingCapacity: true)
    }

    private func readLineLocked(from handle: FileHandle) -> Data? {
        while true {
            if let newline = readBuffer.firstIndex(of: 0x0A) {
                let line = readBuffer.subdata(in: readBuffer.startIndex..<newline)
                readBuffer.removeSubrange(readBuffer.startIndex...newline)
                return line
            }
            let chunk = handle.availableData
            if chunk.isEmpty {
                return nil
            }
            readBuffer.append(chunk)
        }
    }

    private func stopLocked() {
        try? stdinHandle?.close()
        try? stdoutHandle?.close()
        if let proc = process, proc.isRunning {
            proc.terminate()
        }
        process = nil
        stdinHandle = nil
        stdoutHandle = nil
        usingNativeHelper = false
        readBuffer.removeAll(keepingCapacity: false)
    }
}

enum OCRBridge {
    private static let worker = PersistentOcrWorker()

    static var resources: URL {
        if let path = ProcessInfo.processInfo.environment["SCREEN_TO_SEARCH_RESOURCE_DIR"] {
            return URL(fileURLWithPath: path, isDirectory: true)
        }
        return Bundle.main.resourceURL ?? URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
    }

    static func resetWorker() {
        worker.reset()
    }

    /// Extracts raw BGRA8888 pixels directly in memory to avoid BMP encoding & disk I/O on Retina displays.
    private static func extractBgra(_ image: CGImage) -> (Data, Int, Int, Int)? {
        let width = image.width
        let height = image.height
        guard width > 0, height > 0 else { return nil }
        let stride = width * 4
        var data = Data(count: height * stride)
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let bitmapInfo = CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue
        let ok = data.withUnsafeMutableBytes { rawBuf -> Bool in
            guard let base = rawBuf.baseAddress else { return false }
            guard let ctx = CGContext(data: base, width: width, height: height, bitsPerComponent: 8,
                                      bytesPerRow: stride, space: colorSpace, bitmapInfo: bitmapInfo) else {
                return false
            }
            ctx.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        return ok ? (data, width, height, stride) : nil
    }

    static func recognize(_ image: CGImage, focus: CGPoint? = nil,
                          onPartial: (([OCRWord]) -> Void)? = nil) throws -> [OCRWord] {
        if worker.isNativeHelperAvailable(), let (bgra, width, height, stride) = extractBgra(image) {
            return try worker.recognizeRaw(bytes: bgra, width: width, height: height, stride: stride,
                                           focus: focus, onPartial: onPartial)
        }
        // Dev fallback when running without compiled Rust OcrHelper (Python ocr_helper.py).
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".bmp")
        defer { try? FileManager.default.removeItem(at: temp) }
        let bitmap = NSBitmapImageRep(cgImage: image)
        guard let encoded = bitmap.representation(using: .bmp, properties: [:])
                ?? bitmap.representation(using: .png, properties: [:]) else {
            throw NSError(domain: "ScreenToSearch", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: "Could not encode screenshot."])
        }
        try encoded.write(to: temp)
        return try worker.recognize(imagePath: temp.path)
    }
}
