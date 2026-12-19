import AppKit

enum SelectionMode: String, CaseIterable {
    case smart = "Smart"
    case text = "Text"
    case rectangle = "Rectangle"
    case lasso = "Lasso"
    case eyedropper = "Color"
}

enum OverlayAction: String {
    case copyText = "Copy text"
    case copyImage = "Copy image"
    case saveImage = "Save PNG"
    case search = "Search"
    case translate = "Translate"
    case openEntityUrl = "Open link"
    case sendEntityEmail = "Email"
    case copyEntityColor = "Copy color"
    case openLink = "Open link (Code)"
    case copyWifiPassword = "Copy password"
    case copyWifiSsid = "Copy SSID"
    case copyQrContents = "Copy contents"
}

struct TextPosition: Comparable {
    let word: Int
    let character: Int

    static func < (left: TextPosition, right: TextPosition) -> Bool {
        left.word < right.word || (left.word == right.word && left.character < right.character)
    }
}

struct CharacterRange {
    let first: TextPosition
    let last: TextPosition

    init(_ first: TextPosition, _ last: TextPosition) {
        self.first = min(first, last)
        self.last = max(first, last)
    }
}

final class CaptureOverlay: NSWindow {
    let surface: CaptureSurface

    init(screen: NSScreen, image: CGImage,
         action: @escaping (OverlayAction, CaptureSurface) -> Void,
         close: @escaping () -> Void) {
        surface = CaptureSurface(frame: CGRect(origin: .zero, size: screen.frame.size), image: image)
        super.init(contentRect: screen.frame, styleMask: [.borderless], backing: .buffered, defer: false,
                   screen: screen)
        level = .screenSaver
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        isOpaque = true
        backgroundColor = .black
        hasShadow = false
        acceptsMouseMovedEvents = true
        contentView = surface
        surface.action = action
        surface.close = close
        makeKeyAndOrderFront(nil)
        makeFirstResponder(surface)
    }

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
}

final class CaptureSurface: NSView {
    private struct GridCell: Hashable { let x: Int; let y: Int }
    private static let gridSize: CGFloat = 96
    let image: CGImage
    private lazy var bitmapRep: NSBitmapImageRep? = NSBitmapImageRep(cgImage: image)

    var words: [OCRWord] = [] {
        didSet {
            focused = min(focused, max(0, words.count - 1))
            focusedCharacter = words.indices.contains(focused)
                ? min(focusedCharacter, max(1, words[focused].characters?.count ?? 0) - 1) : 0
            rebuildWordIndex()
            needsDisplay = true
        }
    }
    var ocrScanning = true {
        didSet {
            scanningLabel?.isHidden = !ocrScanning
            needsDisplay = true
        }
    }
    var mode: SelectionMode = .smart {
        didSet {
            updateToolbarHighlight()
            updateQrTargets()
            updateActionPanel()
        }
    }
    var selected = Set<Int>() { didSet { updateActionPanel(); needsDisplay = true } }
    var characterRange: CharacterRange? { didSet { updateActionPanel(); needsDisplay = true } }
    var selectionRect: CGRect? { didSet { updateActionPanel(); needsDisplay = true } }
    var lasso: [CGPoint] = [] { didSet { updateActionPanel(); needsDisplay = true } }
    var qrCodes: [ScreenQrCode] = [] { didSet { updateQrTargets() } }
    private(set) var selectedQr: ScreenQrCode? { didSet { updateQrPanel(); updateActionPanel(); needsDisplay = true } }
    private(set) var detectedEntities = DetectedEntities()
    var pickedColorText: String?

    var action: ((OverlayAction, CaptureSurface) -> Void)?
    var close: (() -> Void)?
    private var start: CGPoint?
    private var cursorPoint: CGPoint?
    private var focused = 0
    private var focusedCharacter = 0
    private var keyboardAnchor: TextPosition?
    private var wordCells: [GridCell: [Int]] = [:]
    private var undoSelection: (Set<Int>, CGRect?, [CGPoint], CharacterRange?, ScreenQrCode?)?

    private var toolbar: NSStackView!
    private var toolbarButtons: [(SelectionMode, NSButton)] = []
    private var scanningLabel: NSTextField!
    private var toolbarTop: NSLayoutConstraint!
    private var toolbarBottom: NSLayoutConstraint!

    private var actionPanel: NSStackView!
    private var qrPanel: NSStackView!
    private var qrHeader: NSTextField!
    private var qrPreview: NSTextView!
    private var qrButtonRow: NSStackView!

    init(frame: CGRect, image: CGImage) {
        self.image = image
        super.init(frame: frame)
        buildToolbar()
        buildActionPanel()
        buildQrPanel()
        updateToolbarHighlight()
    }

