PREFIX ?= /usr
DESTDIR ?=
BINDIR ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
SCHEMA_DIR ?= $(DATADIR)/glib-2.0/schemas
SESSION_DIR ?= $(DATADIR)/wayland-sessions
PORTAL_DIR ?= $(DATADIR)/xdg-desktop-portal
SYSTEMD_USER_DIR ?= $(PREFIX)/lib/systemd/user
GEOCLUE_CONF_DIR ?= /etc/geoclue/conf.d
XDPW_CONF_DIR ?= /etc/xdg/xdg-desktop-portal-wlr
CARGO ?= cargo
LUSHELL_DIR ?= $(abspath $(CURDIR)/../shell)
DEV_ROOT ?= $(abspath $(CURDIR)/..)
CONFIG_DIR ?= $(or $(XDG_CONFIG_HOME),$(HOME)/.config)/lunox

COMPOSITOR_BIN = target/release/lucompositor
LUSHELL_BIN = $(LUSHELL_DIR)/target/release/lushell
FRAMES_DIR ?= $(LUSHELL_DIR)/frames
FRAMES_BIN = $(FRAMES_DIR)/target/release/lunox-frames
SCHEMA_FILES = data/org.lunox.compositor.gschema.xml \
	data/org.lunox.compositor.keybindings.gschema.xml

all: build

build:
	$(CARGO) build --release --locked
	$(CARGO) build --release --locked --manifest-path '$(LUSHELL_DIR)/Cargo.toml'
	$(CARGO) build --release --manifest-path '$(FRAMES_DIR)/Cargo.toml'

test:
	$(CARGO) test --locked
	$(CARGO) test --locked --manifest-path '$(LUSHELL_DIR)/Cargo.toml'
	$(CARGO) test --manifest-path '$(LUSHELL_DIR)/plugins/Cargo.toml'
	$(CARGO) test --manifest-path '$(FRAMES_DIR)/Cargo.toml'

install:
	@for binary in '$(COMPOSITOR_BIN)' '$(LUSHELL_BIN)' '$(FRAMES_BIN)'; do \
		if [ ! -x "$$binary" ]; then \
			echo "$$binary is missing: run 'make' as your user before 'sudo make install'" >&2; \
			exit 1; \
		fi; \
	done
	install -Dm755 '$(COMPOSITOR_BIN)' '$(DESTDIR)$(BINDIR)/lucompositor'
	install -Dm755 '$(LUSHELL_BIN)' '$(DESTDIR)$(BINDIR)/lushell'
	install -Dm755 '$(FRAMES_BIN)' '$(DESTDIR)$(BINDIR)/lunox-frames'
	install -Dm755 session/lunox-session '$(DESTDIR)$(BINDIR)/lunox-session'
	install -d '$(DESTDIR)$(SESSION_DIR)'
	sed -e 's|^Exec=lunox-session$$|Exec=$(BINDIR)/lunox-session|' \
		-e 's|^TryExec=lunox-session$$|TryExec=$(BINDIR)/lunox-session|' \
		session/lunox.desktop > '$(DESTDIR)$(SESSION_DIR)/lunox.desktop'
	chmod 644 '$(DESTDIR)$(SESSION_DIR)/lunox.desktop'
	install -Dm644 session/lunox-portals.conf '$(DESTDIR)$(PORTAL_DIR)/lunox-portals.conf'
	install -Dm644 data/90-lunox-geoclue.conf '$(DESTDIR)$(GEOCLUE_CONF_DIR)/90-lunox.conf'
	install -Dm644 data/xdg-desktop-portal-wlr-Lunox '$(DESTDIR)$(XDPW_CONF_DIR)/Lunox'
	install -Dm644 session/lunox-session.target '$(DESTDIR)$(SYSTEMD_USER_DIR)/lunox-session.target'
	install -Dm644 session/lunox-compositor-session.target '$(DESTDIR)$(SYSTEMD_USER_DIR)/lunox-compositor-session.target'
	rm -f '$(DESTDIR)$(SYSTEMD_USER_DIR)/lunox-autostart.target'
	sed -e 's|@BINDIR@|$(BINDIR)|g' session/lunox-compositor.service.in > '$(DESTDIR)$(SYSTEMD_USER_DIR)/lunox-compositor.service'
	chmod 644 '$(DESTDIR)$(SYSTEMD_USER_DIR)/lunox-compositor.service'
	install -d '$(DESTDIR)$(SCHEMA_DIR)'
	install -m644 $(SCHEMA_FILES) '$(DESTDIR)$(SCHEMA_DIR)/'
	@if [ -z '$(DESTDIR)' ]; then glib-compile-schemas '$(SCHEMA_DIR)'; fi
	@if [ -z '$(DESTDIR)' ] && [ -n "$$SUDO_USER" ]; then \
		systemctl --user -M "$$SUDO_USER@" daemon-reload 2>/dev/null || true; \
	fi
	@if [ -z '$(DESTDIR)' ]; then \
		user="$${SUDO_USER:-$$(id -un)}"; \
		home="$$(getent passwd "$$user" | cut -d: -f6)"; \
		stale="$$(ls "$$home"/.local/share/glib-2.0/schemas/org.lunox.*.gschema.xml 2>/dev/null)"; \
		if [ -n "$$stale" ]; then \
			echo ""; \
			echo "WARNING: older Lunox schemas in $$home/.local/share/glib-2.0/schemas hide the installed ones:"; \
			echo "$$stale"; \
			echo "Delete those files, then run: glib-compile-schemas $$home/.local/share/glib-2.0/schemas"; \
		fi; \
	fi

uninstall:
	rm -f '$(DESTDIR)$(BINDIR)/lucompositor' '$(DESTDIR)$(BINDIR)/lushell' '$(DESTDIR)$(BINDIR)/lunox-frames' '$(DESTDIR)$(BINDIR)/lunox-session'
	rm -f '$(DESTDIR)$(SESSION_DIR)/lunox.desktop'
	rm -f '$(DESTDIR)$(PORTAL_DIR)/lunox-portals.conf'
	rm -f '$(DESTDIR)$(GEOCLUE_CONF_DIR)/90-lunox.conf'
	rm -f '$(DESTDIR)$(XDPW_CONF_DIR)/Lunox'
	rm -f '$(DESTDIR)$(SYSTEMD_USER_DIR)/lunox-session.target' '$(DESTDIR)$(SYSTEMD_USER_DIR)/lunox-compositor-session.target' '$(DESTDIR)$(SYSTEMD_USER_DIR)/lunox-autostart.target' '$(DESTDIR)$(SYSTEMD_USER_DIR)/lunox-compositor.service'
	for schema in $(notdir $(SCHEMA_FILES)); do rm -f '$(DESTDIR)$(SCHEMA_DIR)/'"$$schema"; done
	@if [ -z '$(DESTDIR)' ]; then glib-compile-schemas '$(SCHEMA_DIR)'; fi

install-dev:
	install -d '$(CONFIG_DIR)'
	sed -e 's|@DEV_ROOT@|$(DEV_ROOT)|g' session/session.env.in > '$(CONFIG_DIR)/session.env'
	@echo "wrote $(CONFIG_DIR)/session.env"

uninstall-dev:
	rm -f '$(CONFIG_DIR)/session.env'

.PHONY: all build test install uninstall install-dev uninstall-dev
