# Run from the checkout root with make -f host/trials/watchos/Makefile.
src := host/trials/watchos
out := target/watch-trial
app := $(out)/WatchTrial.app
target := aarch64-apple-watchos-sim
entry ?= $(src)/Counter.contract
driver := -I $(out) -import-objc-header apple/include/Session.h $(out)/Scene.swift $(src)/WatchDriver.swift
export CARGO_TARGET_DIR := target

.PHONY: test prepare simulator run

define copy_scene
import json, pathlib, shutil
with open("$(out)/build.jsonl") as build:
    scene, = (pathlib.Path(row["out_dir"]) for row in map(json.loads, build)
              if row["reason"] == "build-script-executed" and "#exact-scene@" in row["package_id"])
for file in ("Scene.h", "Scene.swift"):
    shutil.copy(scene / file, "$(out)")
endef
export copy_scene

test: prepare
	target/debug/contract build $(src)/Counter.contract -o $(out)/counter.plan
	target/debug/contract build $(src)/Styled.contract -o $(out)/styled.plan
	swiftc $(driver) $(src)/Conformance.swift target/debug/libexact_apple_session.a -o $(out)/check
	$(out)/check $(out)/counter.plan $(out)/styled.plan

prepare:
	mkdir -p $(out)
	cargo build --locked -p contract
	cargo rustc --locked -p exact-apple-session --lib --crate-type staticlib --message-format=json-render-diagnostics > $(out)/build.jsonl
	python3 -c "$$copy_scene"

# Separate the build-std cache so it cannot invalidate the host compiler's proc macros.
simulator: prepare
	mkdir -p $(app)
	target/debug/contract build "$(entry)" -o $(out)/watch.plan
	cp $(out)/watch.plan $(app)/watch.plan
	WATCHOS_DEPLOYMENT_TARGET=26.0 RUSTC_BOOTSTRAP=1 cargo rustc --locked --lib --crate-type staticlib \
		-Zbuild-std=std,panic_abort --target-dir $(out)/rust --target $(target) -p exact-apple-session
	xcrun --sdk watchsimulator swiftc -target arm64-apple-watchos26.0-simulator \
		$(driver) $(src)/WatchApp.swift \
		$(out)/rust/$(target)/debug/libexact_apple_session.a -o $(app)/WatchTrial
	cp $(src)/Info.plist $(app)
	codesign --force --sign - $(app)
	codesign --verify $(app)

run: simulator
	xcrun simctl install "$(device)" $(app)
	xcrun simctl launch --terminate-running-process "$(device)" dev.exact.trial.watchkitapp
