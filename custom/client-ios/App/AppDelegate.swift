import PunktfunkKit
import SwiftUI
import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        // Warm one-shot decoder probes and Metal shaders off the main actor before the first connect.
        DispatchQueue.global(qos: .utility).async {
            _ = MetalWaveletDecoder.supported
            _ = AV1.hardwareDecodeSupported
            _ = Stage444Probe.hwDecode444_8bit
            _ = Stage444Probe.hwDecode444_10bit
            MetalVideoPresenter.warm()
        }
        return true
    }

    /// Before iOS 27 an attached monitor's scene arrives here and goes to
    /// `ExternalDisplaySceneDelegate` so a stream fills it instead of a mirror. iOS 27
    /// registers the stream's scene accessory instead.
    func application(
        _ application: UIApplication,
        configurationForConnecting connectingSceneSession: UISceneSession,
        options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        let cfg = UISceneConfiguration(name: nil, sessionRole: connectingSceneSession.role)
        if connectingSceneSession.role == .windowExternalDisplayNonInteractive {
            cfg.delegateClass = ExternalDisplaySceneDelegate.self
        } else {
            cfg.delegateClass = SceneDelegate.self
        }
        return cfg
    }
}

private struct ImmersiveRootView: UIViewControllerRepresentable {
    let controller: RootContainerViewController

    func makeUIViewController(context: Context) -> RootContainerViewController {
        controller
    }

    func updateUIViewController(_ uiViewController: RootContainerViewController, context: Context) {}
}

/// Hosts `RootContainerViewController` inside SwiftUI's status-bar and persistent-overlay hiding
/// while keeping UIKit chrome overrides and pointer-lock forwarding on the window root.
@MainActor
private final class ImmersiveHostingController: UIHostingController<AnyView> {
    let rootContainer: RootContainerViewController

    init(rootContainer: RootContainerViewController) {
        self.rootContainer = rootContainer
        let content = AnyView(
            ImmersiveRootView(controller: rootContainer)
                .ignoresSafeArea()
                .statusBarHidden(true)
                .persistentSystemOverlays(.hidden)
        )
        super.init(rootView: content)
        view.backgroundColor = UIColor(red: 0.04, green: 0.05, blue: 0.08, alpha: 1.0)
    }

    @available(*, unavailable)
    required init?(coder aDecoder: NSCoder) { fatalError("not from a nib") }

    override var prefersStatusBarHidden: Bool { true }
    override var prefersHomeIndicatorAutoHidden: Bool { true }
    override var preferredScreenEdgesDeferringSystemGestures: UIRectEdge { .all }
    override var childForStatusBarHidden: UIViewController? { nil }
    override var childForHomeIndicatorAutoHidden: UIViewController? { nil }
    override var childForScreenEdgesDeferringSystemGestures: UIViewController? { nil }
    override var childViewControllerForPointerLock: UIViewController? {
        rootContainer.childViewControllerForPointerLock
    }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private weak var rootContainer: RootContainerViewController?

    func scene(
        _ scene: UIScene,
        willConnectTo session: UISceneSession,
        options connectionOptions: UIScene.ConnectionOptions
    ) {
        guard let windowScene = scene as? UIWindowScene else { return }
        let root = RootContainerViewController()
        let host = ImmersiveHostingController(rootContainer: root)
        let win = UIWindow(windowScene: windowScene)
        win.rootViewController = host
        window = win
        rootContainer = root
        win.makeKeyAndVisible()
        root.refreshSystemChrome()
    }

    func sceneDidBecomeActive(_ scene: UIScene) {
        rootContainer?.refreshSystemChrome()
    }

    #if compiler(>=6.2)
    @available(iOS 26.0, *)
    func preferredWindowingControlStyle(
        for windowScene: UIWindowScene
    ) -> UIWindowScene.WindowingControlStyle {
        .minimal
    }
    #endif
}