    required init?(coder: NSCoder) { fatalError("Use init(frame:image:)") }
    override var acceptsFirstResponder: Bool { true }
    override var isFlipped: Bool { false }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        for area in trackingAreas { removeTrackingArea(area) }
        addTrackingArea(NSTrackingArea(
            rect: bounds,
            options: [.mouseMoved, .activeAlways, .inVisibleRect],
            owner: self,
            userInfo: nil
        ))
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        rebuildWordIndex()
        if qrPanel != nil {
            updateQrTargets()
            updateQrPanel()
            updateActionPanel()
        }
    }

    private var imageSize: CGSize { CGSize(width: image.width, height: image.height) }

    private func rebuildWordIndex() {
        wordCells.removeAll(keepingCapacity: true)
        guard bounds.width > 0 && bounds.height > 0 else { return }
        for (index, word) in words.enumerated() {
            let rect = word.rect(in: bounds.size, imageSize: imageSize)
            let left = Int(floor((rect.minX - 30) / Self.gridSize))
            let right = Int(floor((rect.maxX + 30) / Self.gridSize))
            let bottom = Int(floor((rect.minY - 3) / Self.gridSize))
            let top = Int(floor((rect.maxY + 3) / Self.gridSize))
            for y in bottom...top {
                for x in left...right { wordCells[GridCell(x: x, y: y), default: []].append(index) }
            }
        }
    }

    private func styleGlassContainer(_ view: NSView, radius: CGFloat = 10) {
        view.wantsLayer = true
        view.layer?.backgroundColor = NSColor(calibratedRed: 0.08, green: 0.10, blue: 0.15, alpha: 0.90).cgColor
        view.layer?.borderColor = NSColor.white.withAlphaComponent(0.14).cgColor
        view.layer?.borderWidth = 1
        view.layer?.cornerRadius = radius
    }

    private func buildToolbar() {
        toolbar = NSStackView()
        toolbar.orientation = .horizontal
        toolbar.spacing = 6
        toolbar.edgeInsets = NSEdgeInsets(top: 6, left: 8, bottom: 6, right: 8)
        toolbar.translatesAutoresizingMaskIntoConstraints = false
        styleGlassContainer(toolbar, radius: 10)
        addSubview(toolbar)
        toolbarTop = toolbar.topAnchor.constraint(equalTo: topAnchor, constant: -14)
        toolbarBottom = toolbar.bottomAnchor.constraint(equalTo: bottomAnchor, constant: 14)
        NSLayoutConstraint.activate([
            toolbarTop,
            toolbar.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14),
            toolbar.heightAnchor.constraint(equalToConstant: 42),
        ])
        let modes: [(String, SelectionMode)] = [
            ("Smart (A)", .smart), ("Text (T)", .text),
            ("Rect (R)", .rectangle), ("Lasso (L)", .lasso), ("Color (E)", .eyedropper),
        ]
        toolbarButtons.removeAll()
        for (title, choice) in modes {
            let button = NSButton(title: title, target: self, action: #selector(changeMode(_:)))
            button.bezelStyle = .rounded
            button.tag = SelectionMode.allCases.firstIndex(of: choice) ?? 0
            toolbar.addArrangedSubview(button)
            toolbarButtons.append((choice, button))
        }
        let closeButton = NSButton(title: "Close", target: self, action: #selector(closeOverlay))
        closeButton.bezelStyle = .rounded
        toolbar.addArrangedSubview(closeButton)

        scanningLabel = NSTextField(labelWithString: "Scanning…")
        scanningLabel.font = .systemFont(ofSize: 11.5, weight: .medium)
        scanningLabel.textColor = NSColor(calibratedRed: 0.61, green: 0.78, blue: 1.0, alpha: 0.95)
        scanningLabel.isHidden = !ocrScanning
        toolbar.addArrangedSubview(scanningLabel)
    }

    private func updateToolbarHighlight() {
        for (choice, btn) in toolbarButtons {
            btn.contentTintColor = (choice == mode)
                ? NSColor(calibratedRed: 0.48, green: 0.72, blue: 1.0, alpha: 1.0)
                : nil
        }
    }

    private func buildActionPanel() {
        actionPanel = NSStackView()
        actionPanel.translatesAutoresizingMaskIntoConstraints = true
        actionPanel.orientation = .horizontal
        actionPanel.spacing = 6
        actionPanel.edgeInsets = NSEdgeInsets(top: 6, left: 8, bottom: 6, right: 8)
        styleGlassContainer(actionPanel, radius: 10)
        actionPanel.isHidden = true
        addSubview(actionPanel)
    }

    private func buildQrPanel() {
        qrHeader = NSTextField(labelWithString: "QR Code")
        qrHeader.font = .systemFont(ofSize: 11.5, weight: .semibold)
        qrHeader.textColor = NSColor(calibratedRed: 0.51, green: 0.83, blue: 1.0, alpha: 1.0)

        let scroll = NSTextView.scrollableTextView()
        scroll.hasVerticalScroller = true
        scroll.translatesAutoresizingMaskIntoConstraints = false
        qrPreview = scroll.documentView as? NSTextView
        qrPreview.isEditable = false
        qrPreview.isSelectable = true
        qrPreview.isRichText = false
        qrPreview.backgroundColor = NSColor(calibratedRed: 0.05, green: 0.07, blue: 0.11, alpha: 0.92)
        qrPreview.textColor = .white
        qrPreview.setAccessibilityLabel("QR code contents")

        qrButtonRow = NSStackView()
        qrButtonRow.orientation = .horizontal
        qrButtonRow.spacing = 6

        qrPanel = NSStackView(views: [qrHeader, scroll, qrButtonRow])
        qrPanel.translatesAutoresizingMaskIntoConstraints = true
        qrPanel.orientation = .vertical
        qrPanel.alignment = .leading
        qrPanel.spacing = 6
        qrPanel.edgeInsets = NSEdgeInsets(top: 8, left: 10, bottom: 8, right: 10)
        styleGlassContainer(qrPanel, radius: 10)
        qrPanel.isHidden = true
        addSubview(qrPanel)
        NSLayoutConstraint.activate([
            scroll.widthAnchor.constraint(equalTo: qrPanel.widthAnchor, constant: -20),
            scroll.heightAnchor.constraint(equalToConstant: 50),
        ])
    }

    private var selectionVisualRect: CGRect? {
        if let rect = selectionRect, rect.width > 2, rect.height > 2 { return rect }
        if mode == .lasso && lasso.count > 2 {
            let xs = lasso.map(\.x), ys = lasso.map(\.y)
            return CGRect(x: xs.min()!, y: ys.min()!, width: xs.max()! - xs.min()!, height: ys.max()! - ys.min()!)
        }
        if !selected.isEmpty {
            return selected.reduce(CGRect.null) { partial, idx in
                guard words.indices.contains(idx) else { return partial }
                return partial.union(selectedFragment(idx, word: words[idx]).rect)
            }
        }
        return nil
    }

    private func updateActionPanel() {
        guard actionPanel != nil else { return }
        guard selectedQr == nil, start == nil, let anchor = selectionVisualRect, !anchor.isNull else {
            actionPanel.isHidden = true
            return
        }
        let text = selectedText
        detectedEntities = DetectedEntities.detect(in: text)

        for view in actionPanel.arrangedSubviews {
            actionPanel.removeArrangedSubview(view)
            view.removeFromSuperview()
        }

        func addBtn(_ title: String, _ act: OverlayAction, enabled: Bool = true) {
            let btn = NSButton(title: title, target: self, action: #selector(performDynamicAction(_:)))
            btn.bezelStyle = .rounded
            btn.isEnabled = enabled
            btn.identifier = NSUserInterfaceItemIdentifier(act.rawValue)
            actionPanel.addArrangedSubview(btn)
        }

        if detectedEntities.url != nil { addBtn("Open link", .openEntityUrl) }
        if detectedEntities.email != nil { addBtn("Email", .sendEntityEmail) }
        if let col = detectedEntities.color { addBtn(col.hex, .copyEntityColor) }

        let hasText = !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        addBtn("Search", .search, enabled: hasText)
        addBtn("Translate", .translate, enabled: hasText)
        addBtn("Copy text", .copyText, enabled: hasText)
        addBtn("Copy image", .copyImage, enabled: selectedImage != nil)
        addBtn("Save", .saveImage, enabled: selectedImage != nil)

        actionPanel.layoutSubtreeIfNeeded()
        let size = actionPanel.fittingSize
        let width = min(max(240, size.width), bounds.width - 20)
        let height: CGFloat = 44
        let below = anchor.minY - height - 10
        let proposedY = below >= bounds.minY + 10 ? below : anchor.maxY + 10
        let x = min(max(anchor.midX - width / 2, bounds.minX + 10), bounds.maxX - width - 10)
        let y = min(max(proposedY, bounds.minY + 10), bounds.maxY - height - 10)
        actionPanel.frame = CGRect(x: x, y: y, width: width, height: height)
        actionPanel.isHidden = false
    }

    private func updateQrTargets() {
        guard toolbar != nil else { return }
        let width = toolbar.fittingSize.width
        let top = CGRect(x: 14, y: bounds.maxY - 56, width: width, height: 42)
        let bottom = CGRect(x: 14, y: bounds.minY + 14, width: width, height: 42)
        let targets = mode == .smart ? qrCodes.map { $0.rect(in: bounds) } : []
        let useBottom = targets.contains { $0.intersects(top) } && !targets.contains { $0.intersects(bottom) }
        if useBottom {
            toolbarTop.isActive = false
            toolbarBottom.isActive = true
        } else {
            toolbarBottom.isActive = false
            toolbarTop.isActive = true
        }
        window?.invalidateCursorRects(for: self)
        needsDisplay = true
    }

    private func updateQrPanel() {
        guard qrPanel != nil else { return }
        guard let code = selectedQr else { qrPanel.isHidden = true; return }
        let payload = code.parsedPayload
        qrHeader.stringValue = payload.headerBadge(format: code.formatName)
        qrPreview.string = payload.previewText
        qrPreview.scrollRangeToVisible(NSRange(location: 0, length: 0))

        for v in qrButtonRow.arrangedSubviews {
            qrButtonRow.removeArrangedSubview(v)
            v.removeFromSuperview()
        }
        func addQrBtn(_ title: String, _ act: OverlayAction) {
            let btn = NSButton(title: title, target: self, action: #selector(performDynamicAction(_:)))
            btn.bezelStyle = .rounded
            btn.identifier = NSUserInterfaceItemIdentifier(act.rawValue)
            qrButtonRow.addArrangedSubview(btn)
        }
        switch payload {
        case .webUrl: addQrBtn("Open link", .openLink)
        case .email: addQrBtn("Send email", .openLink)
        case .geo: addQrBtn("Open map", .openLink)
        case .wifi(_, let password, _):
            if !password.isEmpty { addQrBtn("Copy password", .copyWifiPassword) }
            addQrBtn("Copy SSID", .copyWifiSsid)
        case .vcard(_, let e?, _):
            if !e.isEmpty { addQrBtn("Send email", .openLink) }
        default: break
        }
        addQrBtn("Copy contents", .copyQrContents)

        let rect = code.rect(in: bounds)
        let width = max(1, min(440, bounds.width - 20))
        let height: CGFloat = 126
        let below = rect.minY - height - 12
        let proposedY = below >= bounds.minY + 10 ? below : rect.maxY + 12
        let x = min(max(rect.midX - width / 2, bounds.minX + 10), bounds.maxX - width - 10)
        let y = min(max(proposedY, bounds.minY + 10), bounds.maxY - height - 10)
        qrPanel.frame = CGRect(x: x, y: y, width: width, height: height)
        qrPanel.isHidden = false
    }

    override func resetCursorRects() {
        super.resetCursorRects()
        if mode == .smart {
            for code in qrCodes { addCursorRect(code.rect(in: bounds), cursor: .pointingHand) }
        }
    }

    @objc private func performDynamicAction(_ sender: NSButton) {
        guard let raw = sender.identifier?.rawValue, let choice = OverlayAction(rawValue: raw) else { return }
        action?(choice, self)
    }

    @objc private func changeMode(_ sender: NSButton) {
        mode = SelectionMode.allCases[sender.tag]
        selected.removeAll()
        characterRange = nil
        keyboardAnchor = nil
        selectionRect = nil
        lasso.removeAll()
        selectedQr = nil
    }

    @objc private func closeOverlay() { close?() }

    private func sampleColor(at viewPoint: CGPoint) -> DetectedColorInfo? {
        guard let rep = bitmapRep, bounds.width > 0, bounds.height > 0 else { return nil }
        let px = Int(round(viewPoint.x * CGFloat(rep.pixelsWide) / bounds.width)).clamped(to: 0...(rep.pixelsWide - 1))
        let py = Int(round((bounds.height - viewPoint.y) * CGFloat(rep.pixelsHigh) / bounds.height)).clamped(to: 0...(rep.pixelsHigh - 1))
        guard let col = rep.colorAt(x: px, y: py)?.usingColorSpace(.deviceRGB) else { return nil }
        return DetectedColorInfo(
            r: UInt8(round(col.redComponent * 255)),
            g: UInt8(round(col.greenComponent * 255)),
            b: UInt8(round(col.blueComponent * 255))
        )
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        let screenshot = NSImage(cgImage: image, size: bounds.size)
        screenshot.draw(in: bounds)
        NSColor(calibratedRed: 0.03, green: 0.05, blue: 0.09, alpha: 0.38).setFill()
        bounds.fill()

        // Bright unshaded selection cutout
        if let rect = selectionRect, selectedQr == nil {
            NSGraphicsContext.saveGraphicsState()
            NSBezierPath(rect: rect).addClip()
            screenshot.draw(in: bounds)
            NSGraphicsContext.restoreGraphicsState()
            let path = NSBezierPath(roundedRect: rect, xRadius: 3, yRadius: 3)
            NSColor(calibratedRed: 0.26, green: 0.54, blue: 1.0, alpha: 0.45).setStroke()
            path.lineWidth = 5
            path.stroke()
            NSColor.white.setStroke()
            path.lineWidth = 1.75
            path.stroke()
        }

        // Smooth Bezier lasso ink with glow
        if lasso.count > 1 {
            let path = NSBezierPath()
            path.move(to: lasso[0])
            if lasso.count == 2 {
                path.line(to: lasso[1])
            } else {
                for i in 1..<(lasso.count - 1) {
                    let mid = CGPoint(x: (lasso[i].x + lasso[i + 1].x) * 0.5, y: (lasso[i].y + lasso[i + 1].y) * 0.5)
                    path.curve(to: mid, controlPoint1: lasso[i], controlPoint2: lasso[i])
                }
                path.line(to: lasso.last!)
            }
            path.lineCapStyle = .round
            path.lineJoinStyle = .round
            NSColor(calibratedRed: 0.30, green: 0.60, blue: 1.0, alpha: 0.45).setStroke()
            path.lineWidth = 6.5
            path.stroke()
            NSColor.white.setStroke()
            path.lineWidth = 1.8
            path.stroke()
        }

        // Live Text-style rounded translucent pills
        for index in selected where words.indices.contains(index) {
            let word = words[index]
            let r = selectedFragment(index, word: word).rect.insetBy(dx: -2, dy: -1.5)
            let pill = NSBezierPath(roundedRect: r, xRadius: 4, yRadius: 4)
            NSColor(calibratedRed: 0.34, green: 0.62, blue: 1.0, alpha: 0.32).setFill()
            pill.fill()
            NSColor(calibratedRed: 0.60, green: 0.80, blue: 1.0, alpha: 0.90).setStroke()
            pill.lineWidth = 1.4
            pill.stroke()
        }

        // Smart mode barcodes & QR highlights
        if mode == .smart {
            for code in qrCodes {
                let r = code.rect(in: bounds)
                let outline = NSBezierPath(roundedRect: r, xRadius: 5, yRadius: 5)
                NSGraphicsContext.saveGraphicsState()
                outline.addClip()
                screenshot.draw(in: bounds)
                NSGraphicsContext.restoreGraphicsState()
                NSColor.black.withAlphaComponent(0.75).setStroke()
                outline.lineWidth = 5
                outline.stroke()
                (code == selectedQr ? NSColor.white : NSColor.systemCyan).setStroke()
                outline.lineWidth = 2
                outline.stroke()
            }
        }

        // Eyedropper magnifying loupe
        if mode == .eyedropper, let cur = cursorPoint, let col = sampleColor(at: cur) {
            let boxW: CGFloat = 148
            let boxH: CGFloat = 52
            var lx = cur.x + 18
            var ly = cur.y - boxH - 18
            if lx + boxW + 8 > bounds.maxX { lx = max(8, cur.x - boxW - 18) }
            if ly < 8 { ly = cur.y + 18 }
            let card = CGRect(x: lx, y: ly, width: boxW, height: boxH)
            let rr = NSBezierPath(roundedRect: card, xRadius: 10, yRadius: 10)
            NSColor(calibratedRed: 0.08, green: 0.10, blue: 0.15, alpha: 0.92).setFill()
            rr.fill()
            NSColor.white.withAlphaComponent(0.18).setStroke()
            rr.lineWidth = 1
            rr.stroke()

            let sw = CGRect(x: card.minX + 10, y: card.midY - 13, width: 26, height: 26)
            let swPath = NSBezierPath(roundedRect: sw, xRadius: 6, yRadius: 6)
            NSColor(calibratedRed: CGFloat(col.r) / 255, green: CGFloat(col.g) / 255, blue: CGFloat(col.b) / 255, alpha: 1).setFill()
            swPath.fill()
            NSColor.white.withAlphaComponent(0.75).setStroke()
            swPath.lineWidth = 1
            swPath.stroke()

            let hexAttr: [NSAttributedString.Key: Any] = [
                .font: NSFont.monospacedSystemFont(ofSize: 12.5, weight: .semibold),
                .foregroundColor: NSColor.white,
            ]
            let rgbAttr: [NSAttributedString.Key: Any] = [
                .font: NSFont.systemFont(ofSize: 10.5, weight: .regular),
                .foregroundColor: NSColor(calibratedWhite: 0.72, alpha: 1),
            ]
            (col.hex as NSString).draw(at: CGPoint(x: sw.maxX + 8, y: card.midY + 1), withAttributes: hexAttr)
            (col.rgbText as NSString).draw(at: CGPoint(x: sw.maxX + 8, y: card.minY + 8), withAttributes: rgbAttr)
        }
    }

    override func mouseMoved(with event: NSEvent) {
        cursorPoint = convert(event.locationInWindow, from: nil)
        if mode == .eyedropper { needsDisplay = true }
    }

    override func rightMouseUp(with event: NSEvent) {
        if !selected.isEmpty || selectionRect != nil || !lasso.isEmpty || selectedQr != nil {
            selected.removeAll(); selectionRect = nil; lasso.removeAll(); characterRange = nil; selectedQr = nil
        } else {
            close?()
        }
    }

    override func mouseDown(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        if toolbar.frame.contains(point)
            || (!actionPanel.isHidden && actionPanel.frame.contains(point))
            || (!qrPanel.isHidden && qrPanel.frame.contains(point)) {
            return
        }
        window?.makeFirstResponder(self)
        if mode == .eyedropper {
            if let col = sampleColor(at: point) {
                pickedColorText = event.modifierFlags.contains(.shift) ? col.rgbText : col.hex
                action?(.copyEntityColor, self)
            }
            return
        }
        rememberSelection()
        selectedQr = nil
        start = point
        characterRange = nil
        keyboardAnchor = nil
        selectionRect = nil
        lasso = mode == .lasso ? [point] : []
        actionPanel.isHidden = true
    }

    override func mouseDragged(with event: NSEvent) {
        guard let start else { return }
        let point = convert(event.locationInWindow, from: nil)
        cursorPoint = point
        if mode == .lasso {
            lasso.append(point)
        } else if (mode == .smart || mode == .text) && selectText(from: start, to: point, moved: true) {
            selectionRect = nil
        } else {
            selectionRect = CGRect(x: min(start.x, point.x), y: min(start.y, point.y),
                                   width: abs(start.x - point.x), height: abs(start.y - point.y))
        }
    }

    override func mouseUp(with event: NSEvent) {
        guard let start else { return }
        self.start = nil
        let end = convert(event.locationInWindow, from: nil)
        let quickCopy = UserDefaults.standard.bool(forKey: "quickCopyOnRelease") || event.modifierFlags.contains(.shift)
        if mode == .lasso {
            lasso.append(end)
            selected = Set(words.indices.filter { pointInLasso(center(of: words[$0])) })
            updateActionPanel()
            if quickCopy { action?(selectedText.isEmpty ? .copyImage : .copyText, self) }
            return
        }
        let rect = CGRect(x: min(start.x, end.x), y: min(start.y, end.y),
                          width: abs(start.x - end.x), height: abs(start.y - end.y))
        if rect.width <= 3, rect.height <= 3, selectQr(at: start) { return }
        if mode == .rectangle {
            selectionRect = rect.width > 3 && rect.height > 3 ? rect : nil
            selected = Set(words.indices.filter { rect.contains(center(of: words[$0])) })
        } else if selectText(from: start, to: end, moved: rect.width > 3 || rect.height > 3) {
            selectionRect = nil
        } else if rect.width <= 3 && rect.height <= 3 {
            selected.removeAll()
            selectionRect = nil
        } else {
            characterRange = nil
            selected = Set(words.indices.filter { rect.contains(center(of: words[$0])) })
            if mode == .text || !selected.isEmpty { selectionRect = nil }
        }
        updateActionPanel()
        if quickCopy, selectionVisualRect != nil {
            action?(selectedText.isEmpty ? .copyImage : .copyText, self)
        }
    }

    private func rememberSelection() {
        undoSelection = (selected, selectionRect, lasso, characterRange, selectedQr)
    }

    @discardableResult
    func selectQr(at point: CGPoint) -> Bool {
        guard mode == .smart, let code = qrCodes.first(where: { $0.rect(in: bounds).contains(point) }) else { return false }
        selectQr(code)
        return true
    }

    private func selectQr(_ code: ScreenQrCode) {
        selected.removeAll()
        characterRange = nil
        keyboardAnchor = nil
        selectionRect = nil
        lasso.removeAll()
        selectedQr = code
    }

    @discardableResult
    func selectText(from start: CGPoint, to end: CGPoint, moved: Bool) -> Bool {
        guard let firstWord = word(at: start) else { return false }
        let lastWord: Int
        if moved {
            guard let found = word(at: end, extended: true) else { return false }
            lastWord = found
        } else {
            lastWord = firstWord
        }
        selected = Set(min(firstWord, lastWord)...max(firstWord, lastWord))
        focused = lastWord
        if mode == .text {
            let first = TextPosition(word: firstWord, character: character(at: start, in: firstWord))
            let last = TextPosition(word: lastWord, character: character(at: moved ? end : start, in: lastWord))
            characterRange = CharacterRange(first, last)
            focusedCharacter = last.character
            keyboardAnchor = first
        } else {
            characterRange = nil
            focusedCharacter = 0
            keyboardAnchor = nil
        }
        return true
    }

    private func word(at point: CGPoint, extended: Bool = false) -> Int? {
        var best: (index: Int, distance: CGFloat, center: CGFloat)?
        let cell = GridCell(x: Int(floor(point.x / Self.gridSize)),
                            y: Int(floor(point.y / Self.gridSize)))
        for index in wordCells[cell] ?? [] {
            let word = words[index]
            let rect = word.rect(in: bounds.size, imageSize: imageSize)
            let dx = max(0, max(rect.minX - point.x, point.x - rect.maxX))
            let dy = max(0, max(rect.minY - point.y, point.y - rect.maxY))
            let padding = extended ? max(8, min(30, rect.height * 0.75)) : 3
            guard dx <= padding && dy <= 3 else { continue }
            let distance = dx * dx + dy * dy
            let cx = point.x - rect.midX
            let cy = point.y - rect.midY
            let center = cx * cx + cy * cy
            if let old = best, old.distance < distance || (old.distance == distance && old.center <= center) {
                continue
            }
            best = (index, distance, center)
        }
        return best?.index
    }

    private func character(at point: CGPoint, in word: Int) -> Int {
        guard let characters = words[word].characters, !characters.isEmpty else { return 0 }
        return characters.indices.min { first, last in
            let a = characters[first].rect(in: bounds.size, imageSize: imageSize)
            let b = characters[last].rect(in: bounds.size, imageSize: imageSize)
            let ax = point.x - a.midX, ay = point.y - a.midY
            let bx = point.x - b.midX, by = point.y - b.midY
            return ax * ax + ay * ay < bx * bx + by * by
        } ?? 0
    }

    private func selectedFragment(_ index: Int, word: OCRWord) -> (text: String, rect: CGRect) {
        let full = (word.text, word.rect(in: bounds.size, imageSize: imageSize))
        guard let range = characterRange, index >= range.first.word, index <= range.last.word,
              let characters = word.characters, !characters.isEmpty else { return full }
        let first = index == range.first.word ? range.first.character : 0
        let last = index == range.last.word ? range.last.character : characters.count - 1
        guard first >= 0, last < characters.count, first <= last else { return full }
        let parts = characters[first...last]
        return (parts.map(\.text).joined(), parts.reduce(CGRect.null) {
            $0.union($1.rect(in: bounds.size, imageSize: imageSize))
        })
    }

    private func center(of word: OCRWord) -> CGPoint {
        let rect = word.rect(in: bounds.size, imageSize: imageSize)
        return CGPoint(x: rect.midX, y: rect.midY)
    }

    private func pointInLasso(_ point: CGPoint) -> Bool {
        guard lasso.count > 2 else { return false }
        var inside = false
        var previous = lasso.last!
        for current in lasso {
            if (current.y > point.y) != (previous.y > point.y) &&
                point.x < (previous.x - current.x) * (point.y - current.y) /
                    (previous.y - current.y) + current.x {
                inside.toggle()
            }
            previous = current
        }
        return inside
    }

    var selectedText: String {
        var lines: [String] = []
        var previous: [Int]?
        var previousText: String?
        for index in selected.sorted() {
            let word = words[index]
            let text = selectedFragment(index, word: word).text
            if previous == word.line, !lines.isEmpty {
                let space = word.spaceBefore ?? !(previousText.map { endsInCJK($0) } == true && startsWithCJK(text))
                lines[lines.count - 1] += (space ? " " : "") + text
            } else {
                lines.append(text)
            }
            previous = word.line
            previousText = text
        }
        return lines.joined(separator: "\n")
    }

    private func isCJK(_ scalar: Unicode.Scalar) -> Bool {
        let value = scalar.value
        return (0x2E80...0x9FFF).contains(value) || (0xAC00...0xD7AF).contains(value)
            || (0xF900...0xFAFF).contains(value) || (0x3040...0x30FF).contains(value)
    }

    private func endsInCJK(_ text: String) -> Bool {
        text.unicodeScalars.last.map(isCJK) ?? false
    }

    private func startsWithCJK(_ text: String) -> Bool {
        text.unicodeScalars.first.map(isCJK) ?? false
    }

    var selectedImage: NSImage? {
        let rect: CGRect
        if mode == .lasso && !lasso.isEmpty {
            let xs = lasso.map(\.x), ys = lasso.map(\.y)
            rect = CGRect(x: xs.min()!, y: ys.min()!, width: xs.max()! - xs.min()!,
                          height: ys.max()! - ys.min()!)
        } else if let selectionRect {
            rect = selectionRect
        } else if !selected.isEmpty {
            rect = selected.reduce(CGRect.null) { partial, index in
                partial.union(selectedFragment(index, word: words[index]).rect)
            }
        } else {
            return nil
        }
        guard rect.width > 1, rect.height > 1 else { return nil }
        let pixelRect = CGRect(x: rect.minX * imageSize.width / bounds.width,
                               y: (bounds.height - rect.maxY) * imageSize.height / bounds.height,
                               width: rect.width * imageSize.width / bounds.width,
                               height: rect.height * imageSize.height / bounds.height).integral
        guard let crop = image.cropping(to: pixelRect) else { return nil }
        let cropped = NSImage(cgImage: crop, size: pixelRect.size)
        guard mode == .lasso && lasso.count > 2 else { return cropped }
        let masked = NSImage(size: pixelRect.size)
        masked.lockFocus()
        let path = NSBezierPath()
        for (index, point) in lasso.enumerated() {
            let local = CGPoint(x: (point.x - rect.minX) * pixelRect.width / rect.width,
                                y: (point.y - rect.minY) * pixelRect.height / rect.height)
            if index == 0 { path.move(to: local) } else { path.line(to: local) }
        }
        path.close()
        path.addClip()
        cropped.draw(in: CGRect(origin: .zero, size: pixelRect.size))
        masked.unlockFocus()
        return masked
    }

    private func moveCharacter(_ position: TextPosition, step: Int) -> TextPosition {
        var word = position.word
        var character = position.character
        if step < 0 {
            if character > 0 { character -= 1 }
            else if word > 0 {
                word -= 1
                character = max(1, words[word].characters?.count ?? 0) - 1
            }
        } else if character + 1 < max(1, words[word].characters?.count ?? 0) {
            character += 1
        } else if word + 1 < words.count {
            word += 1
            character = 0
        }
        return TextPosition(word: word, character: character)
    }

    override func keyDown(with event: NSEvent) {
        let lower = event.charactersIgnoringModifiers?.lowercased()
        if event.modifierFlags.contains(.command) {
            if lower == "z" {
                if let previous = undoSelection {
                    selected = previous.0
                    selectionRect = previous.1
                    lasso = previous.2
                    characterRange = previous.3
                    selectedQr = previous.4
                    keyboardAnchor = nil
                }
                return
            }
            if lower == "c" {
                if selectedQr != nil { action?(.copyQrContents, self) }
                else if !selectedText.isEmpty { action?(.copyText, self) }
                else if selectedImage != nil { action?(.copyImage, self) }
                return
            }
            if lower == "s" {
                if selectedImage != nil { action?(.saveImage, self) }
                return
            }
        }
        switch lower {
        case "a": mode = .smart; keyboardAnchor = nil
        case "t": mode = .text; keyboardAnchor = nil
        case "r": mode = .rectangle
        case "l": mode = .lasso
        case "e": mode = .eyedropper
        case "q" where mode == .smart && !qrCodes.isEmpty && !event.modifierFlags.contains(.command):
            let index = selectedQr.flatMap { qrCodes.firstIndex(of: $0) } ?? -1
            rememberSelection()
            selectQr(qrCodes[(index + 1) % qrCodes.count])
        case "\u{1b}": close?()
        case "\u{7f}":
            selected.removeAll(); selectionRect = nil; lasso.removeAll(); characterRange = nil; keyboardAnchor = nil
            selectedQr = nil
        case "\r":
            if words.indices.contains(focused) {
                selectedQr = nil
                selected = [focused]
                if mode == .text {
                    let position = TextPosition(word: focused, character: focusedCharacter)
                    characterRange = CharacterRange(position, position)
                    keyboardAnchor = position
                } else { characterRange = nil }
            }
        default:
            if [123, 124, 125, 126].contains(event.keyCode), !words.isEmpty {
                let step = event.keyCode == 123 || event.keyCode == 126 ? -1 : 1
                let old = TextPosition(word: focused, character: focusedCharacter)
                let next: TextPosition
                if mode == .text && (event.keyCode == 123 || event.keyCode == 124) {
                    next = moveCharacter(old, step: step)
                } else {
                    let index = min(max(0, focused + step), words.count - 1)
                    next = TextPosition(word: index, character: min(focusedCharacter,
                        max(1, words[index].characters?.count ?? 0) - 1))
                }
                rememberSelection()
                selectedQr = nil
                focused = next.word
                focusedCharacter = next.character
                if mode == .text {
                    if event.modifierFlags.contains(.shift) {
                        if keyboardAnchor == nil { keyboardAnchor = old }
                    } else { keyboardAnchor = nil }
                    let range = CharacterRange(keyboardAnchor ?? next, next)
                    characterRange = range
                    selected = Set(range.first.word...range.last.word)
                } else {
                    characterRange = nil
                    keyboardAnchor = nil
                    selected = [focused]
                }
                selectionRect = nil
            } else {
                super.keyDown(with: event)
            }
        }
    }
}

private extension Int {
    func clamped(to range: ClosedRange<Int>) -> Int {
        Swift.min(Swift.max(self, range.lowerBound), range.upperBound)
    }
}
