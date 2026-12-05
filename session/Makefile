PREFIX ?= /usr
DESTDIR ?=

install:
	install -Dm755 lunox-session $(DESTDIR)$(PREFIX)/bin/lunox-session
	install -Dm644 lunox.desktop $(DESTDIR)$(PREFIX)/share/wayland-sessions/lunox.desktop

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/lunox-session $(DESTDIR)$(PREFIX)/share/wayland-sessions/lunox.desktop

.PHONY: install uninstall
