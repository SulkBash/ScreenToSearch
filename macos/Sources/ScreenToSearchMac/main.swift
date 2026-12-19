import AppKit
import CoreGraphics
import CoreImage
import ScreenCaptureKit
import ServiceManagement

private struct ShortcutChoice {
    let name: String
    let code: Int64
    let modifiers: CGEventFlags
}
private let shortcutKeys = [
    ShortcutChoice(name: "Control+Option+Space", code: 49,
                   modifiers: [.maskControl, .maskAlternate]),
    ShortcutChoice(name: "F8", code: 100, modifiers: []),
    ShortcutChoice(name: "F9", code: 101, modifiers: []),
    ShortcutChoice(name: "F10", code: 109, modifiers: []),
    ShortcutChoice(name: "Caps Lock", code: 57, modifiers: []),
]
private let languages: [(String, String)] = [("English", "en"), ("Spanish", "es"),
    ("French", "fr"), ("German", "de"), ("Portuguese", "pt"), ("Italian", "it"),
    ("Japanese", "ja"), ("Korean", "ko"), ("Chinese (Simplified)", "zh-CN"),
    ("Arabic", "ar"), ("Hindi", "hi"), ("Russian", "ru")]

@MainActor final class MacHost: NSObject, NSApplicationDelegate {
    private let status = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    private var eventTap: CFMachPort?
    private var eventSource: CFRunLoopSource?
    private var holdTask: DispatchWorkItem?
    private var overlays: [CaptureOverlay] = []
    private var capturing = false

