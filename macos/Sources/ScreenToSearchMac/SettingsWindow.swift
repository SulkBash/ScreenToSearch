import AppKit
import ServiceManagement

struct MacShortcut: Codable, Equatable {
    var keyCode: Int64 // -1 = disabled
    var modifiersRaw: UInt64

    static let defaultBinding = MacShortcut(
        keyCode: 49,
        modifiersRaw: CGEventFlags([.maskControl, .maskAlternate]).rawValue
    )
    static let disabled = MacShortcut(keyCode: -1, modifiersRaw: 0)

    var isEnabled: Bool { keyCode >= 0 }
    var modifiers: CGEventFlags { CGEventFlags(rawValue: modifiersRaw) }

    var displayName: String {
        guard isEnabled else { return "No shortcut set" }
        var parts: [String] = []
        let m = modifiers
        if m.contains(.maskControl) { parts.append("Ctrl") }
        if m.contains(.maskAlternate) { parts.append("Opt") }
        if m.contains(.maskShift) { parts.append("Shift") }
        if m.contains(.maskCommand) { parts.append("Cmd") }
        parts.append(Self.keyName(for: keyCode))
        return parts.joined(separator: " + ")
    }

    static func keyName(for code: Int64) -> String {
        switch code {
        case 49: return "Space"
        case 57: return "Caps Lock"
        case 36: return "Return"
        case 48: return "Tab"
        case 51: return "Delete"
        case 122: return "F1"
        case 120: return "F2"
        case 99: return "F3"
        case 118: return "F4"
        case 96: return "F5"
        case 97: return "F6"
        case 98: return "F7"
        case 100: return "F8"
        case 101: return "F9"
        case 109: return "F10"
        case 103: return "F11"
        case 111: return "F12"
        case 0: return "A"
        case 11: return "B"
        case 8: return "C"
        case 2: return "D"
        case 14: return "E"
        case 3: return "F"
        case 5: return "G"
        case 4: return "H"
        case 34: return "I"
        case 38: return "J"
        case 40: return "K"
        case 37: return "L"
        case 46: return "M"
        case 45: return "N"
        case 31: return "O"
        case 35: return "P"
        case 12: return "Q"
        case 15: return "R"
        case 1: return "S"
        case 17: return "T"
        case 32: return "U"
        case 9: return "V"
        case 13: return "W"
        case 7: return "X"
        case 16: return "Y"
        case 6: return "Z"
        case 29: return "0"
        case 18: return "1"
        case 19: return "2"
        case 20: return "3"
        case 21: return "4"
        case 23: return "5"
        case 22: return "6"
        case 26: return "7"
        case 28: return "8"
        case 25: return "9"
        default: return "Key \(code)"
        }
    }

    static func load() -> MacShortcut {
        if let data = UserDefaults.standard.data(forKey: "customShortcut"),
           let decoded = try? JSONDecoder().decode(MacShortcut.self, from: data) {
            return decoded
        }
        if let legacy = UserDefaults.standard.string(forKey: "shortcut") {
            switch legacy {
            case "F8": return MacShortcut(keyCode: 100, modifiersRaw: 0)
            case "F9": return MacShortcut(keyCode: 101, modifiersRaw: 0)
            case "F10": return MacShortcut(keyCode: 109, modifiersRaw: 0)
            case "Caps Lock": return MacShortcut(keyCode: 57, modifiersRaw: 0)
            default: return .defaultBinding
            }
        }
        return .defaultBinding
    }

    func save() {
        if let data = try? JSONEncoder().encode(self) {
            UserDefaults.standard.set(data, forKey: "customShortcut")
        }
    }
}

@MainActor
final class MacSettingsWindow: NSWindow {
    var onSettingsChanged: (() -> Void)?
    var onTryCapture: (() -> Void)?
    var onCheckUpdates: (() -> Void)?

    private var recordButton: NSButton!
    private var removeButton: NSButton!
    private var statusLabel: NSTextField!
    private var holdSlider: NSSlider!
    private var holdValueLabel: NSTextField!
    private var enginePopup: NSPopUpButton!
    private var langPopup: NSPopUpButton!
    private var startupSwitch: NSSwitch!
    private var quickCopySwitch: NSSwitch!
    private var hwAccelSwitch: NSSwitch!
    private var updateButton: NSButton!

