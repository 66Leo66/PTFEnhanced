import CoreText
import Metal
import PunktfunkKit
import UIKit

/// Root UIKit container layering upstream `StreamViewController` underneath `EguiMetalView`.
@MainActor
final class RootContainerViewController: UIViewController {
    private var eguiView: EguiMetalView?
    private var coordinator: StreamSessionCoordinator?
    private var keyboardInset: CGFloat = 0
    private var lastPushedInsets: UIEdgeInsets?

    override var prefersStatusBarHidden: Bool { true }
    override var prefersHomeIndicatorAutoHidden: Bool { true }
    override var preferredScreenEdgesDeferringSystemGestures: UIRectEdge { .all }
    override var childForStatusBarHidden: UIViewController? { nil }
    override var childForHomeIndicatorAutoHidden: UIViewController? { nil }
    override var childForScreenEdgesDeferringSystemGestures: UIViewController? { nil }

    override var childViewControllerForPointerLock: UIViewController? {
        coordinator?.activeStreamController
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = UIColor(red: 0.04, green: 0.05, blue: 0.08, alpha: 1.0)

        initializeRustRuntime()

        guard let metalView = EguiMetalView(metalDevice: MTLCreateSystemDefaultDevice()) else {
            fatalError("Metal is unavailable on this device")
        }
        metalView.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(metalView)
        NSLayoutConstraint.activate([
            metalView.topAnchor.constraint(equalTo: view.topAnchor),
            metalView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            metalView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            metalView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        ])
        eguiView = metalView

        let coord = StreamSessionCoordinator(hostVC: self, eguiView: metalView)
        coordinator = coord
        metalView.onActions = { [weak coord] json in
            coord?.handleActionsJson(json)
        }

        let nc = NotificationCenter.default
        nc.addObserver(
            self,
            selector: #selector(onKeyboardFrameChange(_:)),
            name: UIResponder.keyboardWillChangeFrameNotification,
            object: nil
        )
        nc.addObserver(
            self,
            selector: #selector(onKeyboardWillHide(_:)),
            name: UIResponder.keyboardWillHideNotification,
            object: nil
        )
        nc.addObserver(
            self,
            selector: #selector(onDidEnterBackground),
            name: UIApplication.didEnterBackgroundNotification,
            object: nil
        )
        nc.addObserver(
            self,
            selector: #selector(onWillEnterForeground),
            name: UIApplication.willEnterForegroundNotification,
            object: nil
        )
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        refreshSystemChrome()
        pushSafeInsets()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        pushSafeInsets()
    }

    override func viewSafeAreaInsetsDidChange() {
        super.viewSafeAreaInsetsDidChange()
        pushSafeInsets()
    }

    override func viewWillTransition(
        to size: CGSize,
        with coordinator: UIViewControllerTransitionCoordinator
    ) {
        super.viewWillTransition(to: size, with: coordinator)
        coordinator.animate(alongsideTransition: nil) { [weak self] _ in
            self?.refreshSystemChrome()
            self?.pushSafeInsets()
        }
    }

    func mountStreamController(_ child: StreamViewController) {
        addChild(child)
        child.view.translatesAutoresizingMaskIntoConstraints = false
        if let eguiView {
            view.insertSubview(child.view, belowSubview: eguiView)
        } else {
            view.addSubview(child.view)
        }
        NSLayoutConstraint.activate([
            child.view.topAnchor.constraint(equalTo: view.topAnchor),
            child.view.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            child.view.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            child.view.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        ])
        child.didMove(toParent: self)
        refreshSystemChrome()
        setNeedsUpdateOfPrefersPointerLocked()
        parent?.setNeedsUpdateOfPrefersPointerLocked()
    }

    func unmountStreamController(_ child: StreamViewController) {
        child.willMove(toParent: nil)
        child.view.removeFromSuperview()
        child.removeFromParent()
        refreshSystemChrome()
        setNeedsUpdateOfPrefersPointerLocked()
        parent?.setNeedsUpdateOfPrefersPointerLocked()
    }

    func refreshSystemChrome() {
        setNeedsStatusBarAppearanceUpdate()
        setNeedsUpdateOfHomeIndicatorAutoHidden()
        setNeedsUpdateOfScreenEdgesDeferringSystemGestures()
        parent?.setNeedsStatusBarAppearanceUpdate()
        parent?.setNeedsUpdateOfHomeIndicatorAutoHidden()
        parent?.setNeedsUpdateOfScreenEdgesDeferringSystemGestures()
    }

    // MARK: - Rust Runtime & CoreText System CJK Font Discovery

