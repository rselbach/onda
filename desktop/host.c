// The callback runs synchronously on the Blood UI thread. It borrows
// these buffers for one call. A short read leaves the event queued.
#include <stddef.h>
#include <stdint.h>
#include <string.h>

uint64_t onda_crest_png(uint8_t *output, size_t capacity) {
    static const uint8_t png[] = {
#embed "crest.png"
    };
    if (capacity >= sizeof png) memcpy(output, png, sizeof png);
    return sizeof png;
}

typedef uint64_t (*Exchange)(const uint8_t *, size_t, uint8_t *, size_t);

uint64_t onda_exchange(uint64_t address, const uint8_t *input, size_t count,
                       uint8_t *output, size_t capacity) {
    return ((Exchange)(uintptr_t)address)(input, count, output, capacity);
}

typedef struct {
    uint32_t layer, anchors;
    int32_t top, right, bottom, left, zone;
    uint32_t keyboard, output;
} OndaLayerRequest;

extern void blood_linux_stage_layer(const void *request, uint64_t count);

void onda_stage_meter_layer(uint32_t enable) {
    if (!enable) {
        blood_linux_stage_layer(NULL, 0);
        return;
    }
    // Overlay layer (3), bottom anchor (2), 32pt bottom margin,
    // exclusive_zone 0, keyboard None (0), compositor-chosen output (UINT32_MAX).
    OndaLayerRequest req = { 3u, 2u, 0, 0, 32, 0, 0, 0u, UINT32_MAX };
    blood_linux_stage_layer(&req, 1);
}

// Blood 0.0.30 sends aggregate modifier changes, without the side. Its
// X11 and Wayland windows both resolve each local key press through xkb.
// Retain only whether it was Alt_R, never the character or other keys.
#ifdef __linux__
#include <xkbcommon/xkbcommon.h>

static _Thread_local uint32_t right_alt;
// Standalone Blood tests link without the Linux host's --wrap flag.
extern __attribute__((weak)) xkb_keysym_t __real_xkb_state_key_get_one_sym(
    struct xkb_state *, xkb_keycode_t);

xkb_keysym_t __wrap_xkb_state_key_get_one_sym(struct xkb_state *state,
                                             xkb_keycode_t key) {
    xkb_keysym_t sym = __real_xkb_state_key_get_one_sym(state, key);
    // A following paste can arrive in the same input batch as the Alt
    // release. Only an Alt press can change which side supplied the edge.
    if (sym == XKB_KEY_Alt_L || sym == XKB_KEY_Alt_R)
        right_alt = sym == XKB_KEY_Alt_R;
    return sym;
}
#endif

uint32_t onda_take_right_alt(void) {
#ifdef __linux__
    uint32_t pressed = right_alt;
    right_alt = 0;
    return pressed;
#else
    return 0;
#endif
}
