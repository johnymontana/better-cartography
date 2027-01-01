# libtiff exports a static TIFF::tiff with a TODO for importing the codec
# targets. Use exactly the libraries that the prefix supplies.
include(CMakeFindDependencyMacro)
find_dependency(ZLIB)
find_dependency(JPEG)
function(tiff_import target name)
    if(NOT TARGET ${target})
        add_library(${target} STATIC IMPORTED)
        set_target_properties(${target} PROPERTIES
            IMPORTED_LOCATION "${CMAKE_CURRENT_LIST_DIR}/../../lib${name}.a"
            INTERFACE_INCLUDE_DIRECTORIES "${CMAKE_CURRENT_LIST_DIR}/../../../include")
    endif()
endfunction()
tiff_import(liblzma::liblzma lzma)
tiff_import(ZSTD::ZSTD zstd)
tiff_import(WebP::webp webp)
if(NOT TARGET CMath::CMath)
    add_library(CMath::CMath INTERFACE IMPORTED) # libm is in libSystem
endif()
