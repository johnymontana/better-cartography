/* Metadata-only admission for the GeoTIFF grids opened by PROJ. Never decode
 * pixels here. TIFFOpenExt bounds even allocations caused by hostile headers;
 * the caller reserves that cap before entry and owns the immutable file. */
#include <tiffio.h>
#include <limits.h>
#include <stdint.h>
#include <stdarg.h>

#define INSPECTION_BYTES (8 * 1024 * 1024)
#define MAX_IFDS 64
#define MAX_BLOCKS (1024 * 1024)
#define MAX_BLOCK_BYTES (16 * 1024 * 1024)

struct CartoProjectionGrid {
    uint64_t largest_decoded;
    uint64_t directory_buffers;
    uint64_t largest_encoded;
    uint64_t directories;
};

static int quiet(TIFF *tiff, void *user, const char *module,
                 const char *format, va_list arguments) {
    (void)tiff; (void)user; (void)module; (void)format; (void)arguments;
    return 1;
}

/* 1=admitted, 0=unsupported/corrupt, 2=cancelled. The callback is borrowed for
 * this synchronous call only. No global libtiff handlers are modified. */
int carto_terrain_projection_grid(const char *path, uint64_t file_bytes,
                                  int (*cancelled)(void *), void *user,
                                  struct CartoProjectionGrid *result) {
    *result = (struct CartoProjectionGrid){0, 0, 0, 0};
    if (cancelled(user)) return 2;
    TIFFOpenOptions *options = TIFFOpenOptionsAlloc();
    if (!options) return 0;
    TIFFOpenOptionsSetMaxSingleMemAlloc(options, INSPECTION_BYTES);
    TIFFOpenOptionsSetMaxCumulatedMemAlloc(options, INSPECTION_BYTES);
    TIFFOpenOptionsSetErrorHandlerExtR(options, quiet, NULL);
    TIFFOpenOptionsSetWarningHandlerExtR(options, quiet, NULL);
    /* Disable mmap: inspecting a large file must not map it into memory. */
    TIFF *tiff = TIFFOpenExt(path, "rm", options);
    TIFFOpenOptionsFree(options);
    if (!tiff) return 0;
    int status = 0;
    uint64_t offsets[MAX_IFDS];
    for (;;) {
        if (cancelled(user)) { status = 2; break; }
        if (result->directories == MAX_IFDS) break;
        uint64_t offset = TIFFCurrentDirOffset(tiff);
        int repeated = 0;
        for (uint64_t i = 0; i < result->directories; ++i)
            if (offsets[i] == offset) repeated = 1;
        if (!offset || offset >= file_bytes || repeated) break;
        offsets[result->directories++] = offset;

        uint32_t width = 0, height = 0, depth = 1, tile_depth = 1;
        uint16_t bits = 0, samples = 0, format = 0, planar = 0;
        uint16_t compression = COMPRESSION_NONE, sub_count = 0;
        uint64_t *sub_offsets = NULL;
        TIFFGetField(tiff, TIFFTAG_IMAGEWIDTH, &width);
        TIFFGetField(tiff, TIFFTAG_IMAGELENGTH, &height);
        TIFFGetFieldDefaulted(tiff, TIFFTAG_IMAGEDEPTH, &depth);
        TIFFGetFieldDefaulted(tiff, TIFFTAG_TILEDEPTH, &tile_depth);
        TIFFGetFieldDefaulted(tiff, TIFFTAG_BITSPERSAMPLE, &bits);
        TIFFGetFieldDefaulted(tiff, TIFFTAG_SAMPLESPERPIXEL, &samples);
        TIFFGetFieldDefaulted(tiff, TIFFTAG_SAMPLEFORMAT, &format);
        TIFFGetFieldDefaulted(tiff, TIFFTAG_PLANARCONFIG, &planar);
        TIFFGetFieldDefaulted(tiff, TIFFTAG_COMPRESSION, &compression);
        TIFFGetField(tiff, TIFFTAG_SUBIFD, &sub_count, &sub_offsets);
        /* PROJ traverses the main IFD chain, not SubIFD trees. Reject those
         * layouts rather than silently leave resources out of the bound. */
        if (!width || !height || width > INT_MAX || height > INT_MAX ||
            depth != 1 || tile_depth != 1 || sub_count ||
            !samples || samples > 16 ||
            (planar != PLANARCONFIG_CONTIG && planar != PLANARCONFIG_SEPARATE) ||
            !(((format == SAMPLEFORMAT_INT || format == SAMPLEFORMAT_UINT) &&
               (bits == 16 || bits == 32)) ||
              (format == SAMPLEFORMAT_IEEEFP && (bits == 32 || bits == 64))) ||
            (compression != COMPRESSION_NONE && compression != COMPRESSION_LZW &&
             compression != COMPRESSION_ADOBE_DEFLATE &&
             compression != COMPRESSION_DEFLATE)) break;
        uint64_t block = TIFFIsTiled(tiff) ? TIFFTileSize64(tiff)
                                         : TIFFStripSize64(tiff);
        uint32_t count = TIFFIsTiled(tiff) ? TIFFNumberOfTiles(tiff)
                                         : TIFFNumberOfStrips(tiff);
        if (!block || block > MAX_BLOCK_BYTES || !count || count > MAX_BLOCKS ||
            result->directory_buffers > UINT64_MAX - block) break;
        if (block > result->largest_decoded) result->largest_decoded = block;
        result->directory_buffers += block;
        int bad_block = 0;
        for (uint32_t i = 0; i < count; ++i) {
            if ((i % 1024) == 0 && cancelled(user)) {
                status = 2; bad_block = 1; break;
            }
            int error = 0;
            uint64_t bytes = TIFFGetStrileByteCountWithErr(tiff, i, &error);
            if (error) { bad_block = 1; break; }
            uint64_t start = TIFFGetStrileOffsetWithErr(tiff, i, &error);
            if (error || !bytes || start > file_bytes || bytes > file_bytes - start) {
                bad_block = 1; break;
            }
            if (bytes > result->largest_encoded) result->largest_encoded = bytes;
        }
        if (bad_block) break;
        if (TIFFLastDirectory(tiff)) { status = 1; break; }
        if (!TIFFReadDirectory(tiff)) break;
    }
    TIFFClose(tiff);
    return status;
}