    private func initializeRustRuntime() {
        let appSupport = FileManager.default
            .urls(for: .applicationSupportDirectory, in: .userDomainMask)
            .first!
            .appendingPathComponent("PTFEnhanced", isDirectory: true)
        try? FileManager.default.createDirectory(at: appSupport, withIntermediateDirectories: true)

        let deviceName = UIDevice.current.name
        let locale = Locale.preferredLanguages.first ?? "en-US"
        let cjkData = Self.loadSystemCjkFontBytes()

        appSupport.path.withCString { dirC in
            deviceName.withCString { devC in
                locale.withCString { locC in
                    if let cjkData, !cjkData.isEmpty {
                        cjkData.withUnsafeBytes { buf in
                            let ptr = buf.bindMemory(to: UInt8.self).baseAddress
                            _ = pf_custom_ios_init(dirC, devC, locC, ptr, cjkData.count)
                        }
                    } else {
                        _ = pf_custom_ios_init(dirC, devC, locC, nil, 0)
                    }
                }
            }
        }

        let appVersion = Self.bundleAppVersion()
        if !appVersion.isEmpty {
            appVersion.withCString { pf_custom_ios_set_app_version($0) }
        }
    }

    private static func bundleAppVersion() -> String {
        let info = Bundle.main.infoDictionary
        if let marketing = info?["PTFMarketingVersion"] as? String {
            let trimmed = marketing.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty, !trimmed.hasPrefix("$(") {
                return trimmed
            }
        }
        let short = (info?["CFBundleShortVersionString"] as? String ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let build = (info?["CFBundleVersion"] as? String ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if !short.isEmpty && !build.isEmpty {
            return "\(short) (\(build))"
        }
        return short
    }

    /// Load bundled Simplified Chinese static OTF/TTF first so `ab_glyph` rasterizes Chinese
    /// glyphs reliably on every iOS version; fall back to CoreText only in local dev builds.
    private static func loadSystemCjkFontBytes() -> Data? {
        for ext in ["otf", "ttf"] {
            if let url = Bundle.main.url(forResource: "NotoSansSC-Regular", withExtension: ext),
               let data = try? Data(contentsOf: url, options: .mappedIfSafe),
               !data.isEmpty
            {
                return data
            }
        }
        let baseFont = CTFontCreateUIFontForLanguage(.system, 16.0, "zh-Hans" as CFString)
            ?? CTFontCreateWithName("PingFangSC-Regular" as CFString, 16.0, nil)
        let fallback = CTFontCreateForString(baseFont, "中文主机设置" as CFString, CFRange(location: 0, length: 6))
        for font in [fallback, baseFont] {
            if let url = CTFontCopyAttribute(font, kCTFontURLAttribute) as? URL,
               let data = try? Data(contentsOf: url, options: .mappedIfSafe),
               !data.isEmpty
            {
                return data
            }
        }
        let candidates = [
            "/System/Library/Fonts/LanguageSupport/PingFang.ttc",
            "/System/Library/Fonts/Core/PingFang.ttc",
            "/System/Library/Fonts/PingFang.ttc",
        ]
        for path in candidates {
            if let data = try? Data(contentsOf: URL(fileURLWithPath: path), options: .mappedIfSafe),
               !data.isEmpty
            {
                return data
            }
        }
        return nil
    }

    // MARK: - Insets & Lifecycle

    private func pushSafeInsets() {
        let sa = view.window?.safeAreaInsets ?? view.safeAreaInsets
        let effective = UIEdgeInsets(
            top: sa.top,
            left: sa.left,
            bottom: max(sa.bottom, keyboardInset),
            right: sa.right
        )
        if lastPushedInsets == effective {
            return
        }
        lastPushedInsets = effective
        pf_custom_ios_set_safe_insets(
            Float(effective.top),
            Float(effective.bottom),
            Float(effective.left),
            Float(effective.right)
        )
        eguiView?.requestRedraw()
    }

    @objc private func onKeyboardFrameChange(_ note: Notification) {
        guard let frame = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect else {
            return
        }
        let local = view.convert(frame, from: nil)
        keyboardInset = max(0, view.bounds.maxY - local.minY)
        pushSafeInsets()
    }

    @objc private func onKeyboardWillHide(_ note: Notification) {
        keyboardInset = 0
        pushSafeInsets()
    }

    @objc private func onDidEnterBackground() {
        eguiView?.pauseRendering()
    }

    @objc private func onWillEnterForeground() {
        refreshSystemChrome()
        eguiView?.requestRedraw()
    }
}
