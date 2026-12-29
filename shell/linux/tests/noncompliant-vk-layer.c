/*
 * Test-only Vulkan explicit instance layer that rewrites every physical
 * device's driver conformanceVersion to 0.0.0.0.
 *
 * Used by scripts/test-linux-package-launch.py --noncompliant-vulkan so CI
 * (which otherwise only sees CTS-conformant Lavapipe) exercises the exact
 * non-compliant Vulkan adapter path hit by Apple Silicon (Aurora/Asahi),
 * Snapdragon (Freedreno), Mali (PanVK), Intel Haswell, and WSL2 Dozen.
 *
 * Self-contained against the Khronos Vulkan Loader ABI (no vulkan-headers
 * build dependency required).
 */

#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef int32_t VkResult;
typedef void *VkInstance;
typedef void *VkPhysicalDevice;
typedef void *VkDevice;
typedef void (*PFN_vkVoidFunction)(void);
typedef PFN_vkVoidFunction (*PFN_vkGetInstanceProcAddr)(VkInstance, const char *);
typedef PFN_vkVoidFunction (*PFN_vkGetDeviceProcAddr)(VkDevice, const char *);
typedef PFN_vkVoidFunction (*PFN_GetPhysicalDeviceProcAddr)(VkInstance, const char *);

#define VK_SUCCESS 0
#define VK_ERROR_INITIALIZATION_FAILED (-3)
#define VK_STRUCTURE_TYPE_LOADER_INSTANCE_CREATE_INFO 47u
#define VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_PROPERTIES 52u
#define VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES 1000196000u
#define VK_LAYER_LINK_INFO 0u
#define LAYER_NEGOTIATE_INTERFACE_STRUCT 1u

typedef struct {
    uint32_t sType;
    const void *pNext;
} VkBaseInStructure;

typedef struct {
    uint32_t sType;
    void *pNext;
} VkBaseOutStructure;

typedef struct {
    uint32_t sType;
    void *pNext;
    uint32_t driverID;
    char driverName[256];
    char driverInfo[256];
    uint8_t conformanceVersion[4];
} VkDriverPropsPrefix;

typedef struct VkLayerInstanceLink_ {
    struct VkLayerInstanceLink_ *pNext;
    PFN_vkGetInstanceProcAddr pfnNextGetInstanceProcAddr;
    PFN_GetPhysicalDeviceProcAddr pfnNextGetPhysicalDeviceProcAddr;
} VkLayerInstanceLink;

typedef struct {
    uint32_t sType;
    const void *pNext;
    uint32_t function;
    union {
        VkLayerInstanceLink *pLayerInfo;
        void *other;
    } u;
} VkLayerInstanceCreateInfo;

typedef struct {
    uint32_t sType;
    void *pNext;
    uint32_t loaderLayerInterfaceVersion;
    PFN_vkGetInstanceProcAddr pfnGetInstanceProcAddr;
    PFN_vkGetDeviceProcAddr pfnGetDeviceProcAddr;
    PFN_GetPhysicalDeviceProcAddr pfnGetPhysicalDeviceProcAddr;
} VkNegotiateLayerInterface;

typedef VkResult (*PFN_vkCreateInstance)(const void *, const void *, VkInstance *);
typedef void (*PFN_vkDestroyInstance)(VkInstance, const void *);
typedef void (*PFN_vkGetPhysicalDeviceProperties2)(VkPhysicalDevice, void *);

#define MAX_INSTANCES 32

typedef struct {
    void *dispatch_key;
    PFN_vkGetInstanceProcAddr next_gipa;
    PFN_vkDestroyInstance next_destroy;
    PFN_vkGetPhysicalDeviceProperties2 next_props2;
    PFN_vkGetPhysicalDeviceProperties2 next_props2_khr;
} InstanceEntry;

static pthread_mutex_t g_mu = PTHREAD_MUTEX_INITIALIZER;
static InstanceEntry g_instances[MAX_INSTANCES];

static void *dispatch_key(void *handle) {
    return handle ? *(void **)handle : NULL;
}

static void record_marker(void) {
    const char *path = getenv("ONDA_VK_LAYER_MARKER");
    if (!path || !path[0]) {
        return;
    }
    FILE *fp = fopen(path, "w");
    if (fp) {
        fputs("ok\n", fp);
        fclose(fp);
    }
}

static void zero_conformance_versions(void *pProperties) {
    if (!pProperties) {
        return;
    }
    VkBaseOutStructure *node = (VkBaseOutStructure *)pProperties;
    while ((node = (VkBaseOutStructure *)node->pNext) != NULL) {
        if (node->sType == VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES ||
            node->sType == VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_PROPERTIES) {
            VkDriverPropsPrefix *driver = (VkDriverPropsPrefix *)node;
            memset(driver->conformanceVersion, 0, sizeof(driver->conformanceVersion));
            record_marker();
        }
    }
}

static InstanceEntry lookup_entry(void *key) {
    InstanceEntry found;
    memset(&found, 0, sizeof(found));
    pthread_mutex_lock(&g_mu);
    for (int i = 0; i < MAX_INSTANCES; i++) {
        if (g_instances[i].dispatch_key == key) {
            found = g_instances[i];
            break;
        }
    }
    pthread_mutex_unlock(&g_mu);
    return found;
}