    private var shortcut: ShortcutChoice {
        let name = UserDefaults.standard.string(forKey: "shortcut") ?? shortcutKeys[0].name
        return shortcutKeys.first(where: { $0.name == name }) ?? shortcutKeys[0]
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.accessory)
        status.button?.title = "◎"
        buildMenu()
        installKeyboardTap()
    }

    private func buildMenu() {
        let menu = NSMenu()
        let capture = NSMenuItem(title: "Capture now", action: #selector(captureNow), keyEquivalent: "")
        capture.target = self
        menu.addItem(capture)

        let shortcutItem = NSMenuItem(title: "Hold shortcut", action: nil, keyEquivalent: "")
        let shortcutMenu = NSMenu()
        for choice in shortcutKeys {
            let item = NSMenuItem(title: choice.name, action: #selector(selectShortcut(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = choice.name
            item.state = shortcut.name == choice.name ? .on : .off
            shortcutMenu.addItem(item)
        }
        shortcutItem.submenu = shortcutMenu
        menu.addItem(shortcutItem)

        let hold = NSMenuItem(title: "Hold duration", action: nil, keyEquivalent: "")
        let holdMenu = NSMenu()
        for milliseconds in [200, 350, 500, 750, 1000] {
            let item = NSMenuItem(title: "\(milliseconds) ms", action: #selector(selectDuration(_:)), keyEquivalent: "")
            item.target = self
            item.tag = milliseconds
            item.state = (UserDefaults.standard.integer(forKey: "holdMilliseconds") == 0 ? 350 :
                          UserDefaults.standard.integer(forKey: "holdMilliseconds")) == milliseconds ? .on : .off
            holdMenu.addItem(item)
        }
        hold.submenu = holdMenu
        menu.addItem(hold)

        let engine = NSMenuItem(title: "Search engine", action: nil, keyEquivalent: "")
        let engineMenu = NSMenu()
        for name in ["Google", "Bing", "DuckDuckGo"] {
            let item = NSMenuItem(title: name, action: #selector(selectEngine(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = name
            item.state = (UserDefaults.standard.string(forKey: "searchEngine") ?? "Google") == name ? .on : .off
            engineMenu.addItem(item)
        }
        engine.submenu = engineMenu
        menu.addItem(engine)
        let translation = NSMenuItem(title: "Translate to", action: nil, keyEquivalent: "")
        let translationMenu = NSMenu()
        for (name, code) in languages {
            let item = NSMenuItem(title: name, action: #selector(selectLanguage(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = code
            item.state = (UserDefaults.standard.string(forKey: "translationLanguage") ?? "en") == code ? .on : .off
            translationMenu.addItem(item)
        }
        translation.submenu = translationMenu
        menu.addItem(translation)
        let startup = NSMenuItem(title: "Start at login", action: #selector(toggleStartup(_:)), keyEquivalent: "")
        startup.target = self
        startup.state = SMAppService.mainApp.status == .enabled ? .on : .off
        menu.addItem(startup)
        let hwAccel = NSMenuItem(title: "Hardware acceleration (CoreML)", action: #selector(toggleHardwareAcceleration(_:)), keyEquivalent: "")
        hwAccel.target = self
        hwAccel.state = UserDefaults.standard.bool(forKey: "hardwareAcceleration") ? .on : .off
        menu.addItem(hwAccel)
        menu.addItem(.separator())
        let quit = NSMenuItem(title: "Quit", action: #selector(quitApp), keyEquivalent: "q")
        quit.target = self
        menu.addItem(quit)
        status.menu = menu
    }

    @objc private func selectShortcut(_ sender: NSMenuItem) {
        UserDefaults.standard.set(sender.representedObject as? String, forKey: "shortcut")
        buildMenu()
    }

    @objc private func selectDuration(_ sender: NSMenuItem) {
        UserDefaults.standard.set(sender.tag, forKey: "holdMilliseconds")
        buildMenu()
    }

    @objc private func selectEngine(_ sender: NSMenuItem) {
        UserDefaults.standard.set(sender.representedObject as? String, forKey: "searchEngine")
        buildMenu()
    }

    @objc private func selectLanguage(_ sender: NSMenuItem) {
        UserDefaults.standard.set(sender.representedObject as? String, forKey: "translationLanguage")
        buildMenu()
    }

    @objc private func toggleStartup(_ sender: NSMenuItem) {
        do {
            if SMAppService.mainApp.status == .enabled {
                try SMAppService.mainApp.unregister()
            } else {
                try SMAppService.mainApp.register()
            }
        } catch {
            showError("Start at login: \(error.localizedDescription)")
        }
        buildMenu()
    }

    @objc private func toggleHardwareAcceleration(_ sender: NSMenuItem) {
        let next = !UserDefaults.standard.bool(forKey: "hardwareAcceleration")
        UserDefaults.standard.set(next, forKey: "hardwareAcceleration")
        OCRBridge.resetWorker()
        buildMenu()
    }

    @objc private func quitApp() {
        dismissOverlays()
        NSApp.terminate(nil)
    }

    private func installKeyboardTap() {
        let mask = (CGEventMask(1) << CGEventType.keyDown.rawValue) |
                   (CGEventMask(1) << CGEventType.keyUp.rawValue) |
                   (CGEventMask(1) << CGEventType.flagsChanged.rawValue)
        eventTap = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap,
                                     options: .listenOnly, eventsOfInterest: mask,
                                     callback: { _, type, event, info in
            guard let info else { return Unmanaged.passUnretained(event) }
            let host = Unmanaged<MacHost>.fromOpaque(info).takeUnretainedValue()
            let code = event.getIntegerValueField(.keyboardEventKeycode)
            let flags = event.flags
            let pressed = type == .keyDown ||
                (type == .flagsChanged && flags.contains(.maskAlphaShift))
            DispatchQueue.main.async { host.keyboardEvent(type: type, code: code, flags: flags, pressed: pressed) }
            return Unmanaged.passUnretained(event)
        }, userInfo: Unmanaged.passUnretained(self).toOpaque())
        guard let eventTap else {
            _ = CGRequestListenEventAccess()
            showError("Allow Screen to Search in System Settings → Privacy & Security → Input Monitoring, then restart the app. You can use Capture now from the menu meanwhile.")
            return
        }
        eventSource = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, eventTap, 0)
        CFRunLoopAddSource(CFRunLoopGetMain(), eventSource, .commonModes)
        CGEvent.tapEnable(tap: eventTap, enable: true)
    }

    private func keyboardEvent(type: CGEventType, code: Int64, flags: CGEventFlags, pressed: Bool) {
        if type == .tapDisabledByTimeout, let eventTap {
            CGEvent.tapEnable(tap: eventTap, enable: true)
            return
        }
        if type == .flagsChanged, flags.intersection(shortcut.modifiers) != shortcut.modifiers {
            holdTask?.cancel()
            holdTask = nil
        }
        guard code == shortcut.code, type == .keyDown || type == .keyUp || type == .flagsChanged else { return }
        if pressed {
            guard flags.intersection(shortcut.modifiers) == shortcut.modifiers else { return }
            guard holdTask == nil else { return }
            let task = DispatchWorkItem { [weak self] in
                self?.holdTask = nil
                self?.captureNow()
            }
            holdTask = task
            let duration = UserDefaults.standard.integer(forKey: "holdMilliseconds")
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(duration == 0 ? 350 : duration), execute: task)
        } else {
            holdTask?.cancel()
            holdTask = nil
        }
    }

    @objc private func captureNow() {
        guard !capturing else { return }
        if !overlays.isEmpty { overlays.first?.makeKeyAndOrderFront(nil); return }
        capturing = true
        Task {
            do {
                let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
                var captures: [(NSScreen, CGImage)] = []
                for screen in NSScreen.screens {
                    guard let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber,
                          let display = content.displays.first(where: { $0.displayID == number.uint32Value }) else { continue }
                    let filter = SCContentFilter(display: display, excludingWindows: [])
                    let config = SCStreamConfiguration()
                    config.width = display.width
                    config.height = display.height
                    config.showsCursor = false
                    let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
                    captures.append((screen, image))
                }
                if captures.isEmpty { throw NSError(domain: "ScreenToSearch", code: 2,
                    userInfo: [NSLocalizedDescriptionKey: "No displays were available for capture."]) }
                // Prioritize the display containing the cursor first.
                let mouseLoc = NSEvent.mouseLocation
                captures.sort { a, b in
                    a.0.frame.contains(mouseLoc) && !b.0.frame.contains(mouseLoc)
                }
                var ocrJobs: [(CaptureOverlay, CGImage, CGPoint?)] = []
                for (screen, image) in captures {
                    let overlay = CaptureOverlay(screen: screen, image: image,
                                                 action: { [weak self] choice, surface in self?.perform(choice, on: surface) },
                                                 close: { [weak self] in self?.dismissOverlays() })
                    overlays.append(overlay)
                    let focusPoint: CGPoint? = screen.frame.contains(mouseLoc)
                        ? CGPoint(
                            x: (mouseLoc.x - screen.frame.minX) * CGFloat(image.width) / max(1, screen.frame.width),
                            y: (screen.frame.maxY - mouseLoc.y) * CGFloat(image.height) / max(1, screen.frame.height)
                        )
                        : nil
                    ocrJobs.append((overlay, image, focusPoint))
                    DispatchQueue.global(qos: .userInitiated).async { [weak overlay] in
                        do {
                            let codes = try ScreenQrScanner.recognize(image)
                            Task { @MainActor in
                                if let overlay, overlay.isVisible { overlay.surface.qrCodes = codes }
                            }
                        } catch {
                            NSLog("QR recognition unavailable: %@", error.localizedDescription)
                        }
                    }
                }
                // Run OCR in cursor-monitor-first order with Wave 0/Wave 1 partial streaming.
                DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                    for (overlay, image, focus) in ocrJobs {
                        do {
                            let words = try OCRBridge.recognize(image, focus: focus) { [weak overlay] partialWords in
                                Task { @MainActor in
                                    guard let overlay, overlay.isVisible else { return }
                                    let surface = overlay.surface
                                    if surface.selected.isEmpty && surface.characterRange == nil
                                        && surface.selectionRect == nil && surface.lasso.isEmpty {
                                        surface.words = partialWords
                                    }
                                }
                            }
                            Task { @MainActor [weak overlay] in
                                if let overlay, overlay.isVisible { overlay.surface.words = words }
                            }
                        } catch {
                            Task { @MainActor [weak self] in self?.showError("OCR: \(error.localizedDescription)") }
                        }
                    }
                }
            } catch {
                showError("Screen capture: \(error.localizedDescription). Allow Screen to Search in System Settings → Privacy & Security → Screen & System Audio Recording.")
            }
            capturing = false
        }
    }

    private func perform(_ action: OverlayAction, on surface: CaptureSurface) {
        switch action {
        case .openLink:
            guard let url = surface.selectedQr?.webURL else { showError("Select a QR code with a web link."); return }
            guard NSWorkspace.shared.open(url) else { showError("Could not open the web link."); return }
        case .copyQrContents:
            guard let code = surface.selectedQr else { showError("Select a QR code first."); return }
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(code.text, forType: .string)
        case .copyText:
            guard !surface.selectedText.isEmpty else { showError("Select text first."); return }
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(surface.selectedText, forType: .string)
        case .copyImage:
            guard let image = surface.selectedImage else { showError("Select an image area first."); return }
            NSPasteboard.general.clearContents()
            NSPasteboard.general.writeObjects([image])
        case .search, .translate:
            let text = surface.selectedText
            guard !text.isEmpty else { showError("Select text first."); return }
            var components: URLComponents
            if action == .translate {
                let language = UserDefaults.standard.string(forKey: "translationLanguage") ?? "en"
                components = URLComponents(string: "https://translate.google.com/")!
                components.queryItems = [URLQueryItem(name: "sl", value: "auto"),
                                         URLQueryItem(name: "tl", value: language),
                                         URLQueryItem(name: "text", value: text),
                                         URLQueryItem(name: "op", value: "translate")]
            } else {
                switch UserDefaults.standard.string(forKey: "searchEngine") ?? "Google" {
                case "Bing": components = URLComponents(string: "https://www.bing.com/search")!
                case "DuckDuckGo": components = URLComponents(string: "https://duckduckgo.com/")!
                default: components = URLComponents(string: "https://www.google.com/search")!
                }
                components.queryItems = [URLQueryItem(name: "q", value: text)]
            }
            if let url = components.url { NSWorkspace.shared.open(url) }
        }
        dismissOverlays()
    }

    private func dismissOverlays() {
        for overlay in overlays { overlay.orderOut(nil) }
        overlays.removeAll()
    }

    private func showError(_ message: String) {
        let alert = NSAlert()
        alert.messageText = "Screen to Search"
        alert.informativeText = message
        alert.alertStyle = .warning
        alert.runModal()
    }
}

if CommandLine.arguments.contains("--overlay-selftest") {
    MainActor.assumeIsolated {
        _ = NSApplication.shared
        guard let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 320, pixelsHigh: 200,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0),
            let image = bitmap.cgImage else { fatalError("Could not make test image") }
        let surface = CaptureSurface(frame: CGRect(x: 0, y: 0, width: 320, height: 200), image: image)
        surface.words = [OCRWord(text: "Hello", x: 10, y: 20, width: 50, height: 20, line: [0, 0, 0])]
        surface.selected = [0]
        precondition(surface.selectedText == "Hello", "Word selection failed")
        precondition(surface.selectedImage != nil, "Image crop failed")
        func word(_ text: String, x: Double, spaceBefore: Bool?) -> OCRWord {
            let characters = text.enumerated().map { index, char in
                OCRCharacter(text: String(char), x: x + Double(index) * 10, y: 20, width: 10, height: 20)
            }
            return OCRWord(text: text, x: x, y: 20, width: Double(characters.count) * 10,
                           height: 20, line: [0, 0, 0], spaceBefore: spaceBefore, characters: characters)
        }
        surface.words = [word("Hello", x: 10, spaceBefore: nil), word("world", x: 70, spaceBefore: true)]
        surface.mode = .smart
        precondition(surface.selectText(from: CGPoint(x: 25, y: 170), to: CGPoint(x: 95, y: 170), moved: true))
        precondition(surface.selectedText == "Hello world", "Smart drag must select whole words")
        precondition(surface.selectText(from: CGPoint(x: 95, y: 170), to: CGPoint(x: 25, y: 170), moved: true))
        precondition(surface.selectedText == "Hello world", "Reverse Smart drag must select whole words")
        surface.mode = .text
        precondition(surface.selectText(from: CGPoint(x: 25, y: 170), to: CGPoint(x: 95, y: 170), moved: true))
        precondition(surface.selectedText == "ello wor", "Text drag must select individual characters")
        precondition(surface.selectedImage != nil, "Character selection image crop failed")
        surface.words = [word("ID:", x: 10, spaceBefore: nil), word("123", x: 50, spaceBefore: false)]
        surface.mode = .smart
        precondition(surface.selectText(from: CGPoint(x: 15, y: 170), to: CGPoint(x: 75, y: 170), moved: true))
        precondition(surface.selectedText == "ID:123", "A joined label must retain its original spacing")
        surface.words = [OCRWord(text: "中", x: 10, y: 20, width: 20, height: 20, line: [0, 0, 0]),
                         OCRWord(text: "文", x: 30, y: 20, width: 20, height: 20, line: [0, 0, 0])]
        surface.selected = [0, 1]
        precondition(surface.selectedText == "中文", "CJK characters must not gain spaces")
        surface.mode = .lasso
        surface.lasso = [CGPoint(x: 5, y: 150), CGPoint(x: 75, y: 150),
                         CGPoint(x: 70, y: 185), CGPoint(x: 5, y: 185)]
        precondition(surface.selectedImage?.tiffRepresentation != nil, "Lasso image mask failed")

        let context = CGContext(data: nil, width: 720, height: 480, bitsPerComponent: 8,
                                bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
        context.setFillColor(CGColor(gray: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 720, height: 480))
        context.interpolationQuality = .none
        let ciContext = CIContext()
        let link = "https://example.com/screen-to-search"
        let text = "  Scan these words  "
        func drawQr(_ payload: String, at point: CGPoint) -> CGPoint {
            let filter = CIFilter(name: "CIQRCodeGenerator")!
            filter.setValue(Data(payload.utf8), forKey: "inputMessage")
            let code = filter.outputImage!
            let size = code.extent.size
            let rect = CGRect(x: point.x, y: point.y, width: 5 * size.width, height: 5 * size.height)
            context.draw(ciContext.createCGImage(code, from: code.extent)!, in: rect)
            return CGPoint(x: rect.midX / 2, y: rect.midY / 2)
        }
        let webPoint = drawQr(link, at: CGPoint(x: 30, y: 265))
        let textPoint = drawQr(text, at: CGPoint(x: 420, y: 55))
        let snapshot = context.makeImage()!
        let qrSurface = CaptureSurface(frame: CGRect(x: 0, y: 0, width: 360, height: 240), image: snapshot)
        qrSurface.qrCodes = try! ScreenQrScanner.recognize(snapshot)
        precondition(qrSurface.qrCodes.count == 2, "Vision must find both on-screen QR codes")
        precondition(qrSurface.selectQr(at: webPoint), "QR hit-testing must match the scaled screen position")
        precondition(qrSurface.selectedQr?.webURL?.absoluteString == link, "QR links must retain their destination")
        precondition(qrSurface.selectQr(at: textPoint), "Plain-text QR selection failed")
        precondition(qrSurface.selectedQr?.text == text && qrSurface.selectedQr?.webURL == nil,
                     "Plain-text QR contents must be preserved without a URL action")
        qrSurface.mode = .text
        precondition(!qrSurface.selectQr(at: webPoint), "QR targets must only be interactive in Smart mode")
        print("macOS overlay word selection, image crop, lasso mask, and Smart QR selection passed")
    }
} else if CommandLine.arguments.contains("--check") {
    let resources = OCRBridge.resources
    let required = ["OcrHelper/OcrHelper", "OcrHelper/libonnxruntime.dylib",
                    "models/v6/PP-OCRv6_det_small.onnx", "models/v6/PP-OCRv6_rec_small.onnx",
                    "models/v6/ppocrv6_small_dict.txt"]
    let missing = required.filter { !FileManager.default.fileExists(atPath: resources.appendingPathComponent($0).path) }
    if !missing.isEmpty {
        fputs("Missing macOS resources: \(missing.joined(separator: ", "))\n", stderr)
        exit(1)
    }
    print("Screen to Search macOS resources ready (native Rust OcrHelper + PP-OCRv6)")
} else {
    MainActor.assumeIsolated {
        let app = NSApplication.shared
        let host = MacHost()
        app.delegate = host
        app.run()
    }
}
