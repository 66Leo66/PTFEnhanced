import PunktfunkKit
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

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(
        _ scene: UIScene,
        willConnectTo session: UISceneSession,
        options connectionOptions: UIScene.ConnectionOptions
    ) {
        guard let windowScene = scene as? UIWindowScene else { return }
        let win = UIWindow(windowScene: windowScene)
        win.rootViewController = RootContainerViewController()
        win.makeKeyAndVisible()
        window = win
    }
}