    private var recording = false
    private var keyMonitor: Any?

    private static let engines = ["Google", "Bing", "DuckDuckGo"]
    private static let languages: [(String, String)] = [
        ("English", "en"), ("Spanish", "es"), ("French", "fr"), ("German", "de"),
        ("Portuguese", "pt"), ("Italian", "it"), ("Japanese", "ja"), ("Korean", "ko"),
        ("Chinese (Simplified)", "zh-CN"), ("Arabic", "ar"), ("Hindi", "hi"), ("Russian", "ru"),
    ]

    init(showWelcome: Bool) {
        let height: CGFloat = showWelcome ? 500 : 438
        super.init(
            contentRect: NSRect(x: 0, y: 0, width: 660, height: height),
            styleMask: [.titled, .closable, .miniaturizable],
            backing: .buffered,
            defer: false
        )
        title = "Screen to Search — Settings"
        isReleasedWhenClosed = false
        appearance = NSAppearance(named: .darkAqua)
        backgroundColor = NSColor(calibratedRed: 0.055, green: 0.068, blue: 0.095, alpha: 1.0)
        center()
        buildUI(showWelcome: showWelcome)
        refreshState()
    }

    func setUpdateLabel(_ text: String) {
        updateButton.title = text
    }

    private func buildUI(showWelcome: Bool) {
        let root = NSView(frame: contentLayoutRect)
        root.translatesAutoresizingMaskIntoConstraints = false
        contentView = root

        let mainStack = NSStackView()
        mainStack.orientation = .vertical
        mainStack.spacing = 14
        mainStack.edgeInsets = NSEdgeInsets(top: 16, left: 20, bottom: 18, right: 20)
        mainStack.translatesAutoresizingMaskIntoConstraints = false
        root.addSubview(mainStack)
        NSLayoutConstraint.activate([
            mainStack.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            mainStack.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            mainStack.topAnchor.constraint(equalTo: root.topAnchor),
            mainStack.bottomAnchor.constraint(equalTo: root.bottomAnchor),
        ])

        // Header row with title + version/update button
        let header = NSStackView()
        header.orientation = .horizontal
        header.alignment = .centerY
        let titleLbl = makeLabel("Settings", size: 20, weight: .semibold, color: .white)
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "1.0.0"
        updateButton = NSButton(title: "v\(version) · Check updates", target: self, action: #selector(checkUpdatesClicked))
        updateButton.bezelStyle = .rounded
        header.addArrangedSubview(titleLbl)
        header.addArrangedSubview(NSView())
        header.addArrangedSubview(updateButton)
        mainStack.addArrangedSubview(header)

        // Optional first-run welcome banner
        if showWelcome {
            let banner = makeCard(
                bg: NSColor(calibratedRed: 0.10, green: 0.16, blue: 0.26, alpha: 1.0),
                border: NSColor(calibratedRed: 0.28, green: 0.46, blue: 0.77, alpha: 1.0)
            )
            let bStack = NSStackView()
            bStack.orientation = .horizontal
            bStack.alignment = .centerY
            bStack.spacing = 12
            bStack.edgeInsets = NSEdgeInsets(top: 10, left: 14, bottom: 10, right: 14)
            bStack.translatesAutoresizingMaskIntoConstraints = false
            banner.addSubview(bStack)
            NSLayoutConstraint.activate([
                bStack.leadingAnchor.constraint(equalTo: banner.leadingAnchor),
                bStack.trailingAnchor.constraint(equalTo: banner.trailingAnchor),
                bStack.topAnchor.constraint(equalTo: banner.topAnchor),
                bStack.bottomAnchor.constraint(equalTo: banner.bottomAnchor),
            ])
            let msg = makeLabel(
                "Ready in your menu bar! Hold \(MacShortcut.load().displayName) anywhere to select text, barcodes, cutouts, or colors.",
                size: 12.5, weight: .regular, color: NSColor(calibratedWhite: 0.88, alpha: 1)
            )
            msg.lineBreakMode = .byWordWrapping
            msg.maximumNumberOfLines = 2
            let tryBtn = NSButton(title: "Try Capture", target: self, action: #selector(tryCaptureClicked))
            tryBtn.bezelStyle = .rounded
            tryBtn.keyEquivalent = "\r"
            bStack.addArrangedSubview(msg)
            bStack.addArrangedSubview(tryBtn)
            mainStack.addArrangedSubview(banner)
        }

        // Two-column card row
        let cols = NSStackView()
        cols.orientation = .horizontal
        cols.distribution = .fillEqually
        cols.spacing = 14

        // --- Left Card: Activation ---
        let leftCard = makeCard()
        let leftStack = NSStackView()
        leftStack.orientation = .vertical
        leftStack.alignment = .leading
        leftStack.spacing = 10
        leftStack.edgeInsets = NSEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
        leftStack.translatesAutoresizingMaskIntoConstraints = false
        leftCard.addSubview(leftStack)
        pinEdges(leftStack, to: leftCard)

        leftStack.addArrangedSubview(makeLabel("Activation", size: 16, weight: .semibold, color: .white))

        let scHeader = NSStackView()
        scHeader.orientation = .horizontal
        scHeader.addArrangedSubview(makeLabel("Trigger shortcut", size: 12.5, weight: .semibold, color: NSColor(calibratedWhite: 0.82, alpha: 1)))
        scHeader.addArrangedSubview(NSView())
        removeButton = NSButton(title: "Remove", target: self, action: #selector(removeShortcut))
        removeButton.bezelStyle = .rounded
        removeButton.controlSize = .small
        scHeader.addArrangedSubview(removeButton)
        leftStack.addArrangedSubview(scHeader)
        scHeader.widthAnchor.constraint(equalTo: leftStack.widthAnchor, constant: -32).isActive = true

        recordButton = NSButton(title: "", target: self, action: #selector(toggleRecording))
        recordButton.bezelStyle = .rounded
        recordButton.controlSize = .large
        leftStack.addArrangedSubview(recordButton)
        recordButton.widthAnchor.constraint(equalTo: leftStack.widthAnchor, constant: -32).isActive = true

        statusLabel = makeLabel("Click to record any key or combination.", size: 11, weight: .regular, color: NSColor(calibratedWhite: 0.62, alpha: 1))
        leftStack.addArrangedSubview(statusLabel)

        let holdHeader = NSStackView()
        holdHeader.orientation = .horizontal
        holdHeader.addArrangedSubview(makeLabel("Hold duration", size: 12.5, weight: .semibold, color: NSColor(calibratedWhite: 0.82, alpha: 1)))
        holdHeader.addArrangedSubview(NSView())
        holdValueLabel = makeLabel("350 ms", size: 12, weight: .medium, color: NSColor(calibratedRed: 0.61, green: 0.76, blue: 1.0, alpha: 1))
        holdHeader.addArrangedSubview(holdValueLabel)
        leftStack.addArrangedSubview(holdHeader)
        holdHeader.widthAnchor.constraint(equalTo: leftStack.widthAnchor, constant: -32).isActive = true

        holdSlider = NSSlider(value: 350, minValue: 0, maxValue: 1000, target: self, action: #selector(holdChanged))
        holdSlider.numberOfTickMarks = 21
        holdSlider.allowsTickMarkValuesOnly = true
        leftStack.addArrangedSubview(holdSlider)
        holdSlider.widthAnchor.constraint(equalTo: leftStack.widthAnchor, constant: -32).isActive = true

        startupSwitch = NSSwitch()
        startupSwitch.target = self
        startupSwitch.action = #selector(startupToggled)
        leftStack.addArrangedSubview(makeToggleRow(toggle: startupSwitch, title: "Launch at login", subtitle: "Keep Screen to Search ready in menu bar"))

        // --- Right Card: Search & Capture ---
        let rightCard = makeCard()
        let rightStack = NSStackView()
        rightStack.orientation = .vertical
        rightStack.alignment = .leading
        rightStack.spacing = 10
        rightStack.edgeInsets = NSEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
        rightStack.translatesAutoresizingMaskIntoConstraints = false
        rightCard.addSubview(rightStack)
        pinEdges(rightStack, to: rightCard)

        rightStack.addArrangedSubview(makeLabel("Search & Capture", size: 16, weight: .semibold, color: .white))
        rightStack.addArrangedSubview(makeLabel("Local OCR (PP-OCRv6) + 1D/2D Vision barcodes", size: 11.5, weight: .regular, color: NSColor(calibratedWhite: 0.62, alpha: 1)))

        rightStack.addArrangedSubview(makeLabel("Search with", size: 12.5, weight: .semibold, color: NSColor(calibratedWhite: 0.82, alpha: 1)))
        enginePopup = NSPopUpButton()
        enginePopup.addItems(withTitles: Self.engines)
        enginePopup.target = self
        enginePopup.action = #selector(engineChanged)
        rightStack.addArrangedSubview(enginePopup)
        enginePopup.widthAnchor.constraint(equalTo: rightStack.widthAnchor, constant: -32).isActive = true

        rightStack.addArrangedSubview(makeLabel("Translate to", size: 12.5, weight: .semibold, color: NSColor(calibratedWhite: 0.82, alpha: 1)))
        langPopup = NSPopUpButton()
        for (name, _) in Self.languages { langPopup.addItem(withTitle: name) }
        langPopup.target = self
        langPopup.action = #selector(langChanged)
        rightStack.addArrangedSubview(langPopup)
        langPopup.widthAnchor.constraint(equalTo: rightStack.widthAnchor, constant: -32).isActive = true

        quickCopySwitch = NSSwitch()
        quickCopySwitch.target = self
        quickCopySwitch.action = #selector(quickCopyToggled)
        rightStack.addArrangedSubview(makeToggleRow(toggle: quickCopySwitch, title: "Quick-copy on release", subtitle: "Copy & close immediately on drag release"))

        hwAccelSwitch = NSSwitch()
        hwAccelSwitch.target = self
        hwAccelSwitch.action = #selector(hwAccelToggled)
        rightStack.addArrangedSubview(makeToggleRow(toggle: hwAccelSwitch, title: "CoreML acceleration", subtitle: "Use Apple Neural Engine when supported"))

        cols.addArrangedSubview(leftCard)
        cols.addArrangedSubview(rightCard)
        mainStack.addArrangedSubview(cols)
    }

    func refreshState() {
        let sc = MacShortcut.load()
        recordButton.title = recording ? "Press shortcut… (Esc cancels)" : (sc.isEnabled ? sc.displayName : "Set shortcut")
        removeButton.isEnabled = !recording && sc.isEnabled

        let hold = UserDefaults.standard.object(forKey: "holdMilliseconds") == nil
            ? 350
            : UserDefaults.standard.integer(forKey: "holdMilliseconds")
        holdSlider.integerValue = hold
        holdValueLabel.stringValue = hold == 0 ? "Instant (0 ms)" : "\(hold) ms"

        let engine = UserDefaults.standard.string(forKey: "searchEngine") ?? "Google"
        enginePopup.selectItem(withTitle: engine)

        let langCode = UserDefaults.standard.string(forKey: "translationLanguage") ?? "en"
        if let idx = Self.languages.firstIndex(where: { $0.1 == langCode }) {
            langPopup.selectItem(at: idx)
        }
        startupSwitch.state = SMAppService.mainApp.status == .enabled ? .on : .off
        quickCopySwitch.state = UserDefaults.standard.bool(forKey: "quickCopyOnRelease") ? .on : .off
        hwAccelSwitch.state = UserDefaults.standard.bool(forKey: "hardwareAcceleration") ? .on : .off
    }

    @objc private func toggleRecording() {
        if recording { stopRecording(save: nil); return }
        recording = true
        statusLabel.stringValue = "Press any key or modifier combo (or Caps Lock). Esc cancels."
        refreshState()
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .flagsChanged]) { [weak self] event in
            guard let self, self.recording else { return event }
            if event.type == .keyDown {
                if event.keyCode == 53 { // Esc
                    self.stopRecording(save: nil)
                    return nil
                }
                let mods = Self.cgModifiers(from: event.modifierFlags)
                let sc = MacShortcut(keyCode: Int64(event.keyCode), modifiersRaw: mods.rawValue)
                self.stopRecording(save: sc)
                return nil
            } else if event.type == .flagsChanged && event.keyCode == 57 {
                // Allow Caps Lock as a standalone shortcut
                let sc = MacShortcut(keyCode: 57, modifiersRaw: 0)
                self.stopRecording(save: sc)
                return nil
            }
            return event
        }
    }

    private func stopRecording(save: MacShortcut?) {
        recording = false
        if let monitor = keyMonitor {
            NSEvent.removeMonitor(monitor)
            keyMonitor = nil
        }
        if let sc = save {
            sc.save()
            onSettingsChanged?()
        }
        statusLabel.stringValue = "Click to record any key or combination."
        refreshState()
    }

    private static func cgModifiers(from flags: NSEvent.ModifierFlags) -> CGEventFlags {
        var out: CGEventFlags = []
        if flags.contains(.control) { out.insert(.maskControl) }
        if flags.contains(.option) { out.insert(.maskAlternate) }
        if flags.contains(.shift) { out.insert(.maskShift) }
        if flags.contains(.command) { out.insert(.maskCommand) }
        return out
    }

    @objc private func removeShortcut() {
        MacShortcut.disabled.save()
        onSettingsChanged?()
        refreshState()
    }

    @objc private func holdChanged() {
        let val = (holdSlider.integerValue / 50) * 50
        UserDefaults.standard.set(val, forKey: "holdMilliseconds")
        holdValueLabel.stringValue = val == 0 ? "Instant (0 ms)" : "\(val) ms"
        onSettingsChanged?()
    }

    @objc private func engineChanged() {
        if let name = enginePopup.titleOfSelectedItem {
            UserDefaults.standard.set(name, forKey: "searchEngine")
            onSettingsChanged?()
        }
    }

    @objc private func langChanged() {
        let idx = langPopup.indexOfSelectedItem
        if Self.languages.indices.contains(idx) {
            UserDefaults.standard.set(Self.languages[idx].1, forKey: "translationLanguage")
            onSettingsChanged?()
        }
    }

    @objc private func startupToggled() {
        do {
            if startupSwitch.state == .on {
                try SMAppService.mainApp.register()
            } else {
                try SMAppService.mainApp.unregister()
            }
        } catch {
            startupSwitch.state = SMAppService.mainApp.status == .enabled ? .on : .off
        }
        onSettingsChanged?()
    }

    @objc private func quickCopyToggled() {
        UserDefaults.standard.set(quickCopySwitch.state == .on, forKey: "quickCopyOnRelease")
        onSettingsChanged?()
    }

    @objc private func hwAccelToggled() {
        UserDefaults.standard.set(hwAccelSwitch.state == .on, forKey: "hardwareAcceleration")
        OCRBridge.resetWorker()
        onSettingsChanged?()
    }

    @objc private func tryCaptureClicked() {
        orderOut(nil)
        onTryCapture?()
    }

    @objc private func checkUpdatesClicked() {
        onCheckUpdates?()
    }

    private func makeCard(
        bg: NSColor = NSColor(calibratedRed: 0.085, green: 0.106, blue: 0.141, alpha: 1.0),
        border: NSColor = NSColor(calibratedRed: 0.16, green: 0.20, blue: 0.26, alpha: 1.0)
    ) -> NSView {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = bg.cgColor
        v.layer?.borderColor = border.cgColor
        v.layer?.borderWidth = 1
        v.layer?.cornerRadius = 12
        return v
    }

    private func makeLabel(_ text: String, size: CGFloat, weight: NSFont.Weight, color: NSColor) -> NSTextField {
        let lbl = NSTextField(labelWithString: text)
        lbl.font = .systemFont(ofSize: size, weight: weight)
        lbl.textColor = color
        return lbl
    }

    private func makeToggleRow(toggle: NSSwitch, title: String, subtitle: String) -> NSView {
        let row = NSStackView()
        row.orientation = .horizontal
        row.alignment = .centerY
        row.spacing = 10
        let labels = NSStackView()
        labels.orientation = .vertical
        labels.alignment = .leading
        labels.spacing = 2
        labels.addArrangedSubview(makeLabel(title, size: 12.5, weight: .semibold, color: NSColor(calibratedWhite: 0.88, alpha: 1)))
        labels.addArrangedSubview(makeLabel(subtitle, size: 11, weight: .regular, color: NSColor(calibratedWhite: 0.58, alpha: 1)))
        row.addArrangedSubview(toggle)
        row.addArrangedSubview(labels)
        return row
    }

    private func pinEdges(_ child: NSView, to parent: NSView) {
        NSLayoutConstraint.activate([
            child.leadingAnchor.constraint(equalTo: parent.leadingAnchor),
            child.trailingAnchor.constraint(equalTo: parent.trailingAnchor),
            child.topAnchor.constraint(equalTo: parent.topAnchor),
            child.bottomAnchor.constraint(equalTo: parent.bottomAnchor),
        ])
    }
}
