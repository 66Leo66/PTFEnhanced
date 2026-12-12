#ifndef PF_CUSTOM_IOS_H
#define PF_CUSTOM_IOS_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// PFG1 binary draw-list magic and frame flags.
#define PF_CUSTOM_IOS_PFG1_MAGIC 0x31474650u
#define PF_CUSTOM_IOS_FLAG_WANTS_KEYBOARD (1u << 0)
#define PF_CUSTOM_IOS_FLAG_IN_STREAM (1u << 1)
#define PF_CUSTOM_IOS_FLAG_SIDEBAR_OPEN (1u << 2)

// Touch phase codes for pf_custom_ios_push_touch.
#define PF_CUSTOM_IOS_TOUCH_START 0
#define PF_CUSTOM_IOS_TOUCH_MOVE 1
#define PF_CUSTOM_IOS_TOUCH_END 2
#define PF_CUSTOM_IOS_TOUCH_CANCEL 3

// Key codes for pf_custom_ios_push_key (UIKeyboardHIDUsage subset mapped to egui::Key).
#define PF_CUSTOM_IOS_KEY_UP 1
#define PF_CUSTOM_IOS_KEY_DOWN 2
#define PF_CUSTOM_IOS_KEY_LEFT 3
#define PF_CUSTOM_IOS_KEY_RIGHT 4
#define PF_CUSTOM_IOS_KEY_TAB 5
#define PF_CUSTOM_IOS_KEY_ENTER 6
#define PF_CUSTOM_IOS_KEY_BACKSPACE 7
#define PF_CUSTOM_IOS_KEY_ESCAPE 8
#define PF_CUSTOM_IOS_KEY_DELETE 9
#define PF_CUSTOM_IOS_KEY_HOME 10
#define PF_CUSTOM_IOS_KEY_END 11

// Initialize the singleton PTFEnhanced iOS UI + core runtime.
// cjk_font_bytes may be NULL / 0 to rely on built-in candidate font paths.
bool pf_custom_ios_init(const char *config_dir,
                        const char *device_name,
                        const char *locale,
                        const uint8_t *cjk_font_bytes,
                        size_t cjk_font_len);

// Mark all textures for full re-upload on the next rendered frame.
void pf_custom_ios_on_surface_created(void);

// Update safe-area + keyboard insets in logical points.
void pf_custom_ios_set_safe_insets(float top, float bottom, float left, float right);

// True when a touch or mouse event at (x_pt, y_pt) belongs to egui rather than the stream.
bool pf_custom_ios_overlay_consumes_pointer(float x_pt, float y_pt, bool is_mouse);

// Forward a UIKit touch sample in logical points.
void pf_custom_ios_push_touch(uint64_t touch_id,
                              int32_t phase,
                              bool is_primary,
                              float x_pt,
                              float y_pt);

// Forward physical mouse hover / move in logical points.
void pf_custom_ios_push_pointer_move(float x_pt, float y_pt);

// Forward physical mouse button (0=primary, 1=secondary, 2=middle) in logical points.
void pf_custom_ios_push_pointer_button(int32_t button, bool pressed, float x_pt, float y_pt);

// Forward trackpad / mouse-wheel scroll delta in logical points.
void pf_custom_ios_push_scroll(float dx_pt, float dy_pt);

// Forward committed UTF-8 text (soft keyboard, IME, or hardware key characters).
void pf_custom_ios_push_text(const char *utf8);

// Forward a discrete navigation / editing key code (PF_CUSTOM_IOS_KEY_*).
void pf_custom_ios_push_key(int32_t key_code, bool pressed);

// Import an EasyTier TOML file chosen via UIDocumentPickerViewController.
void pf_custom_ios_import_toml(const char *stem, const char *content);

// Sync live stream state, bring-up stage, host StreamPolicy capability, and errors.
void pf_custom_ios_set_in_stream(bool in_stream, const char *host_name, const char *route_label);
void pf_custom_ios_mic_failed(uint8_t reason);
void pf_custom_ios_set_stream_stage(uint8_t stage_code);
void pf_custom_ios_set_host_supports_stream_policy(bool supported);
void pf_custom_ios_on_stream_ended(const char *error_msg);

// Push 1 Hz live streaming telemetry into the egui Stats HUD.
void pf_custom_ios_update_telemetry(const char *host_name,
                                    const char *route_label,
                                    uint32_t rtt_ms,
                                    float bitrate_mbps,
                                    uint32_t fps,
                                    uint8_t drs_scale_pct,
                                    float loss_pct,
                                    uint8_t fec_pct,
                                    float decode_ms,
                                    const char *codec);

// Toggle the in-stream slide-over sidebar; returns its new open state.
bool pf_custom_ios_toggle_sidebar(void);

// Run one egui frame and write an owned PFG1 binary draw-list buffer into out_ptr/out_len.
// Free the returned buffer with pf_custom_ios_free_buffer.
bool pf_custom_ios_render_frame(uint32_t width_px,
                                uint32_t height_px,
                                float scale,
                                uint32_t max_texture_side,
                                uint8_t **out_ptr,
                                size_t *out_len);

// Free a buffer returned by pf_custom_ios_render_frame.
void pf_custom_ios_free_buffer(uint8_t *ptr, size_t len);

#ifdef __cplusplus
}
#endif

#endif /* PF_CUSTOM_IOS_H */
