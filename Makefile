# Common tasks. Tabs are required by make.
ROOT := $(dir $(abspath $(lastword $(MAKEFILE_LIST))))

.PHONY: help engine test bench-labels bench-labels-baseline bench-scene bench-scene-baseline bench-scene-ab cli fixtures schemas bindings app app-test resource-test ios-app agent-runner run deps-static duckdb duckdb-extensions clean

help:
	@echo "engine      build the Rust workspace"
	@echo "test        run engine tests"
	@echo "bench-labels           compare label placement timings with the saved baseline"
	@echo "bench-labels-baseline  save label placement timings as the baseline"
	@echo "bench-scene            compare scene and canvas frame timings with the saved baseline"
	@echo "bench-scene-baseline   save scene and canvas frame timings as the baseline"
	@echo "bench-scene-ab         compare HEAD's scene timings with BASE's (default origin/main), interleaved"
	@echo "fixtures    download Natural Earth test data"
	@echo "schemas     regenerate schemas/*.schema.json from the carto-core types and"
	@echo "            schemas/capabilities.json from the carto-session capability manifest"
	@echo "bindings    build the engine XCFramework + Swift bindings"
	@echo "app         generate and build the Xcode project"
	@echo "ios-app     build Reader and Authoring for the iOS 27 simulator"
	@echo "app-test    run the app's unit tests (hostless; the app is not launched)"
	@echo "agent-runner build the explicit headless eval tool over the production agent"
	@echo "run         build the app (ad-hoc signed) and launch it"
	@echo "deps-static build static GDAL/PROJ/GEOS with vcpkg (slow)"
	@echo "duckdb      fetch pinned libduckdb + extensions for packaging"
	@echo "duckdb-extensions install spatial + httpfs into ~/.duckdb for development"

engine:
	cd $(ROOT)engine && cargo build --workspace

# A Mac has a GPU: fail rather than skip the Metal tests if none is found. Likewise
# the Overture tests need DuckDB's httpfs (`make duckdb-extensions` installs it).
test:
	$(ROOT)scripts/check-deployment-target.sh
	$(ROOT)scripts/check-uti-declarations.py
	cd $(ROOT)engine && CARTO_REQUIRE_GPU=1 CARTO_REQUIRE_HTTPFS=1 cargo test --workspace
	$(ROOT)scripts/check-agent-local-only.sh

# Label placement regression gate (PLAN §7), on one machine: save a baseline on the commit
# to compare with (`BASELINE=name`, default main), then `make bench-labels` after a change
# fails when a benchmark's median is more than 20 % slower (TOLERANCE in
# engine/crates/carto-labels/benches/place.rs). CI asserts only the absolute 100 ms budget.
BASELINE ?= main

bench-labels:
	cd $(ROOT)engine && cargo bench -p carto-labels --bench place -- --baseline $(BASELINE)

bench-labels-baseline:
	cd $(ROOT)engine && cargo bench -p carto-labels --bench place -- --save-baseline $(BASELINE)

# Scene build and canvas frame benchmarks (#10), in the dev profile (optimized dependencies,
# as the app's debug engine): the same gate on one machine, `make bench-scene-baseline` then
# `make bench-scene` (BASELINE_TOLERANCE in engine/crates/carto-render/benches/scene.rs), or
# `make bench-scene-ab BASE=<commit>`, which runs BASE's benchmarks and HEAD's interleaved
# turn by turn (scripts/bench-scene-ab.sh; a clean tree; TOLERANCE) and is what CI runs on
# pull requests. Needs `make fixtures` for the Natural Earth benchmarks.
BASE ?= origin/main

bench-scene:
	cd $(ROOT)engine && cargo bench --workspace --bench scene --profile dev -- --baseline $(BASELINE)

bench-scene-baseline:
	cd $(ROOT)engine && cargo bench --workspace --bench scene --profile dev -- --save-baseline $(BASELINE)

bench-scene-ab:
	$(ROOT)scripts/bench-scene-ab.sh $(BASE)

fixtures:
	$(ROOT)testdata/fetch.sh

schemas:
	cd $(ROOT)engine && cargo run -p carto-core --example schemas
	cd $(ROOT)engine && cargo run -p carto-session --example capabilities

bindings:
	$(ROOT)scripts/build-engine.sh

APP_BUILD := $(ROOT)app/build
APP_BUNDLE := $(APP_BUILD)/Build/Products/Debug/Better Cartography.app
XCODEBUILD := xcodebuild -project BetterCartography.xcodeproj -scheme BetterCartography -destination "platform=macOS" -configuration Debug -derivedDataPath $(APP_BUILD) CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES

app: bindings
	python3 $(ROOT)scripts/prepare-beta-sample.py
	cd $(ROOT)app && xcodegen generate && $(XCODEBUILD) build 2>&1 | grep -E "error:|warning: .*\.swift|BUILD (SUCCEEDED|FAILED)" | grep -v CoreSimulator; test $${PIPESTATUS[0]} -eq 0

# The unit-test bundle compiles the app files it tests itself (app/project.yml), so this
# never launches the app.
app-test: bindings
	python3 $(ROOT)scripts/prepare-beta-sample.py
	$(MAKE) -C "$(ROOT)" resource-test
	cd $(ROOT)app && xcodegen generate && $(XCODEBUILD) test 2>&1 | grep -E "error:|warning: .*\.swift|✘|Test run with|TEST (SUCCEEDED|FAILED)" | grep -v CoreSimulator; test $${PIPESTATUS[0]} -eq 0

ios-app:
	$(ROOT)scripts/ios/ci.sh

# Run separately so the test executable links neither CartoAgent nor its
# providers. Both app-test and CI prepare bindings and the sample first.
# Invoke the Xcode tool directly so /usr/bin/swift does not strip the Mac's
# test-only dynamic library path for the audited PROJ runtime.
resource-test:
	CARTO_RESOURCE_TEST_SAMPLE="$(APP_BUILD)/SampleResources/Samples/Tetons.bcarto" \
		DYLD_LIBRARY_PATH="$${TEST_RUNNER_DYLD_LIBRARY_PATH:-$${DYLD_LIBRARY_PATH:-}}" \
		"$$(xcrun --find swift-test)" --package-path "$(ROOT)app/Packages/CartoResources" --scratch-path "$(APP_BUILD)/ResourceTests"

agent-runner: bindings
	python3 $(ROOT)scripts/prepare-beta-sample.py
	cd $(ROOT)app && xcodegen generate && xcodebuild -project BetterCartography.xcodeproj -scheme CartoAgentRunner -destination "platform=macOS" -configuration Debug -derivedDataPath $(APP_BUILD) CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES build

run: app
	open "$(APP_BUNDLE)"

deps-static:
	$(ROOT)deps/build-static.sh

duckdb:
	$(ROOT)deps/fetch-duckdb.sh

# Development builds load DuckDB's per-user spatial and httpfs; the provider
# connection never installs them itself (#340).
duckdb-extensions:
	cd $(ROOT)engine && cargo run -p carto-data --example duckdb_extensions

clean:
	cd $(ROOT)engine && cargo clean
	rm -rf $(ROOT)app/build $(ROOT)app/BetterCartography.xcodeproj $(ROOT)app/Packages/CartoEngine/Generated $(ROOT)app/Packages/CartoEngine/CartoEngineFFI.xcframework
