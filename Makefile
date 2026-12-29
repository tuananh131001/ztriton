# ztriton — build & install the macOS app bundle.
#
#   make            build release binary
#   make app        build dist/ztriton.app for macOS 14.4+: libbloodmpv and its
#                   dependencies are built from source for macOS 14.4
#                   (scripts/build-bloodmpv.sh, into target/bloodmpv) and
#                   bundled in Contents/Frameworks, so users need no mpv
#   make dmg        build dist/ztriton-<version>.dmg (drag-to-Applications)
#   make vm-dmg     build the dmg inside a Tart macOS VM (VM=ztriton-build,
#                   cloned from BASE=tahoe-xcode) and copy it to dist/
#   make install    install to ~/Applications + `ztriton` CLI link
#   make uninstall  remove app and CLI link (keeps Keychain login/device id)
#   make bench      CPU/memory benchmark of the release build while playing
#                   (needs a signed-in session); results in proof/perf/
#   make test       unit tests + headless e2e tests; live-server tests read
#                   JELLYFIN_URL / JELLYFIN_USER / JELLYFIN_PASSWORD from the
#                   environment or the git-ignored .env (cp .env.example .env)
#
# Keychain access is tied to the signer's Team ID, or for ad-hoc code to the
# per-build cdhash, so unsigned rebuilds re-prompt for the login password.
# With an "Apple Development" identity (free Apple ID, Xcode › Settings ›
# Accounts), `cargo run`/`cargo test` (runner in .cargo/config.toml) and
# `make app` sign with it, and one "Always Allow" survives rebuilds.
# SIGN_IDENTITY / ZTRITON_SIGN_IDENTITY override the identity.
#
# The app itself never reads .env: its login is entered on the sign-in
# screen and kept in the macOS Keychain (service dev.ztriton.player).
#
# Overrides: make install APP_DIR=/Applications BIN_DIR=/usr/local/bin
#            BLOODMPV_DIR=... BLOOD=... BLOODMPV_REPO=... BLOODMPV_REF=...

APP_NAME   := ztriton
BUNDLE_ID  := dev.ztriton.player
VERSION    := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

APP_DIR    ?= $(HOME)/Applications
BIN_DIR    ?= $(HOME)/.local/bin
CONFIG_DIR ?= $(HOME)/Library/Application Support/ztriton

SIGN_IDENTITY ?= $(shell security find-identity -v -p codesigning | awk -F'"' '/"Apple Development: /{print $$2; exit}')

BLOODMPV_DIR  ?= $(HOME)/Projects/bloodmpv
BLOOD         ?= $(shell command -v blood 2>/dev/null || echo "$(HOME)/.blood/bin/blood")
BLOODMPV_REPO ?= https://github.com/tuananh131001/bloodmpv.git
BLOODMPV_REF  ?= bddfc347f33f177b9280045c992e15232feb87c3

MACOS_MIN         := 14.4
BLOODMPV_PREFIX   := $(CURDIR)/target/bloodmpv
BLOODMPV_BUILT    := $(BLOODMPV_PREFIX)/.built-bloodmpv
BLOODMPV_LIB_DIR  ?= $(BLOODMPV_DIR)/target
BLOODMPV_SOURCES  := $(shell if [ -d "$(BLOODMPV_DIR)" ]; then find "$(BLOODMPV_DIR)" \( -path '*/target' -o -path '*/.git' -o -path '*/include' \) -prune -o -type f \( -name '*.blood' -o -name '*.c' -o -name '*.h' -o -name 'MPV_VERSION' \) -print 2>/dev/null; fi)
BLOODMPV_REV_STAMP := target/.bloodmpv-revision
ICNS              := target/$(APP_NAME).icns

TARGET_BIN := target/release/$(APP_NAME)
BUNDLE     := dist/$(APP_NAME).app
DMG        := dist/$(APP_NAME)-$(VERSION).dmg
DMG_STAGING := dist/dmg-staging

.PHONY: all build app-binary app dmg vm-dmg install uninstall test bench check-deps clean bloodmpv-dev FORCE

all: build

check-deps:
	@command -v cargo >/dev/null || { echo "error: cargo not found (mise install / rustup)"; exit 1; }
	@{ test -e "$(BLOODMPV_LIB_DIR)/libbloodmpv.dylib" || test -x "$(BLOOD)"; } \
		|| { echo "error: blood not found at $(BLOOD) and no libbloodmpv.dylib in $(BLOODMPV_LIB_DIR) — run: make bloodmpv-dev"; exit 1; }

