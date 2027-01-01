# Build both upstream APIs and their private ryu objects into a single dylib.
# A consumer never links a static GEOS archive or a second GEOS dylib.
cmake_minimum_required(VERSION 3.21)
project(CartoGEOS LANGUAGES C CXX)
add_subdirectory("${GEOS_SOURCE}" upstream EXCLUDE_FROM_ALL)
add_library(GEOS SHARED
    $<TARGET_OBJECTS:geos>
    $<TARGET_OBJECTS:geos_c>
    $<TARGET_OBJECTS:ryu>)
set_target_properties(GEOS PROPERTIES
    FRAMEWORK TRUE
    MACOSX_FRAMEWORK_IDENTIFIER "com.bettercartography.GEOS"
    MACOSX_FRAMEWORK_BUNDLE_NAME "GEOS"
    MACOSX_FRAMEWORK_BUNDLE_VERSION "${GEOS_VERSION}"
    MACOSX_FRAMEWORK_SHORT_VERSION_STRING "${GEOS_VERSION}"
    LINKER_LANGUAGE CXX
    INSTALL_NAME_DIR "@rpath"
    BUILD_WITH_INSTALL_NAME_DIR TRUE)
install(TARGETS GEOS FRAMEWORK DESTINATION Frameworks)
install(FILES "${CMAKE_CURRENT_BINARY_DIR}/upstream/capi/geos_c.h" DESTINATION include)
install(FILES "${GEOS_SOURCE}/include/geos/export.h" DESTINATION include/geos)
install(FILES "${CMAKE_CURRENT_BINARY_DIR}/upstream/geos-config-version.cmake"
              geos-config.cmake DESTINATION lib/cmake/GEOS)
