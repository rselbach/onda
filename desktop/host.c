// The callback runs synchronously on the Blood UI thread. It borrows
// these buffers for one call. A short read leaves the event queued.
#include <stddef.h>
#include <stdint.h>

typedef uint64_t (*Exchange)(const uint8_t *, size_t, uint8_t *, size_t);

uint64_t onda_exchange(uint64_t address, const uint8_t *input, size_t count,
                       uint8_t *output, size_t capacity) {
    return ((Exchange)(uintptr_t)address)(input, count, output, capacity);
}
