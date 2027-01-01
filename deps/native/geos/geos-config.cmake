if(NOT TARGET GEOS::geos_c)
    get_filename_component(_geos_prefix "${CMAKE_CURRENT_LIST_DIR}/../../.." ABSOLUTE)
    add_library(GEOS::geos_c SHARED IMPORTED)
    set_target_properties(GEOS::geos_c PROPERTIES
        FRAMEWORK TRUE
        IMPORTED_LOCATION "${_geos_prefix}/Frameworks/GEOS.framework/GEOS"
        INTERFACE_INCLUDE_DIRECTORIES "${_geos_prefix}/include")
    unset(_geos_prefix)
endif()
