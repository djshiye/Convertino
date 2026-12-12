PREFIX ?= /usr/local
DESTDIR ?=
APP_ID = io.github.djshiye.Convertino
BIN = $(DESTDIR)$(PREFIX)/bin
LIBEXEC = $(DESTDIR)$(PREFIX)/libexec
SHARE = $(DESTDIR)$(PREFIX)/share

.PHONY: build check deps install uninstall

# Print the install command for this computer. The package list lives in
# build-aux/deps.sh, the one place the README and CI also read.
deps:
	@. /etc/os-release; \
	case "$$ID $$ID_LIKE" in \
	  *fedora*) echo "sudo dnf install $$(build-aux/deps.sh fedora)" ;; \
	  *ubuntu*|*debian*) echo "sudo apt install $$(build-aux/deps.sh ubuntu)" ;; \
	  *) echo "Unknown system. See build-aux/deps.sh for the package names." >&2; exit 1 ;; \
	esac

build:
	cargo build --release --locked

check:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets --locked -- -D warnings
	cargo test --workspace --locked
	desktop-file-validate data/$(APP_ID).desktop
	glib-compile-schemas --strict --dry-run data
	appstreamcli validate --no-net data/$(APP_ID).metainfo.xml

install:
	install -Dm755 target/release/convertino $(BIN)/convertino
	install -Dm755 target/release/convertino-worker $(LIBEXEC)/convertino-worker
	install -Dm644 data/$(APP_ID).desktop $(SHARE)/applications/$(APP_ID).desktop
	install -Dm644 data/$(APP_ID).metainfo.xml $(SHARE)/metainfo/$(APP_ID).metainfo.xml
	install -Dm644 data/$(APP_ID).gschema.xml $(SHARE)/glib-2.0/schemas/$(APP_ID).gschema.xml
	install -Dm644 data/icons/hicolor/scalable/apps/$(APP_ID).svg $(SHARE)/icons/hicolor/scalable/apps/$(APP_ID).svg
	install -Dm644 data/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg $(SHARE)/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg
	@# Packagers and flatpak-builder compile the schemas themselves.
	@if [ -z "$(DESTDIR)" ]; then glib-compile-schemas $(SHARE)/glib-2.0/schemas; fi

uninstall:
	rm -f $(BIN)/convertino $(LIBEXEC)/convertino-worker
	rm -f $(SHARE)/applications/$(APP_ID).desktop $(SHARE)/metainfo/$(APP_ID).metainfo.xml
	rm -f $(SHARE)/glib-2.0/schemas/$(APP_ID).gschema.xml
	@if [ -z "$(DESTDIR)" ] && [ -d $(SHARE)/glib-2.0/schemas ]; then glib-compile-schemas $(SHARE)/glib-2.0/schemas; fi
	rm -f $(SHARE)/icons/hicolor/scalable/apps/$(APP_ID).svg $(SHARE)/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg
