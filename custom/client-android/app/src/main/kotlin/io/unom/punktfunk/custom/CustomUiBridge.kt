package io.unom.punktfunk.custom

/** JNI bindings to `libpf_custom_android_ui.so` (shared `custom/client-ui` + `custom/client-core`). */
object CustomUiBridge {
    init {
        System.loadLibrary("pf_custom_android_ui")
    }

    external fun nativeInit(configDir: String): Boolean
    external fun nativeTouch(action: Int, xDp: Float, yDp: Float)
    external fun nativeImportToml(stem: String, content: String)
    external fun nativeSetAccessibilityActive(active: Boolean)
    external fun nativeRenderFrame(width: Int, height: Int, density: Float, rgbaOut: ByteArray): String
}
