import CoreGraphics
import Foundation
import Vision

struct DetectedColorInfo: Equatable {
    let r: UInt8
    let g: UInt8
    let b: UInt8
    var hex: String { String(format: "#%02X%02X%02X", r, g, b) }
    var rgbText: String { "rgb(\(r), \(g), \(b))" }
}

struct DetectedEntities: Equatable {
    var url: URL?
    var email: String?
    var color: DetectedColorInfo?

    static func detect(in text: String) -> DetectedEntities {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return DetectedEntities() }
        var out = DetectedEntities()

        let trimSet = CharacterSet(charactersIn: "\"'`()[]{}<>,;!?")
        let tokens = trimmed.components(separatedBy: .whitespacesAndNewlines)

        // Email detection
        for raw in tokens {
            var tok = raw.trimmingCharacters(in: trimSet)
            if tok.hasSuffix(".") { tok.removeLast() }
            if tok.lowercased().hasPrefix("mailto:") { tok = String(tok.dropFirst(7)) }
            if let q = tok.firstIndex(of: "?") { tok = String(tok[..<q]) }
            let parts = tok.split(separator: "@", omittingEmptySubsequences: false)
            if parts.count == 2, !parts[0].isEmpty, parts[1].contains("."), !parts[1].hasPrefix("."), !parts[1].hasSuffix(".") {
                out.email = tok
                break
            }
        }

        // URL detection
        let knownTlds: Set<String> = [
            "com", "org", "net", "edu", "gov", "io", "dev", "app", "ai", "co", "me", "tv",
            "uk", "de", "fr", "jp", "ca", "au", "us", "eu", "nl", "es", "it", "br", "in",
            "kr", "cn", "gg", "xyz", "info", "tech", "cloud", "wiki", "rs", "sh", "to", "ly",
        ]
        for raw in tokens {
            var tok = raw.trimmingCharacters(in: trimSet)
            if tok.hasSuffix(".") { tok.removeLast() }
            guard !tok.isEmpty, !tok.contains("@") else { continue }
            let lower = tok.lowercased()
            if lower.hasPrefix("https://") || lower.hasPrefix("http://"), let u = URL(string: tok), u.host != nil {
                out.url = u
                break
            } else if tok.contains(".") {
                let host = tok.split(whereSeparator: { "/?#".contains($0) }).first.map(String.init) ?? ""
                let labels = host.split(separator: ".")
                if labels.count >= 2,
                   let tld = labels.last?.lowercased(),
                   labels.first?.lowercased() == "www" || knownTlds.contains(tld),
                   let u = URL(string: "https://\(tok)") {
                    out.url = u
                    break
                }
            }
        }

        // Hex color detection (#RRGGBB, #RRGGBBAA, #RGB)
        if let hexRegex = try? NSRegularExpression(pattern: #"(?<![A-Za-z0-9])#([0-9A-Fa-f]{6}|[0-9A-Fa-f]{8}|[0-9A-Fa-f]{3})(?![A-Za-z0-9])"#),
           let m = hexRegex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)),
           let r = Range(m.range(at: 1), in: trimmed) {
            let digits = String(trimmed[r])
            if digits.count >= 6,
               let rv = UInt8(digits.prefix(2), radix: 16),
               let gv = UInt8(digits.dropFirst(2).prefix(2), radix: 16),
               let bv = UInt8(digits.dropFirst(4).prefix(2), radix: 16) {
                out.color = DetectedColorInfo(r: rv, g: gv, b: bv)
            } else if digits.count == 3,
                      let rv = UInt8(digits.prefix(1), radix: 16),
                      let gv = UInt8(digits.dropFirst(1).prefix(1), radix: 16),
                      let bv = UInt8(digits.dropFirst(2).prefix(1), radix: 16) {
                out.color = DetectedColorInfo(r: rv * 17, g: gv * 17, b: bv * 17)
            }
        } else if let rgbRegex = try? NSRegularExpression(pattern: #"rgba?\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})"#, options: .caseInsensitive),
                  let m = rgbRegex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)),
                  let r1 = Range(m.range(at: 1), in: trimmed),
                  let r2 = Range(m.range(at: 2), in: trimmed),
                  let r3 = Range(m.range(at: 3), in: trimmed),
                  let rv = UInt8(trimmed[r1]), let gv = UInt8(trimmed[r2]), let bv = UInt8(trimmed[r3]) {
            out.color = DetectedColorInfo(r: rv, g: gv, b: bv)
        }

        return out
    }
}

enum ParsedCodePayload: Equatable {
    case webUrl(URL)
    case wifi(ssid: String, password: String, auth: String)
    case vcard(name: String, email: String?, phone: String?)
    case email(address: String, mailto: URL)
    case phone(String)
    case geo(lat: String, lon: String, mapsURL: URL)
    case otpAuth(label: String)
    case plainText(String)

    func headerBadge(format: String) -> String {
        switch self {
        case .webUrl: return "\(format) · Link"
        case .wifi: return "\(format) · Wi-Fi"
        case .vcard: return "\(format) · Contact"
        case .email: return "\(format) · Email"
        case .phone: return "\(format) · Phone"
        case .geo: return "\(format) · Location"
        case .otpAuth: return "\(format) · 2FA / OTP"
        case .plainText: return format
        }
    }

