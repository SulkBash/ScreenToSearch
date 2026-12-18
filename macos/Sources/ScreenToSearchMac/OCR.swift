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
    let words: [OCRWord]?
    let error: String?
}

/// Keeps the Python/ONNX helper warm across captures so warm requests skip the 2-4 s cold start,
/// while the helper exits on its own after 60 s of inactivity to reclaim all model memory.
private final class PersistentOcrWorker: @unchecked Sendable {
    private let lock = NSLock()
    private var process: Process?
    private var stdinHandle: FileHandle?
    private var stdoutHandle: FileHandle?
    private var readBuffer = Data()

    func recognize(imagePath: String) throws -> [OCRWord] {
        lock.lock()
        defer { lock.unlock() }
        do {
            return try sendRequest(imagePath: imagePath)
        } catch {
            // If the worker exited on its idle timeout between captures, restart once cleanly.
            stopLocked()
            return try sendRequest(imagePath: imagePath)
        }
    }

    private func sendRequest(imagePath: String) throws -> [OCRWord] {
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
        guard let line = readLineLocked(from: stdout) else {
            throw NSError(domain: "ScreenToSearch", code: 3,
                          userInfo: [NSLocalizedDescriptionKey: "OCR worker exited unexpectedly."])
        }
        let response = try JSONDecoder().decode(WorkerResponse.self, from: line)
        if let message = response.error {
            throw NSError(domain: "ScreenToSearch", code: 4,
                          userInfo: [NSLocalizedDescriptionKey: message])
        }
        return response.words ?? []
    }

    private func ensureStartedLocked() throws {
        if let existing = process, existing.isRunning {
            return
        }
        stopLocked()
        let proc = Process()
        let packaged = OCRBridge.resources.appendingPathComponent("OcrHelper/OcrHelper")
        if FileManager.default.isExecutableFile(atPath: packaged.path) {
            proc.executableURL = packaged
            proc.arguments = ["--serve"]
        } else {
            proc.executableURL = URL(fileURLWithPath: "/usr/bin/env")
            let python = ProcessInfo.processInfo.environment["SCREEN_TO_SEARCH_PYTHON"] ?? "python3"
            proc.arguments = [python, OCRBridge.resources.appendingPathComponent("ocr_helper.py").path, "--serve"]
        }
        var environment = ProcessInfo.processInfo.environment
        environment["PATH"] = "/opt/homebrew/bin:/usr/local/bin:" + (environment["PATH"] ?? "/usr/bin:/bin")
        environment["SCREEN_TO_SEARCH_MODEL_DIR"] = OCRBridge.resources.appendingPathComponent("models/v6").path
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

    static func recognize(_ image: CGImage) throws -> [OCRWord] {
        // Uncompressed BMP is 10-20x faster to write than PNG for 5K Retina captures and cv2 reads it directly.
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