static VkResult layer_vkCreateInstance(const void *pCreateInfo,
                                       const void *pAllocator,
                                       VkInstance *pInstance) {
    const VkBaseInStructure *base = (const VkBaseInStructure *)pCreateInfo;
    VkLayerInstanceCreateInfo *link_info = NULL;
    while (base) {
        if (base->sType == VK_STRUCTURE_TYPE_LOADER_INSTANCE_CREATE_INFO) {
            VkLayerInstanceCreateInfo *candidate =
                (VkLayerInstanceCreateInfo *)(uintptr_t)base;
            if (candidate->function == VK_LAYER_LINK_INFO) {
                link_info = candidate;
                break;
            }
        }
        base = (const VkBaseInStructure *)base->pNext;
    }
    if (!link_info || !link_info->u.pLayerInfo) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }

    PFN_vkGetInstanceProcAddr next_gipa =
        link_info->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    link_info->u.pLayerInfo = link_info->u.pLayerInfo->pNext;

    PFN_vkCreateInstance next_create =
        (PFN_vkCreateInstance)next_gipa(NULL, "vkCreateInstance");
    if (!next_create) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }

    VkResult res = next_create(pCreateInfo, pAllocator, pInstance);
    if (res != VK_SUCCESS || !pInstance || !*pInstance) {
        return res;
    }

    InstanceEntry entry;
    entry.dispatch_key = dispatch_key(*pInstance);
    entry.next_gipa = next_gipa;
    entry.next_destroy =
        (PFN_vkDestroyInstance)next_gipa(*pInstance, "vkDestroyInstance");
    entry.next_props2 = (PFN_vkGetPhysicalDeviceProperties2)next_gipa(
        *pInstance, "vkGetPhysicalDeviceProperties2");
    entry.next_props2_khr = (PFN_vkGetPhysicalDeviceProperties2)next_gipa(
        *pInstance, "vkGetPhysicalDeviceProperties2KHR");

    pthread_mutex_lock(&g_mu);
    for (int i = 0; i < MAX_INSTANCES; i++) {
        if (g_instances[i].dispatch_key == NULL ||
            g_instances[i].dispatch_key == entry.dispatch_key) {
            g_instances[i] = entry;
            break;
        }
    }
    pthread_mutex_unlock(&g_mu);
    return res;
}

static void layer_vkDestroyInstance(VkInstance instance,
                                    const void *pAllocator) {
    void *key = dispatch_key(instance);
    PFN_vkDestroyInstance next_destroy = NULL;
    pthread_mutex_lock(&g_mu);
    for (int i = 0; i < MAX_INSTANCES; i++) {
        if (g_instances[i].dispatch_key == key) {
            next_destroy = g_instances[i].next_destroy;
            memset(&g_instances[i], 0, sizeof(g_instances[i]));
            break;
        }
    }
    pthread_mutex_unlock(&g_mu);
    if (next_destroy) {
        next_destroy(instance, pAllocator);
    }
}

static void layer_vkGetPhysicalDeviceProperties2(VkPhysicalDevice physicalDevice,
                                                 void *pProperties) {
    InstanceEntry entry = lookup_entry(dispatch_key(physicalDevice));
    if (entry.next_props2) {
        entry.next_props2(physicalDevice, pProperties);
    }
    zero_conformance_versions(pProperties);
}

static void layer_vkGetPhysicalDeviceProperties2KHR(
    VkPhysicalDevice physicalDevice, void *pProperties) {
    InstanceEntry entry = lookup_entry(dispatch_key(physicalDevice));
    if (entry.next_props2_khr) {
        entry.next_props2_khr(physicalDevice, pProperties);
    } else if (entry.next_props2) {
        entry.next_props2(physicalDevice, pProperties);
    }
    zero_conformance_versions(pProperties);
}

__attribute__((visibility("default"))) PFN_vkVoidFunction
vkGetInstanceProcAddr(VkInstance instance, const char *pName) {
    if (!pName) {
        return NULL;
    }
    if (strcmp(pName, "vkGetInstanceProcAddr") == 0) {
        return (PFN_vkVoidFunction)vkGetInstanceProcAddr;
    }
    if (strcmp(pName, "vkCreateInstance") == 0) {
        return (PFN_vkVoidFunction)layer_vkCreateInstance;
    }
    if (strcmp(pName, "vkDestroyInstance") == 0) {
        return (PFN_vkVoidFunction)layer_vkDestroyInstance;
    }
    if (strcmp(pName, "vkGetPhysicalDeviceProperties2") == 0) {
        return (PFN_vkVoidFunction)layer_vkGetPhysicalDeviceProperties2;
    }
    if (strcmp(pName, "vkGetPhysicalDeviceProperties2KHR") == 0) {
        return (PFN_vkVoidFunction)layer_vkGetPhysicalDeviceProperties2KHR;
    }
    if (!instance) {
        return NULL;
    }
    InstanceEntry entry = lookup_entry(dispatch_key(instance));
    return entry.next_gipa ? entry.next_gipa(instance, pName) : NULL;
}

__attribute__((visibility("default"))) VkResult
vkNegotiateLoaderLayerInterfaceVersion(VkNegotiateLayerInterface *pVersionStruct) {
    if (!pVersionStruct ||
        pVersionStruct->sType != LAYER_NEGOTIATE_INTERFACE_STRUCT) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    if (pVersionStruct->loaderLayerInterfaceVersion > 2u) {
        pVersionStruct->loaderLayerInterfaceVersion = 2u;
    }
    pVersionStruct->pfnGetInstanceProcAddr = vkGetInstanceProcAddr;
    pVersionStruct->pfnGetDeviceProcAddr = NULL;
    pVersionStruct->pfnGetPhysicalDeviceProcAddr = NULL;
    return VK_SUCCESS;
}
