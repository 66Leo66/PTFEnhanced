import Metal
import QuartzCore
import UIKit

/// Hardware-accelerated Metal view rendering shared Rust `custom/client-ui` (`egui`) via `PFG1`.
///
/// Demand-driven `CADisplayLink` ticks at up to 120 Hz ProMotion while interacting or animating
/// and pauses completely when `egui` is idle (0% GPU/CPU cost).
@MainActor
final class EguiMetalView: UIView, UIKeyInput, UIGestureRecognizerDelegate {
    private static let packetMagic: UInt32 = 0x3147_4650
    private static let headerBytes = 28
    private static let vertexStride = 20

    var onActions: ((String) -> Void)?

    private let device: MTLDevice
    private let commandQueue: MTLCommandQueue
    private let pipelineState: MTLRenderPipelineState
    private let samplerState: MTLSamplerState
    private var textures: [UInt64: MTLTexture] = [:]

    private var displayLink: CADisplayLink?
    private var delayedWork: DispatchWorkItem?
    private var needsDraw = true
    private var lastWantsKeyboard = false
    private var lastInStream = false
    private(set) var sidebarOpen = false
    private var connectingOverlay = false
    private var primaryTouchId: ObjectIdentifier?

    override class var layerClass: AnyClass { CAMetalLayer.self }
    private var metalLayer: CAMetalLayer {
        // swiftlint:disable:next force_cast
        layer as! CAMetalLayer
    }

    init?(metalDevice: MTLDevice?) {
        guard let dev = metalDevice,
              let queue = dev.makeCommandQueue(),
              let lib = dev.makeDefaultLibrary(),
              let vs = lib.makeFunction(name: "egui_vertex"),
              let fs = lib.makeFunction(name: "egui_fragment")
        else { return nil }

        let vDesc = MTLVertexDescriptor()
        vDesc.attributes[0].format = .float2
        vDesc.attributes[0].offset = 0
        vDesc.attributes[0].bufferIndex = 0
        vDesc.attributes[1].format = .float2
        vDesc.attributes[1].offset = 8
        vDesc.attributes[1].bufferIndex = 0
        vDesc.attributes[2].format = .uchar4Normalized
        vDesc.attributes[2].offset = 16
        vDesc.attributes[2].bufferIndex = 0
        vDesc.layouts[0].stride = Self.vertexStride
        vDesc.layouts[0].stepFunction = .perVertex

        let pDesc = MTLRenderPipelineDescriptor()
        pDesc.vertexFunction = vs
        pDesc.fragmentFunction = fs
        pDesc.vertexDescriptor = vDesc
        pDesc.colorAttachments[0].pixelFormat = .bgra8Unorm
        pDesc.colorAttachments[0].isBlendingEnabled = true
        pDesc.colorAttachments[0].rgbBlendOperation = .add
        pDesc.colorAttachments[0].alphaBlendOperation = .add
        pDesc.colorAttachments[0].sourceRGBBlendFactor = .one
        pDesc.colorAttachments[0].destinationRGBBlendFactor = .oneMinusSourceAlpha
        pDesc.colorAttachments[0].sourceAlphaBlendFactor = .one
        pDesc.colorAttachments[0].destinationAlphaBlendFactor = .oneMinusSourceAlpha

        guard let pipeline = try? dev.makeRenderPipelineState(descriptor: pDesc) else { return nil }

        let sDesc = MTLSamplerDescriptor()
        sDesc.minFilter = .linear
        sDesc.magFilter = .linear
        sDesc.sAddressMode = .clampToEdge
        sDesc.tAddressMode = .clampToEdge
        guard let sampler = dev.makeSamplerState(descriptor: sDesc) else { return nil }

        self.device = dev
        self.commandQueue = queue
        self.pipelineState = pipeline
        self.samplerState = sampler
        super.init(frame: .zero)

        isOpaque = false
        backgroundColor = .clear
        isMultipleTouchEnabled = true

        metalLayer.device = dev
        metalLayer.pixelFormat = .bgra8Unorm
        metalLayer.isOpaque = false
        metalLayer.framebufferOnly = true
        metalLayer.colorspace = CGColorSpace(name: CGColorSpace.sRGB)

        let hover = UIHoverGestureRecognizer(target: self, action: #selector(handleHover(_:)))
        addGestureRecognizer(hover)

        let scroll = UIPanGestureRecognizer(target: self, action: #selector(handleScroll(_:)))
        scroll.allowedScrollTypesMask = .all
        scroll.minimumNumberOfTouches = 2
        scroll.maximumNumberOfTouches = 2
        scroll.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.indirectPointer.rawValue)]
        scroll.delegate = self
        addGestureRecognizer(scroll)

        pf_custom_ios_on_surface_created()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not from a nib") }

    deinit {
        displayLink?.invalidate()
        delayedWork?.cancel()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let scale = window?.screen.scale ?? UIScreen.main.scale
        metalLayer.contentsScale = scale
        let pxW = max(1, Int((bounds.width * scale).rounded()))
        let pxH = max(1, Int((bounds.height * scale).rounded()))
        let newSize = CGSize(width: pxW, height: pxH)
        if metalLayer.drawableSize != newSize {
            metalLayer.drawableSize = newSize
        }
        requestRedraw()
    }

    /// Arm the demand-driven `CADisplayLink` for the next vsync tick.
    func requestRedraw() {
        needsDraw = true
        delayedWork?.cancel()
        delayedWork = nil
        if displayLink == nil {
            let link = CADisplayLink(target: self, selector: #selector(onDisplayLink(_:)))
            if #available(iOS 15.0, *) {
                link.preferredFrameRateRange = CAFrameRateRange(minimum: 30, maximum: 120, preferred: 120)
            }
            link.add(to: .main, forMode: .common)
            displayLink = link
        }
        displayLink?.isPaused = false
    }

    func pauseRendering() {
        delayedWork?.cancel()
        delayedWork = nil
        displayLink?.isPaused = true
    }

    @objc private func onDisplayLink(_ link: CADisplayLink) {
        guard needsDraw else {
            link.isPaused = true
            return
        }
        needsDraw = false
        drawFrame()
    }

    private func scheduleRepaint(delayMs: Int32) {
        if delayMs == 0 {
            needsDraw = true
            displayLink?.isPaused = false
        } else if delayMs > 0 {
            displayLink?.isPaused = true
            delayedWork?.cancel()
            let work = DispatchWorkItem { [weak self] in
                self?.requestRedraw()
            }
            delayedWork = work
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(Int(delayMs)), execute: work)
        } else {
            // Idle: pause CADisplayLink completely for 0% GPU/CPU usage.
            displayLink?.isPaused = true
        }
    }

