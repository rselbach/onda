/*
 * Temporary Linux workaround for anomalyco/blood#2324.
 *
 * Blood 0.0.25's pkg/ui/linux/wgpu_linux.c calls wgpuCreateInstance with an
 * empty descriptor (no WGPUInstanceExtras), so wgpu-native v29 hides Vulkan
 * drivers reporting conformanceVersion 0.0.0.0 (such as Mesa Borealis /
 * Honeykrisp on Apple Silicon, Freedreno Turnip, PanVK, Intel Haswell, and
 * WSL2 Dozen) and ignores WGPU_* environment flags.
 *
 * Linked into libOndaDesktop.so via -Wl,--wrap=wgpuCreateInstance. Remove once
 * an upstream Blood release resolves anomalyco/blood#2324.
 */

#include <stdbool.h>
#include <stddef.h>
#include <stdlib.h>
#include <webgpu/webgpu.h>
#include <webgpu/wgpu.h>

extern WGPUInstance __real_wgpuCreateInstance(
    WGPU_NULLABLE WGPUInstanceDescriptor const *descriptor);

static void inspect_vulkan_adapters(WGPUInstance instance, size_t *total_out,
                                    bool *has_hardware_out) {
    *total_out = 0u;
    *has_hardware_out = false;
    if (!instance) {
        return;
    }

    WGPUInstanceEnumerateAdapterOptions opts = {
        .nextInChain = NULL,
        .backends = WGPUInstanceBackend_Vulkan,
    };
    size_t count = wgpuInstanceEnumerateAdapters(instance, &opts, NULL);
    *total_out = count;
    if (count == 0u) {
        return;
    }

    WGPUAdapter *adapters = calloc(count, sizeof(*adapters));
    if (!adapters) {
        return;
    }

    size_t got = wgpuInstanceEnumerateAdapters(instance, &opts, adapters);
    for (size_t i = 0u; i < got; i++) {
        if (!adapters[i]) {
            continue;
        }
        WGPUAdapterInfo info = WGPU_ADAPTER_INFO_INIT;
        if (wgpuAdapterGetInfo(adapters[i], &info) == WGPUStatus_Success) {
            if (info.adapterType == WGPUAdapterType_DiscreteGPU ||
                info.adapterType == WGPUAdapterType_IntegratedGPU) {
                *has_hardware_out = true;
            }
            wgpuAdapterInfoFreeMembers(info);
        }
        wgpuAdapterRelease(adapters[i]);
    }
    free(adapters);
}

static WGPUInstance create_with_flags(
    WGPU_NULLABLE WGPUInstanceDescriptor const *base, WGPUInstanceFlag flags) {
    WGPUInstanceExtras extras = {0};
    extras.chain.sType = (WGPUSType)WGPUSType_InstanceExtras;
    extras.flags = flags;

    WGPUInstanceDescriptor desc =
        base ? *base : (WGPUInstanceDescriptor)WGPU_INSTANCE_DESCRIPTOR_INIT;
    desc.nextInChain = &extras.chain;
    return __real_wgpuCreateInstance(&desc);
}

__attribute__((visibility("hidden"))) WGPUInstance
__wrap_wgpuCreateInstance(WGPU_NULLABLE WGPUInstanceDescriptor const *descriptor) {
    /* Auto-bypass if upstream Blood already chains WGPUInstanceExtras. */
    if (descriptor && descriptor->nextInChain != NULL) {
        return __real_wgpuCreateInstance(descriptor);
    }

    WGPUInstanceFlag base_flags =
        WGPUInstanceFlag_Default | WGPUInstanceFlag_WithEnv;
    WGPUInstance primary = create_with_flags(descriptor, base_flags);
    size_t primary_count = 0u;
    bool primary_hw = false;
    inspect_vulkan_adapters(primary, &primary_count, &primary_hw);
    if (primary_hw) {
        return primary;
    }

    /*
     * No compliant hardware Vulkan GPU is visible (either 0 adapters or only
     * a CPU fallback like Lavapipe). Retry allowing non-compliant drivers so
     * hardware GPUs reporting conformanceVersion 0.0.0.0 are exposed.
     */
    WGPUInstance fallback = create_with_flags(
        descriptor,
        base_flags | WGPUInstanceFlag_AllowUnderlyingNoncompliantAdapter);
    size_t fallback_count = 0u;
    bool fallback_hw = false;
    inspect_vulkan_adapters(fallback, &fallback_count, &fallback_hw);

    if (fallback && (fallback_hw || (primary_count == 0u && fallback_count > 0u))) {
        if (primary) {
            wgpuInstanceRelease(primary);
        }
        return fallback;
    }

    if (fallback) {
        wgpuInstanceRelease(fallback);
    }
    return primary;
}
