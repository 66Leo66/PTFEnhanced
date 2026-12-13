package io.unom.punktfunk.custom

/** JNI bindings to `libpf_custom_android_ui.so` (shared `custom/client-ui` + `custom/client-core`). */
object CustomUiBridge {
    init {
        System.loadLibrary("pf_custom_android_ui")
    }

    external fun nativeInit(
        configDir: String,
        defaultDeviceName: String,
        localeTag: String
    ): Boolean
    external fun nativeOnSurfaceCreated()
    external fun nativeSetSafeInsets(topDp: Float, bottomDp: Float, leftDp: Float, rightDp: Float)
    external fun nativeHandleBack(): Boolean
    external fun nativeOverlayConsumesTouch(xDp: Float, yDp: Float): Boolean
    external fun nativeOverlayConsumesPointer(xDp: Float, yDp: Float, isMouse: Boolean): Boolean
    external fun nativeMicFailed(reason: Int)
    external fun nativeSetStreamStage(stage: Int)
    external fun nativeTouch(
        pointerId: Int,
        action: Int,
        isPrimary: Boolean,
        xDp: Float,
        yDp: Float
    )
    external fun nativeTextInput(text: String)
    external fun nativeKeyEvent(keyCode: Int, pressed: Boolean)
    external fun nativeImportToml(stem: String, content: String)
    external fun nativeSetKeyboardAccess(active: Boolean, automatic: Boolean, status: Int)
    external fun nativeSetAppVersion(version: String)
    external fun nativeSetUpdateState(
        phaseCode: Int,
        latestVersion: String,
        notesUrl: String,
        downloadPct: Int,
        detail: String
    )
    external fun nativeToggleSidebar(): Boolean
    external fun nativeSetInStream(inStream: Boolean, hostName: String, routeLabel: String)
    external fun nativeStreamEnded(errorMsg: String)
    external fun nativeSetHostCapabilities(supportsStreamPolicy: Boolean)
    external fun nativeRecapExported(result: Int)
    external fun nativeUpdateTelemetry(
        rttMs: Float,
        bitrateMbps: Float,
        fps: Int,
        decodeMs: Float,
        lossPct: Float,
        fecRepaired: Int,
        drsScalePct: Int,
        targetKbps: Int,
        rateCut: Int,
        noOutput: Boolean,
        codec: String
    )
    external fun nativeRenderGlFrame(
        width: Int,
        height: Int,
        density: Float,
        maxTextureSide: Int,
        peak: Float
    ): ByteArray
}
