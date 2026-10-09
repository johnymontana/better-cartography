# Common tasks. Tabs are required by make.
ROOT := $(dir $(abspath $(lastword $(MAKEFILE_LIST))))

.PHONY: help engine test cli fixtures bindings app run deps-static duckdb clean

help:
	@echo "engine      build the Rust workspace"
	@echo "test        run engine tests"
	@echo "fixtures    download Natural Earth test data"
	@echo "bindings    build the engine XCFramework + Swift bindings"
	@echo "app         generate and build the Xcode project"
	@echo "run         build the app (ad-hoc signed) and launch it"
	@echo "deps-static build static GDAL/PROJ/GEOS with vcpkg (slow)"
	@echo "duckdb      fetch pinned libduckdb + extensions for packaging"

engine:
	cd $(ROOT)engine && cargo build --workspace

# A Mac has a GPU: fail rather than skip the Metal tests if none is found.
test:
	cd $(ROOT)engine && CARTO_REQUIRE_GPU=1 cargo test --workspace

fixtures:
	$(ROOT)testdata/fetch.sh

bindings:
	$(ROOT)scripts/build-engine.sh

APP_BUILD := $(ROOT)app/build
APP_BUNDLE := $(APP_BUILD)/Build/Products/Debug/Better Cartography.app
XCODEBUILD := xcodebuild -project BetterCartography.xcodeproj -scheme BetterCartography -destination "platform=macOS" -configuration Debug -derivedDataPath $(APP_BUILD) CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES

app: bindings
	cd $(ROOT)app && xcodegen generate && $(XCODEBUILD) build 2>&1 | grep -E "error:|warning: .*\.swift|BUILD (SUCCEEDED|FAILED)" | grep -v CoreSimulator || true

run: app
	open "$(APP_BUNDLE)"

deps-static:
	$(ROOT)deps/build-static.sh

duckdb:
	$(ROOT)deps/fetch-duckdb.sh

clean:
	cd $(ROOT)engine && cargo clean
	rm -rf $(ROOT)app/build $(ROOT)app/BetterCartography.xcodeproj $(ROOT)app/Packages/CartoEngine/Generated $(ROOT)app/Packages/CartoEngine/CartoEngineFFI.xcframework
