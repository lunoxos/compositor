PREFIX ?= /usr
DESTDIR ?=
# Developer setup: sibling checkouts <DEV_ROOT>/compositor and <DEV_ROOT>/shell.
DEV_ROOT ?= $(abspath $(CURDIR)/../..)
CONFIG_DIR ?= $(or $(XDG_CONFIG_HOME),$(HOME)/.config)/lunox
SCHEMA_DIR ?= $(PREFIX)/share/glib-2.0/schemas
SCHEMA_FILES = org.lunox.compositor.gschema.xml \
	org.lunox.compositor.keybindings.gschema.xml \
	org.lunox.lushell.gschema.xml

install:
	install -Dm755 lunox-session $(DESTDIR)$(PREFIX)/bin/lunox-session
	install -Dm644 lunox.desktop $(DESTDIR)$(PREFIX)/share/wayland-sessions/lunox.desktop
	install -d $(DESTDIR)$(SCHEMA_DIR)
	install -m644 ../data/*.gschema.xml ../../shell/data/*.gschema.xml $(DESTDIR)$(SCHEMA_DIR)/
	@if [ -z "$(DESTDIR)" ]; then glib-compile-schemas $(SCHEMA_DIR); fi

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/lunox-session $(DESTDIR)$(PREFIX)/share/wayland-sessions/lunox.desktop
	for schema in $(SCHEMA_FILES); do rm -f $(DESTDIR)$(SCHEMA_DIR)/$$schema; done
	@if [ -z "$(DESTDIR)" ]; then glib-compile-schemas $(SCHEMA_DIR); fi

install-dev:
	install -d '$(CONFIG_DIR)'
	sed -e 's|@DEV_ROOT@|$(DEV_ROOT)|g' session.env.in > '$(CONFIG_DIR)/session.env'
	@echo "wrote $(CONFIG_DIR)/session.env"

.PHONY: install uninstall install-dev
