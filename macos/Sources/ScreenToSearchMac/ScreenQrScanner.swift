import CoreGraphics
import Foundation
import Vision

struct ScreenQrCode: Equatable {
    let text: String
    let normalizedBounds: CGRect

    var webURL: URL? {
        guard !text.contains("\\"), text.rangeOfCharacter(from: .whitespacesAndNewlines.union(.controlCharacters)) == nil,
              let url = URL(string: text, encodingInvalidCharacters: false),
              let scheme = url.scheme?.lowercased(), ["http", "https"].contains(scheme),
              let host = url.host, !host.isEmpty else { return nil }
        return url
    }

    func rect(in bounds: CGRect) -> CGRect {
        // Vision coordinates and this nonflipped overlay both use a lower-left origin.
        let rect = CGRect(x: bounds.minX + normalizedBounds.minX * bounds.width,
                          y: bounds.minY + normalizedBounds.minY * bounds.height,
                          width: normalizedBounds.width * bounds.width,
                          height: normalizedBounds.height * bounds.height)
        let padding = max(2, min(rect.width, rect.height) * 0.04)
        return rect.insetBy(dx: -padding, dy: -padding).intersection(bounds)
    }
}

enum ScreenQrScanner {
    static func recognize(_ image: CGImage) throws -> [ScreenQrCode] {
        let request = VNDetectBarcodesRequest()
        request.symbologies = [.qr]
        try VNImageRequestHandler(cgImage: image, options: [:]).perform([request])
        return (request.results ?? []).compactMap { observation -> ScreenQrCode? in
            guard let text = observation.payloadStringValue, !text.isEmpty,
                  !observation.boundingBox.isEmpty else { return nil }
            return ScreenQrCode(text: text, normalizedBounds: observation.boundingBox)
        }.sorted { left, right in
            left.normalizedBounds.midY == right.normalizedBounds.midY
                ? left.normalizedBounds.midX < right.normalizedBounds.midX
                : left.normalizedBounds.midY > right.normalizedBounds.midY
        }
    }
}
