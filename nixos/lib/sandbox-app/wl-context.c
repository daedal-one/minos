// minos-wl-context SOCKET APP_ID INSTANCE_ID COMMAND [ARGS...]
//
// Listens on SOCKET, hands it to the compositor as a security context (security-context-v1) and
// execs COMMAND. Clients of SOCKET are treated as sandboxed: cosmic-comp hides screen capture,
// layer-shell, virtual keyboard, clipboard managers and the like from them. The compositor stops
// accepting when the last process holding the write end of `alive` (COMMAND's tree) is gone.
#include <err.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <wayland-client.h>

#include "security-context-v1.h"

static struct wp_security_context_manager_v1 *manager;

static void global(void *data, struct wl_registry *registry, uint32_t name,
                   const char *interface, uint32_t version) {
	if (strcmp(interface, wp_security_context_manager_v1_interface.name) == 0)
		manager = wl_registry_bind(registry, name, &wp_security_context_manager_v1_interface, 1);
}

static void global_remove(void *data, struct wl_registry *registry, uint32_t name) {}

static const struct wl_registry_listener listener = { global, global_remove };

int main(int argc, char **argv) {
	if (argc < 5)
		errx(2, "usage: %s SOCKET APP_ID INSTANCE_ID COMMAND [ARGS...]", argv[0]);

	struct sockaddr_un addr = { .sun_family = AF_UNIX };
	if (snprintf(addr.sun_path, sizeof addr.sun_path, "%s", argv[1]) >= (int)sizeof addr.sun_path)
		errx(1, "socket path too long");
	int fd = socket(AF_UNIX, SOCK_STREAM, 0);
	if (fd < 0 || bind(fd, (struct sockaddr *)&addr, sizeof addr) < 0 || listen(fd, 16) < 0)
		err(1, "%s", argv[1]);

	int alive[2];
	if (pipe(alive) < 0)
		err(1, "pipe");

	struct wl_display *display = wl_display_connect(NULL);
	if (!display)
		errx(1, "cannot connect to the Wayland compositor");
	wl_registry_add_listener(wl_display_get_registry(display), &listener, NULL);
	if (wl_display_roundtrip(display) < 0 || !manager)
		errx(1, "the compositor does not offer security-context-v1");

	struct wp_security_context_v1 *context =
		wp_security_context_manager_v1_create_listener(manager, fd, alive[0]);
	wp_security_context_v1_set_sandbox_engine(context, "eu.minos.app-sandbox");
	wp_security_context_v1_set_app_id(context, argv[2]);
	wp_security_context_v1_set_instance_id(context, argv[3]);
	wp_security_context_v1_commit(context);
	if (wl_display_roundtrip(display) < 0)
		errx(1, "the compositor refused the security context");

	wl_display_disconnect(display);
	close(fd);
	close(alive[0]);
	execvp(argv[4], argv + 4);
	err(127, "%s", argv[4]);
}