# Fast development build of libbloodmpv into the bloodmpv checkout's target.
bloodmpv-dev:
	@test -d "$(BLOODMPV_DIR)" || { echo "error: bloodmpv source not found at $(BLOODMPV_DIR) — set BLOODMPV_DIR"; exit 1; }
	@test -x "$(BLOOD)" || { echo "error: blood not found at $(BLOOD)"; exit 1; }
	@mkdir -p "$(BLOODMPV_DIR)/target" "$(BLOODMPV_DIR)/include"
	cd "$(BLOODMPV_DIR)" && "$(BLOOD)" build --release --emit cdylib \
		--emit-header "$(BLOODMPV_DIR)/include/bloodmpv.h" \
		-o "$(BLOODMPV_DIR)/target/libbloodmpv.dylib"
	install_name_tool -id @rpath/libbloodmpv.dylib "$(BLOODMPV_DIR)/target/libbloodmpv.dylib"

build: check-deps
	BLOODMPV_LIB_DIR="$(BLOODMPV_LIB_DIR)" cargo build --release

# Homebrew bottles only run on the macOS they were built for, so the bundle
# links against a libbloodmpv built for MACOS_MIN instead.
$(BLOODMPV_REV_STAMP): FORCE
	@mkdir -p target
	@{ if [ -d "$(BLOODMPV_DIR)/.git" ]; then \
		git -C "$(BLOODMPV_DIR)" rev-parse HEAD; \
		git -C "$(BLOODMPV_DIR)" status --porcelain; \
		git -C "$(BLOODMPV_DIR)" diff --no-ext-diff; \
	else \
		echo "$(BLOODMPV_REF)"; \
	fi; } 2>/dev/null | shasum -a 256 | awk '{ print $$1 }' > "$@.tmp"
	@if cmp -s "$@.tmp" "$@"; then rm -f "$@.tmp"; else mv "$@.tmp" "$@"; fi

$(BLOODMPV_BUILT): scripts/build-bloodmpv.sh $(BLOODMPV_SOURCES) $(BLOODMPV_REV_STAMP)
	rm -rf "$(BLOODMPV_PREFIX)"
	MACOS_MIN=$(MACOS_MIN) BLOODMPV_DIR="$(BLOODMPV_DIR)" BLOOD="$(BLOOD)" \
		BLOODMPV_REPO="$(BLOODMPV_REPO)" BLOODMPV_REF="$(BLOODMPV_REF)" \
		scripts/build-bloodmpv.sh "$(BLOODMPV_PREFIX)"

app-binary: $(BLOODMPV_BUILT)
	@command -v cargo >/dev/null || { echo "error: cargo not found (mise install / rustup)"; exit 1; }
	BLOODMPV_LIB_DIR="$(BLOODMPV_PREFIX)/lib" MACOSX_DEPLOYMENT_TARGET=$(MACOS_MIN) cargo build --release

$(ICNS): resources/ztriton-icon.svg scripts/make-icns.sh
	scripts/make-icns.sh resources/ztriton-icon.svg "$(ICNS)"

