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
