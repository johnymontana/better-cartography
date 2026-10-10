# Static, release-only triplet for Apple silicon. Release-only halves build time.
set(VCPKG_TARGET_ARCHITECTURE arm64)
set(VCPKG_CRT_LINKAGE dynamic)
set(VCPKG_LIBRARY_LINKAGE static)
set(VCPKG_CMAKE_SYSTEM_NAME Darwin)
set(VCPKG_OSX_ARCHITECTURES arm64)
# The app's deployment target (AGENTS.md, Known constraints; scripts/check-deployment-target.sh).
set(VCPKG_OSX_DEPLOYMENT_TARGET "27.0")
set(VCPKG_BUILD_TYPE release)