    // MARK: - Hit-Test Passthrough

    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
        guard bounds.contains(point) else { return false }
        let isMouse: Bool = {
            guard let event else { return lastInStream }
            guard event.type == .touches else {
                // Hover and gesture hit tests carry no touches, but they come from a pointer.
                return lastInStream
            }
            // Mouse clicks carry a non-empty buttonMask even before UIKit attaches active touches.
            if !event.buttonMask.isEmpty { return true }
            guard let touches = event.allTouches, !touches.isEmpty else { return false }
            return touches.contains { $0.type == .indirectPointer }
        }()
        return pf_custom_ios_overlay_consumes_pointer(Float(point.x), Float(point.y), isMouse)
    }

    // MARK: - Touch, Mouse Hover, Scroll & Hardware Keys

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: PF_CUSTOM_IOS_TOUCH_START)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: PF_CUSTOM_IOS_TOUCH_MOVE)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: PF_CUSTOM_IOS_TOUCH_END)
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: PF_CUSTOM_IOS_TOUCH_CANCEL)
    }

    private func forwardTouches(_ touches: Set<UITouch>, phase: Int32) {
        for touch in touches {
            let loc = touch.location(in: self)
            let oid = ObjectIdentifier(touch)
            let isIndirect = touch.type == .indirectPointer
            if isIndirect {
                if lastInStream && !sidebarOpen && !connectingOverlay {
                    continue
                }
                switch phase {
                case PF_CUSTOM_IOS_TOUCH_START:
                    pf_custom_ios_push_pointer_button(0, true, Float(loc.x), Float(loc.y))
                case PF_CUSTOM_IOS_TOUCH_MOVE:
                    pf_custom_ios_push_pointer_move(Float(loc.x), Float(loc.y))
                case PF_CUSTOM_IOS_TOUCH_END, PF_CUSTOM_IOS_TOUCH_CANCEL:
                    pf_custom_ios_push_pointer_button(0, false, Float(loc.x), Float(loc.y))
                default:
                    break
                }
                continue
            }

            if phase == PF_CUSTOM_IOS_TOUCH_START && primaryTouchId == nil {
                primaryTouchId = oid
            }
            let isPrimary = (primaryTouchId == oid)
            let tid = UInt64(bitPattern: Int64(Int(bitPattern: Unmanaged.passUnretained(touch).toOpaque())))
            pf_custom_ios_push_touch(tid, phase, isPrimary, Float(loc.x), Float(loc.y))
            if (phase == PF_CUSTOM_IOS_TOUCH_END || phase == PF_CUSTOM_IOS_TOUCH_CANCEL) && isPrimary {
                primaryTouchId = nil
            }
        }
        requestRedraw()
    }

    @objc private func handleHover(_ g: UIHoverGestureRecognizer) {
        if lastInStream && !sidebarOpen && !connectingOverlay { return }
        let loc = g.location(in: self)
        pf_custom_ios_push_pointer_move(Float(loc.x), Float(loc.y))
        requestRedraw()
    }

    @objc private func handleScroll(_ g: UIPanGestureRecognizer) {
        let delta = g.translation(in: self)
        g.setTranslation(.zero, in: self)
        if delta.x != 0 || delta.y != 0 {
            pf_custom_ios_push_scroll(Float(delta.x), Float(delta.y))
            requestRedraw()
        }
    }

    func gestureRecognizer(
        _ gestureRecognizer: UIGestureRecognizer,
        shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
    ) -> Bool {
        true
    }

    // MARK: - UIKeyInput (Soft Keyboard & CJK IME for egui text fields)

    override var canBecomeFirstResponder: Bool { lastWantsKeyboard }
    var hasText: Bool { true }
    var autocorrectionType: UITextAutocorrectionType {
        get { .no }
        set {}
    }
    var autocapitalizationType: UITextAutocapitalizationType {
        get { .none }
        set {}
    }
    var spellCheckingType: UITextSpellCheckingType {
        get { .no }
        set {}
    }
    var smartQuotesType: UITextSmartQuotesType {
        get { .no }
        set {}
    }
    var smartDashesType: UITextSmartDashesType {
        get { .no }
        set {}
    }

    func insertText(_ text: String) {
        if text == "\n" {
            pf_custom_ios_push_key(PF_CUSTOM_IOS_KEY_ENTER, true)
            pf_custom_ios_push_key(PF_CUSTOM_IOS_KEY_ENTER, false)
        } else {
            text.withCString { pf_custom_ios_push_text($0) }
        }
        requestRedraw()
    }

    func deleteBackward() {
        pf_custom_ios_push_key(PF_CUSTOM_IOS_KEY_BACKSPACE, true)
        pf_custom_ios_push_key(PF_CUSTOM_IOS_KEY_BACKSPACE, false)
        requestRedraw()
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        guard !lastInStream || lastWantsKeyboard else {
            super.pressesBegan(presses, with: event)
            return
        }
        var handled = false
        for press in presses {
            if let key = press.key, forwardHardwareKey(key, pressed: true) {
                handled = true
            }
        }
        if handled {
            requestRedraw()
        } else {
            super.pressesBegan(presses, with: event)
        }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        guard !lastInStream || lastWantsKeyboard else {
            super.pressesEnded(presses, with: event)
            return
        }
        var handled = false
        for press in presses {
            if let key = press.key, forwardHardwareKey(key, pressed: false) {
                handled = true
            }
        }
        if handled {
            requestRedraw()
        } else {
            super.pressesEnded(presses, with: event)
        }
    }

    private func forwardHardwareKey(_ key: UIKey, pressed: Bool) -> Bool {
        let mapped: Int32? = switch key.keyCode {
        case .keyboardUpArrow: PF_CUSTOM_IOS_KEY_UP
        case .keyboardDownArrow: PF_CUSTOM_IOS_KEY_DOWN
        case .keyboardLeftArrow: PF_CUSTOM_IOS_KEY_LEFT
        case .keyboardRightArrow: PF_CUSTOM_IOS_KEY_RIGHT
        case .keyboardTab: PF_CUSTOM_IOS_KEY_TAB
        case .keyboardReturnOrEnter, .keypadEnter: PF_CUSTOM_IOS_KEY_ENTER
        case .keyboardDeleteOrBackspace: PF_CUSTOM_IOS_KEY_BACKSPACE
        case .keyboardEscape: PF_CUSTOM_IOS_KEY_ESCAPE
        case .keyboardDeleteForward: PF_CUSTOM_IOS_KEY_DELETE
        case .keyboardHome: PF_CUSTOM_IOS_KEY_HOME
        case .keyboardEnd: PF_CUSTOM_IOS_KEY_END
        default: nil
        }
        if let code = mapped {
            pf_custom_ios_push_key(code, pressed)
            return true
        }
        if pressed, !key.characters.isEmpty, !key.modifierFlags.contains(.command),
           !key.modifierFlags.contains(.control)
        {
            let scalars = key.characters.unicodeScalars.filter { $0.value >= 0x20 && $0.value != 0x7F }
            if !scalars.isEmpty {
                String(String.UnicodeScalarView(scalars)).withCString { pf_custom_ios_push_text($0) }
                return true
            }
        }
        return false
    }

    // MARK: - PFG1 Render Pass

    private func drawFrame() {
        let pxW = UInt32(metalLayer.drawableSize.width)
        let pxH = UInt32(metalLayer.drawableSize.height)
        guard pxW > 0, pxH > 0 else { return }

        let scale = Float(max(1.0, metalLayer.contentsScale))
        var rawPtr: UnsafeMutablePointer<UInt8>?
        var rawLen: Int = 0
        guard pf_custom_ios_render_frame(pxW, pxH, scale, 4096, &rawPtr, &rawLen),
              let ptr = rawPtr, rawLen >= Self.headerBytes
        else { return }
        defer { pf_custom_ios_free_buffer(ptr, rawLen) }

        var reader = Pfg1Reader(base: ptr, count: rawLen)
        guard let magic = reader.readU32(), magic == Self.packetMagic,
              let repaintDelayMs = reader.readI32(),
              let flags = reader.readU32(),
              let pixelsPerPoint = reader.readF32(),
              let uploadCount = reader.readU32(),
              let freeCount = reader.readU32(),
              let meshCount = reader.readU32()
        else { return }

        lastInStream = (flags & UInt32(PF_CUSTOM_IOS_FLAG_IN_STREAM)) != 0
        sidebarOpen = (flags & UInt32(PF_CUSTOM_IOS_FLAG_SIDEBAR_OPEN)) != 0
        connectingOverlay = (flags & UInt32(PF_CUSTOM_IOS_FLAG_CONNECTING)) != 0
        let wantsKeyboard = (flags & UInt32(PF_CUSTOM_IOS_FLAG_WANTS_KEYBOARD)) != 0

        // 1. Apply texture uploads.
        for _ in 0..<uploadCount {
            guard let texId = reader.readU64(),
                  let isSub = reader.readU32(),
                  let posX = reader.readU32(),
                  let posY = reader.readU32(),
                  let w = reader.readU32(),
                  let h = reader.readU32()
            else { return }
            let byteLen = Int(w) * Int(h) * 4
            guard let pixels = reader.readBytes(byteLen) else { return }
            uploadTexture(
                id: texId,
                isSub: isSub != 0,
                posX: Int(posX),
                posY: Int(posY),
                width: Int(w),
                height: Int(h),
                pixels: pixels
            )
        }

        // 2. Free retired textures.
        for _ in 0..<freeCount {
            guard let texId = reader.readU64() else { return }
            textures.removeValue(forKey: texId)
        }

        // 3. Draw clipped meshes into CAMetalLayer drawable.
        if let drawable = metalLayer.nextDrawable(),
           let cmdBuf = commandQueue.makeCommandBuffer()
        {
            let rp = MTLRenderPassDescriptor()
            rp.colorAttachments[0].texture = drawable.texture
            rp.colorAttachments[0].loadAction = .clear
            rp.colorAttachments[0].storeAction = .store
            rp.colorAttachments[0].clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)

            if let enc = cmdBuf.makeRenderCommandEncoder(descriptor: rp) {
                enc.setRenderPipelineState(pipelineState)
                enc.setFragmentSamplerState(samplerState, index: 0)
                let ppp = max(pixelsPerPoint, 0.5)
                var screenSize = SIMD2<Float>(Float(pxW) / ppp, Float(pxH) / ppp)
                enc.setVertexBytes(&screenSize, length: MemoryLayout<SIMD2<Float>>.size, index: 1)

                for _ in 0..<meshCount {
                    guard let texId = reader.readU64(),
                          let minX = reader.readF32(),
                          let minY = reader.readF32(),
                          let maxX = reader.readF32(),
                          let maxY = reader.readF32(),
                          let vtxCount = reader.readU32(),
                          let idxCount = reader.readU32()
                    else { break }
                    let vtxBytes = Int(vtxCount) * Self.vertexStride
                    let idxBytes = Int(idxCount) * 4
                    guard let vtxPtr = reader.readBytes(vtxBytes),
                          let idxPtr = reader.readBytes(idxBytes)
                    else { break }
                    guard let tex = textures[texId] else { continue }

                    let sx = max(0, min(Int((minX * ppp).rounded(.down)), Int(pxW)))
                    let sy = max(0, min(Int((minY * ppp).rounded(.down)), Int(pxH)))
                    let ex = max(sx, min(Int((maxX * ppp).rounded(.up)), Int(pxW)))
                    let ey = max(sy, min(Int((maxY * ppp).rounded(.up)), Int(pxH)))
                    let sw = ex - sx
                    let sh = ey - sy
                    guard sw > 0, sh > 0 else { continue }

                    guard let vbo = device.makeBuffer(bytes: vtxPtr, length: vtxBytes, options: .storageModeShared),
                          let ibo = device.makeBuffer(bytes: idxPtr, length: idxBytes, options: .storageModeShared)
                    else { continue }

                    enc.setScissorRect(MTLScissorRect(x: sx, y: sy, width: sw, height: sh))
                    enc.setFragmentTexture(tex, index: 0)
                    enc.setVertexBuffer(vbo, offset: 0, index: 0)
                    enc.drawIndexedPrimitives(
                        type: .triangle,
                        indexCount: Int(idxCount),
                        indexType: .uint32,
                        indexBuffer: ibo,
                        indexBufferOffset: 0
                    )
                }
                enc.endEncoding()
            }

            cmdBuf.present(drawable)
            cmdBuf.commit()
        } else {
            // Still advance past meshes so trailing actions JSON is dispatched.
            for _ in 0..<meshCount {
                guard reader.skip(8 + 16),
                      let vtxCount = reader.readU32(),
                      let idxCount = reader.readU32(),
                      reader.skip(Int(vtxCount) * Self.vertexStride + Int(idxCount) * 4)
                else { break }
            }
        }

        // 4. Dispatch trailing JSON actions on main queue.
        if let jsonLen = reader.readU32(), jsonLen > 2,
           let jsonBytes = reader.readBytes(Int(jsonLen))
        {
            let data = Data(bytes: jsonBytes, count: Int(jsonLen))
            if let json = String(data: data, encoding: .utf8), json != "[]" {
                DispatchQueue.main.async { [weak self] in
                    self?.onActions?(json)
                }
            }
        }

        syncKeyboardFocus(wantsKeyboard)
        scheduleRepaint(delayMs: repaintDelayMs)
    }

    private func syncKeyboardFocus(_ wants: Bool) {
        if wants != lastWantsKeyboard {
            lastWantsKeyboard = wants
            if wants {
                becomeFirstResponder()
            } else if isFirstResponder {
                resignFirstResponder()
            }
        }
    }

    private func uploadTexture(
        id: UInt64,
        isSub: Bool,
        posX: Int,
        posY: Int,
        width: Int,
        height: Int,
        pixels: UnsafeRawPointer
    ) {
        guard width > 0, height > 0 else { return }
        if isSub, let existing = textures[id],
           posX + width <= existing.width, posY + height <= existing.height
        {
            existing.replace(
                region: MTLRegionMake2D(posX, posY, width, height),
                mipmapLevel: 0,
                withBytes: pixels,
                bytesPerRow: width * 4
            )
            return
        }
        let desc = MTLTextureDescriptor.texture2DDescriptor(
            pixelFormat: .rgba8Unorm,
            width: width,
            height: height,
            mipmapped: false
        )
        desc.usage = .shaderRead
        guard let tex = device.makeTexture(descriptor: desc) else { return }
        tex.replace(
            region: MTLRegionMake2D(0, 0, width, height),
            mipmapLevel: 0,
            withBytes: pixels,
            bytesPerRow: width * 4
        )
        textures[id] = tex
    }
}

private struct Pfg1Reader {
    let base: UnsafePointer<UInt8>
    let count: Int
    var offset = 0

    mutating func readU32() -> UInt32? {
        guard offset + 4 <= count else { return nil }
        var val: UInt32 = 0
        memcpy(&val, base.advanced(by: offset), 4)
        offset += 4
        return UInt32(littleEndian: val)
    }

    mutating func readI32() -> Int32? {
        readU32().map { Int32(bitPattern: $0) }
    }

    mutating func readF32() -> Float? {
        readU32().map { Float(bitPattern: $0) }
    }

    mutating func readU64() -> UInt64? {
        guard offset + 8 <= count else { return nil }
        var val: UInt64 = 0
        memcpy(&val, base.advanced(by: offset), 8)
        offset += 8
        return UInt64(littleEndian: val)
    }

    mutating func readBytes(_ len: Int) -> UnsafeRawPointer? {
        guard len >= 0, offset + len <= count else { return nil }
        let ptr = UnsafeRawPointer(base.advanced(by: offset))
        offset += len
        return ptr
    }

    mutating func skip(_ len: Int) -> Bool {
        guard len >= 0, offset + len <= count else { return false }
        offset += len
        return true
    }
}
