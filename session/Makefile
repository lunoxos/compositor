PREFIX ?= /usr
DESTDIR ?=
# Developer setup: sibling checkouts <DEV_ROOT>/compositor and <DEV_ROOT>/shell.
DEV_ROOT ?= $(abspath $(CURDIR)/../..)
CONFIG_DIR ?= $(or $(XDG_CONFIG_HOME),$(HOME)/.config)/lunox

install:
	install -Dm755 lunox-session $(DESTDIR)$(PREFIX)/bin/lunox-session
	install -Dm644 lunox.desktop $(DESTDIR)$(PREFIX)/share/wayland-sessions/lunox.desktop

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/lunox-session $(DESTDIR)$(PREFIX)/share/wayland-sessions/lunox.desktop

# Run as your own user, not with sudo: it writes into your home directory.
install-dev:
	install -d '$(CONFIG_DIR)'
	sed -e 's|@DEV_ROOT@|$(DEV_ROOT)|g' -e 's|@SESSION_DIR@|$(CURDIR)|g' session.env.in > '$(CONFIG_DIR)/session.env'
	@echo "wrote $(CONFIG_DIR)/session.env"

.PHONY: install uninstall install-dev
