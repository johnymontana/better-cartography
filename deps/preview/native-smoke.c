/* Packaging probe; run against relocated native libraries, never the GUI. */
#include <gdal.h>
#include <cpl_conv.h>
#include <ogr_srs_api.h>
#include <mach-o/dyld.h>
#include <math.h>
#include <stdio.h>
#include <string.h>

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    char gdal_data[4096], proj_data[4096];
    if (snprintf(gdal_data, sizeof(gdal_data), "%s/gdal", argv[1]) >= (int)sizeof(gdal_data) ||
        snprintf(proj_data, sizeof(proj_data), "%s/proj", argv[1]) >= (int)sizeof(proj_data)) return 2;
    CPLSetConfigOption("GDAL_DATA", gdal_data);
    CPLSetConfigOption("PROJ_NETWORK", "OFF");
    const char *paths[] = {proj_data, NULL};
    OSRSetPROJSearchPaths(paths);
    GDALAllRegister();
    if (strcmp(GDALVersionInfo("RELEASE_NAME"), "3.13.1")) return 3;
    const char *drivers[] = {"GTiff", "COG", "MEM", "VRT", "PNG", "JPEG", "WEBP",
                             "WMS", "HTTP", "GeoJSON", "ESRI Shapefile", "GPKG", "CSV", "OpenFileGDB"};
    for (unsigned i = 0; i < sizeof(drivers)/sizeof(drivers[0]); ++i) {
        if (!GDALGetDriverByName(drivers[i])) {
            fprintf(stderr, "Missing required driver: %s\n", drivers[i]);
            return 4;
        }
    }
    OGRSpatialReferenceH geographic = OSRNewSpatialReference(NULL);
    OGRSpatialReferenceH projected = OSRNewSpatialReference(NULL);
    if (OSRSetFromUserInput(geographic, "EPSG:4326") ||
        OSRSetFromUserInput(projected, "EPSG:2056")) return 5;
    OSRSetAxisMappingStrategy(geographic, OAMS_TRADITIONAL_GIS_ORDER);
    OSRSetAxisMappingStrategy(projected, OAMS_TRADITIONAL_GIS_ORDER);
    OGRCoordinateTransformationH transform = OCTNewCoordinateTransformation(geographic, projected);
    double x = 8.25, y = 46.8;
    if (!transform || !OCTTransform(transform, 1, &x, &y, NULL) ||
        !isfinite(x) || !isfinite(y) || x < 2000000 || x > 3000000) return 6;
    OCTDestroyCoordinateTransformation(transform);
    if (OSRSetFromUserInput(projected, "EPSG:8857")) return 7;
    char *wkt = NULL;
    if (OSRExportToWkt(projected, &wkt)) return 8;
    GDALDatasetH dataset = GDALCreate(GDALGetDriverByName("GTiff"), "/vsimem/preview.tif", 2, 2, 1, GDT_UInt16, NULL);
    double affine[6] = {10, 2, 0, 20, 0, -2};
    unsigned short pixels[4] = {0, 1000, 32768, 65535}, readback[4] = {0};
    if (!dataset || GDALSetProjection(dataset, wkt) != CE_None ||
        GDALSetGeoTransform(dataset, affine) != CE_None ||
        GDALRasterIO(GDALGetRasterBand(dataset, 1), GF_Write, 0, 0, 2, 2,
                     pixels, 2, 2, GDT_UInt16, 0, 0) != CE_None ||
        GDALClose(dataset) != CE_None) return 9;
    CPLFree(wkt);
    dataset = GDALOpen("/vsimem/preview.tif", GA_ReadOnly);
    if (!dataset || GDALRasterIO(GDALGetRasterBand(dataset, 1), GF_Read, 0, 0, 2, 2,
                                 readback, 2, 2, GDT_UInt16, 0, 0) != CE_None ||
        memcmp(pixels, readback, sizeof(pixels)) || !strstr(GDALGetProjectionRef(dataset), "Equal Earth")) return 10;
    if (GDALClose(dataset) != CE_None) return 11;
    OSRDestroySpatialReference(projected);
    OSRDestroySpatialReference(geographic);
    for (uint32_t i = 0; i < _dyld_image_count(); ++i) {
        const char *image = _dyld_get_image_name(i);
        if (strstr(image, "/opt/homebrew") || strstr(image, "/deps/downloads")) {
            fprintf(stderr, "External runtime image: %s\n", image);
            return 12;
        }
    }
    printf("Relocated GDAL 3.13.1: required drivers, Swiss/Earth CRS, UInt16 GeoTIFF and dyld closure PASS\n");
    return 0;
}
