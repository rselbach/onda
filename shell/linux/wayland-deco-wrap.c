/*
 * Temporary Linux workaround for anomalyco/blood#13425.
 *
 * Blood 0.0.30's pkg/ui/linux/wayland_linux.c only requests Wayland
 * server-side decorations via zxdg_decoration_manager_v1 and draws no
 * client-side fallback when the compositor omits it (such as GNOME/Mutter).
 *
 * When running on a Wayland compositor without zxdg_decoration_manager_v1
 * and an X11/XWayland server is reachable via DISPLAY, decline
 * wl_display_connect(NULL) so Blood's open_wayland() falls through to
 * open_x11(), where the compositor supplies native window frames and
 * controls. WAYLAND_DISPLAY is left intact so Onda's Linux host keeps its
 * native Wayland portals, clipboard, and paste integrations.
 *
 * Linked into libOndaDesktop.so via -Wl,--wrap=wl_display_connect. Remove
 * once an upstream Blood release resolves anomalyco/blood#13425.
 */

#include <pthread.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <wayland-client.h>
#include <xcb/xcb.h>

extern struct wl_display *__real_wl_display_connect(const char *name);

static pthread_once_t probe_once = PTHREAD_ONCE_INIT;
static bool force_x11 = false;

static void on_global(void *data, struct wl_registry *registry, uint32_t name,
                      const char *interface, uint32_t version) {
    (void)registry;
    (void)name;
    if (strcmp(interface, "zxdg_decoration_manager_v1") == 0 && version >= 1u) {
        *(bool *)data = true;
    }
}

static void on_global_remove(void *data, struct wl_registry *registry,
                             uint32_t name) {
    (void)data;
    (void)registry;
    (void)name;
}

static const struct wl_registry_listener probe_listener = {
    .global = on_global,
    .global_remove = on_global_remove,
};

static bool x11_is_reachable(void) {
    const char *display = getenv("DISPLAY");
    if (!display || display[0] == '\0') {
        return false;
    }
    xcb_connection_t *conn = xcb_connect(NULL, NULL);
    if (!conn) {
        return false;
    }
    bool ok = xcb_connection_has_error(conn) == 0;
    xcb_disconnect(conn);
    return ok;
}

static void run_probe(void) {
    if (!x11_is_reachable()) {
        return;
    }
    struct wl_display *display = __real_wl_display_connect(NULL);
    if (!display) {
        return;
    }
    struct wl_registry *registry = wl_display_get_registry(display);
    if (!registry) {
        wl_display_disconnect(display);
        return;
    }
    bool has_xdg_decoration = false;
    if (wl_registry_add_listener(registry, &probe_listener,
                                 &has_xdg_decoration) == 0 &&
        wl_display_roundtrip(display) >= 0 && !has_xdg_decoration) {
        force_x11 = true;
    }
    wl_registry_destroy(registry);
    wl_display_disconnect(display);
}

__attribute__((visibility("hidden"))) struct wl_display *
__wrap_wl_display_connect(const char *name) {
    if (name != NULL && name[0] != '\0') {
        return __real_wl_display_connect(name);
    }
    pthread_once(&probe_once, run_probe);
    if (force_x11) {
        return NULL;
    }
    return __real_wl_display_connect(name);
}