    var previewText: String {
        switch self {
        case .webUrl(let url): return url.absoluteString
        case .wifi(let ssid, let password, let auth):
            var parts = ["Network: \(ssid)"]
            if !auth.isEmpty && auth.lowercased() != "nopass" { parts.append("Security: \(auth)") }
            if !password.isEmpty { parts.append("Password: \(password)") }
            return parts.joined(separator: "  •  ")
        case .vcard(let name, let email, let phone):
            return [name, email, phone].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: "  •  ")
        case .email(let address, _): return address
        case .phone(let number): return "Phone: \(number)"
        case .geo(let lat, let lon, _): return "Coordinates: \(lat), \(lon)"
        case .otpAuth(let label): return label
        case .plainText(let text): return text
        }
    }

    var actionURL: URL? {
        switch self {
        case .webUrl(let u): return u
        case .email(_, let u): return u
        case .geo(_, _, let u): return u
        case .vcard(_, let e?, _): return URL(string: "mailto:\(e)")
        default: return nil
        }
    }
}

struct ScreenQrCode: Equatable {
    let text: String
    let normalizedBounds: CGRect
    let formatName: String

    init(text: String, normalizedBounds: CGRect, formatName: String = "QR Code") {
        self.text = text
        self.normalizedBounds = normalizedBounds
        self.formatName = formatName
    }

    var webURL: URL? {
        guard !text.contains("\\"), text.rangeOfCharacter(from: .whitespacesAndNewlines.union(.controlCharacters)) == nil,
              let url = URL(string: text, encodingInvalidCharacters: false),
              let scheme = url.scheme?.lowercased(), ["http", "https"].contains(scheme),
              let host = url.host, !host.isEmpty else { return nil }
        return url
    }

    var parsedPayload: ParsedCodePayload {
        if let url = webURL { return .webUrl(url) }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.uppercased().hasPrefix("WIFI:") {
            let body = String(trimmed.dropFirst(5))
            var ssid = "", password = "", auth = ""
            for field in body.split(separator: ";") {
                if let colon = field.firstIndex(of: ":") {
                    let k = field[..<colon].uppercased()
                    let v = String(field[field.index(after: colon)...]).replacingOccurrences(of: "\\;", with: ";").replacingOccurrences(of: "\\:", with: ":")
                    if k == "S" { ssid = v }
                    else if k == "P" { password = v }
                    else if k == "T" { auth = v }
                }
            }
            if !ssid.isEmpty { return .wifi(ssid: ssid, password: password, auth: auth) }
        }
        if trimmed.uppercased().hasPrefix("BEGIN:VCARD") {
            var name = ""
            var email: String?
            var phone: String?
            for line in trimmed.components(separatedBy: .newlines) {
                guard let colon = line.firstIndex(of: ":") else { continue }
                let key = line[..<colon].split(separator: ";").first?.uppercased() ?? ""
                let val = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
                if val.isEmpty { continue }
                if key == "FN" { name = val }
                else if key == "EMAIL", email == nil { email = val }
                else if key == "TEL", phone == nil { phone = val }
            }
            if !name.isEmpty || email != nil || phone != nil {
                return .vcard(name: name, email: email, phone: phone)
            }
        }
        if trimmed.lowercased().hasPrefix("mailto:"), let url = URL(string: trimmed) {
            let addr = String(trimmed.dropFirst(7)).split(separator: "?").first.map(String.init) ?? ""
            if addr.contains("@") { return .email(address: addr, mailto: url) }
        }
        if trimmed.lowercased().hasPrefix("tel:") {
            let num = String(trimmed.dropFirst(4)).trimmingCharacters(in: .whitespaces)
            if !num.isEmpty { return .phone(num) }
        }
        if trimmed.lowercased().hasPrefix("geo:") {
            let coords = String(trimmed.dropFirst(4)).split(whereSeparator: { "?;".contains($0) }).first.map(String.init) ?? ""
            let parts = coords.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
            if parts.count >= 2, Double(parts[0]) != nil, Double(parts[1]) != nil,
               let url = URL(string: "https://www.google.com/maps/search/?api=1&query=\(parts[0]),\(parts[1])") {
                return .geo(lat: parts[0], lon: parts[1], mapsURL: url)
            }
        }
        if trimmed.lowercased().hasPrefix("otpauth://") {
            let after = String(trimmed.dropFirst(10)).split(separator: "/").dropFirst().joined(separator: "/")
            let label = after.split(separator: "?").first.map(String.init)?.removingPercentEncoding ?? trimmed
            return .otpAuth(label: label)
        }
        return .plainText(text)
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
    private static func displayName(for symbology: VNBarcodeSymbology) -> String {
        switch symbology {
        case .qr: return "QR Code"
        case .dataMatrix: return "Data Matrix"
        case .aztec: return "Aztec"
        case .pdf417: return "PDF417"
        case .ean13: return "EAN-13"
        case .ean8: return "EAN-8"
        case .upce: return "UPC-E"
        case .code128: return "Code 128"
        case .code39: return "Code 39"
        case .code93: return "Code 93"
        case .itf14: return "ITF-14"
        default: return "Barcode"
        }
    }

    static func recognize(_ image: CGImage) throws -> [ScreenQrCode] {
        let request = VNDetectBarcodesRequest()
        request.symbologies = [.qr, .dataMatrix, .aztec, .pdf417, .ean13, .ean8, .upce, .code128, .code39, .code93, .itf14]
        try VNImageRequestHandler(cgImage: image, options: [:]).perform([request])
        return (request.results ?? []).compactMap { observation -> ScreenQrCode? in
            guard let text = observation.payloadStringValue, !text.isEmpty,
                  !observation.boundingBox.isEmpty else { return nil }
            return ScreenQrCode(
                text: text,
                normalizedBounds: observation.boundingBox,
                formatName: displayName(for: observation.symbology)
            )
        }.sorted { left, right in
            left.normalizedBounds.midY == right.normalizedBounds.midY
                ? left.normalizedBounds.midX < right.normalizedBounds.midX
                : left.normalizedBounds.midY > right.normalizedBounds.midY
        }
    }
}