app: app-binary $(ICNS)
	@rm -rf "$(BUNDLE)"
	@mkdir -p "$(BUNDLE)/Contents/MacOS" "$(BUNDLE)/Contents/Resources"
	@cp "$(TARGET_BIN)" "$(BUNDLE)/Contents/MacOS/$(APP_NAME)"
	@cp "$(ICNS)" "$(BUNDLE)/Contents/Resources/$(APP_NAME).icns"
	@printf '%s\n' \
	  '<?xml version="1.0" encoding="UTF-8"?>' \
	  '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">' \
	  '<plist version="1.0"><dict>' \
	  '  <key>CFBundleName</key><string>$(APP_NAME)</string>' \
	  '  <key>CFBundleDisplayName</key><string>ztriton</string>' \
	  '  <key>CFBundleIdentifier</key><string>$(BUNDLE_ID)</string>' \
	  '  <key>CFBundleExecutable</key><string>$(APP_NAME)</string>' \
	  '  <key>CFBundleIconFile</key><string>$(APP_NAME)</string>' \
	  '  <key>CFBundlePackageType</key><string>APPL</string>' \
	  '  <key>CFBundleVersion</key><string>$(VERSION)</string>' \
	  '  <key>CFBundleShortVersionString</key><string>$(VERSION)</string>' \
	  '  <key>LSMinimumSystemVersion</key><string>$(MACOS_MIN)</string>' \
	  '  <key>LSApplicationCategoryType</key><string>public.app-category.entertainment</string>' \
	  '  <key>NSHighResolutionCapable</key><true/>' \
	  '  <key>NSLocalNetworkUsageDescription</key><string>ztriton streams video from your Jellyfin server.</string>' \
	  '</dict></plist>' > "$(BUNDLE)/Contents/Info.plist"
	@scripts/bundle-dylibs.sh "$(BUNDLE)/Contents/MacOS/$(APP_NAME)"
	@minimum=$$(plutil -extract LSMinimumSystemVersion raw "$(BUNDLE)/Contents/Info.plist"); \
		[ "$$minimum" = "$(MACOS_MIN)" ] || { echo "error: a bundled binary needs macOS $$minimum, not $(MACOS_MIN)"; exit 1; }
	@if [ -n "$(SIGN_IDENTITY)" ]; then \
		codesign --force --sign "$(SIGN_IDENTITY)" "$(BUNDLE)"/Contents/Frameworks/*.dylib >/dev/null \
			&& codesign --force --sign "$(SIGN_IDENTITY)" --identifier $(BUNDLE_ID) "$(BUNDLE)" && echo "signed with $(SIGN_IDENTITY)"; \
	else \
		codesign --force --sign - "$(BUNDLE)"/Contents/Frameworks/*.dylib >/dev/null 2>&1 \
			&& codesign --force --sign - "$(BUNDLE)" >/dev/null 2>&1 && echo "ad-hoc signed (add an Apple Development identity to stop Keychain prompts after rebuilds)" \
			|| { echo "error: codesign failed (arm64 code with broken signatures will not load)"; exit 1; }; \
	fi
	@plutil -lint "$(BUNDLE)/Contents/Info.plist" >/dev/null
	@echo "built $(BUNDLE) (v$(VERSION))"

dmg: app
	@rm -rf "$(DMG_STAGING)" "$(DMG)"
	@mkdir -p "$(DMG_STAGING)"
	@cp -R "$(BUNDLE)" "$(DMG_STAGING)/"
	@ln -s /Applications "$(DMG_STAGING)/Applications"
	hdiutil create -volname "$(APP_NAME) $(VERSION)" -srcfolder "$(DMG_STAGING)" -ov -format UDZO "$(DMG)"
	@rm -rf "$(DMG_STAGING)"
	@echo "built $(DMG)"

vm-dmg:
	BLOOD="$(BLOOD)" BLOODMPV_DIR="$(BLOODMPV_DIR)" \
		BLOODMPV_REPO="$(BLOODMPV_REPO)" BLOODMPV_REF="$(BLOODMPV_REF)" \
		scripts/vm-dmg.sh

install: app
	@mkdir -p "$(APP_DIR)" "$(BIN_DIR)" "$(CONFIG_DIR)"
	@rm -rf "$(APP_DIR)/$(APP_NAME).app"
	@cp -R "$(BUNDLE)" "$(APP_DIR)/"
	@ln -sf "$(APP_DIR)/$(APP_NAME).app/Contents/MacOS/$(APP_NAME)" "$(BIN_DIR)/$(APP_NAME)"
	@echo "installed $(APP_DIR)/$(APP_NAME).app"
	@echo "CLI: $(BIN_DIR)/$(APP_NAME)  (open from Spotlight/Finder, or: open '$(APP_DIR)/$(APP_NAME).app')"

uninstall:
	rm -rf "$(APP_DIR)/$(APP_NAME).app"
	rm -f "$(BIN_DIR)/$(APP_NAME)"
	@echo "device id kept in: $(CONFIG_DIR); saved login kept in Keychain (Sign out in the app, or: security delete-generic-password -s $(BUNDLE_ID) -a session)"

test: check-deps
	BLOODMPV_LIB_DIR="$(BLOODMPV_LIB_DIR)" cargo test --release -- --nocapture --test-threads=1

bench: build
	scripts/bench.sh $(TARGET_BIN)
	MODE=idle scripts/bench.sh $(TARGET_BIN)

clean:
	cargo clean
	rm -rf dist
