/* Native iOS prefix probe. Run via deps/native/smoke.sh. */
#include <CommonCrypto/CommonDigest.h>
#include <cpl_conv.h>
#include <cpl_error.h>
#include <cpl_string.h>
#include <gdal.h>
#include <geos_c.h>
#include <ogr_api.h>
#include <ogr_srs_api.h>
#include <proj.h>
#include <tiffio.h>

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <TargetConditionals.h>

static int fail(const char *what) {
    fprintf(stderr, "FAIL: %s (last GDAL error: %s)\n", what, CPLGetLastErrorMsg());
    return 1;
}

/* The drivers the engine names, plus the PL-10 codecs. */
static const char *const REQUIRED_DRIVERS[] = {
    "GTiff", "COG", "MEM", "VRT", "PNG", "JPEG", "WEBP",
    "GeoJSON", "ESRI Shapefile", "GPKG", "SQLite", "CSV",
    "OpenFileGDB", "GPX", "GML", "FlatGeobuf",
};

static int is_file(const char *path) {
    struct stat info;
    return stat(path, &info) == 0 && S_ISREG(info.st_mode);
}

static int check_proj(const char *proj_data) {
    PJ_INFO info = proj_info();
    printf("PROJ version: %s (%s)\n", info.version, info.release);

    if (strcmp(info.version, EXPECTED_PROJ)) return fail("unexpected PROJ version");
    const char *env = getenv("PROJ_DATA");
    printf("PROJ_DATA: %s\n", env ? env : "(unset)");
    if (!env || strcmp(env, proj_data) != 0) return fail("PROJ_DATA is not <share>/proj");

    /* No search path is set in code: PROJ must find proj.db through the
     * PROJ_DATA variable alone. Nothing is compiled in (EMBED_PROJ_DATA_PATH
     * is off). */
    PJ_CONTEXT *context = proj_context_create();
    proj_context_set_enable_network(context, 0);
    const char *database = proj_context_get_database_path(context);
    if (!database) return fail("PROJ found no proj.db");
    printf("proj.db path: %s\n", database);
    if (strncmp(database, proj_data, strlen(proj_data)) || strcmp(database + strlen(proj_data), "/proj.db"))
        return fail("proj.db was opened from outside the prefix");
    /* One call per printf: the context reuses the buffer it returns. */
    printf("proj.db PROJ.VERSION: %s\n",
           proj_context_get_database_metadata(context, "PROJ.VERSION"));
    printf("proj.db EPSG.VERSION: %s\n",
           proj_context_get_database_metadata(context, "EPSG.VERSION"));

    /* WGS 84 to NAD83 / UTM zone 12N (the Tetons sample's CRS): Grand Teton.
     * The expected value is what the Mac returns for the
     * proj.db with no grid files beside it:
     *   echo 43.7410 -110.8024 | PROJ_DATA=<prefix>/share/proj cs2cs EPSG:4326 EPSG:26912
     * With Homebrew's grid files PROJ picks a Wyoming grid operation instead
     * and the result moves by about 0.3 m. */
    PJ *operation = proj_create_crs_to_crs(context, "EPSG:4326", "EPSG:26912", NULL);
    if (!operation) return fail("proj_create_crs_to_crs EPSG:4326 to EPSG:26912");
    PJ *visual = proj_normalize_for_visualization(context, operation);
    proj_destroy(operation);
    if (!visual) return fail("proj_normalize_for_visualization");
    PJ_COORD point = proj_coord(-110.8024, 43.7410, 0, 0);
    point = proj_trans(visual, PJ_FWD, point);
    proj_destroy(visual);
    proj_context_destroy(context);
    printf("PROJ transform: lon -110.8024 lat 43.7410 -> E %.6f N %.6f (EPSG:26912)\n",
           point.xy.x, point.xy.y);
    if (!(fabs(point.xy.x - 515911.159152) < 0.001 && fabs(point.xy.y - 4843125.905646) < 0.001))
        return fail("the UTM 12N coordinate is not 515911.159152 E, 4843125.905646 N");
    return 0;
}

static int check_drivers(void) {
    printf("GDAL version: %s\n", GDALVersionInfo("RELEASE_NAME"));
    if (strcmp(GDALVersionInfo("RELEASE_NAME"), EXPECTED_GDAL)) return fail("unexpected GDAL version");
    int count = GDALGetDriverCount();
    printf("GDAL driver count: %d\n", count);
    printf("GDAL drivers:");
    for (int i = 0; i < count; ++i) printf(" %s", GDALGetDriverShortName(GDALGetDriver(i)));
    printf("\n");
    for (size_t i = 0; i < sizeof(REQUIRED_DRIVERS) / sizeof(REQUIRED_DRIVERS[0]); ++i) {
        if (!GDALGetDriverByName(REQUIRED_DRIVERS[i])) {
            fprintf(stderr, "FAIL: missing required driver %s\n", REQUIRED_DRIVERS[i]);
            return 1;
        }
    }
    printf("required drivers: all %zu present\n",
           sizeof(REQUIRED_DRIVERS) / sizeof(REQUIRED_DRIVERS[0]));
    return 0;
}

/* GDAL with PROJ (EPSG lookup through proj.db) and libtiff (Deflate). */
static int check_geotiff(void) {
    OGRSpatialReferenceH utm = OSRNewSpatialReference(NULL);
    if (OSRImportFromEPSG(utm, 26912) != OGRERR_NONE) return fail("OSRImportFromEPSG(26912)");
    char *wkt = NULL;
    if (OSRExportToWkt(utm, &wkt) != OGRERR_NONE) return fail("OSRExportToWkt");

    char **options = CSLSetNameValue(NULL, "COMPRESS", "DEFLATE");
    options = CSLSetNameValue(options, "PREDICTOR", "3");
    GDALDatasetH dataset = GDALCreate(GDALGetDriverByName("GTiff"), "/vsimem/smoke.tif",
                                      2, 2, 1, GDT_Float32, options);
    CSLDestroy(options);
    double transform[6] = {499980.0, 30.0, 0.0, 4866450.0, 0.0, -30.0};
    float pixels[4] = {1800.5f, 2400.25f, 3100.0f, 4197.0f}, readback[4] = {0};
    if (!dataset || GDALSetProjection(dataset, wkt) != CE_None ||
        GDALSetGeoTransform(dataset, transform) != CE_None ||
        GDALRasterIO(GDALGetRasterBand(dataset, 1), GF_Write, 0, 0, 2, 2, pixels, 2, 2,
                     GDT_Float32, 0, 0) != CE_None ||
        GDALClose(dataset) != CE_None)
        return fail("write a Deflate Float32 GeoTIFF to /vsimem");
    CPLFree(wkt);
    OSRDestroySpatialReference(utm);

    /* Through a VRT, to exercise that driver. */
    const char *vrt =
        "<VRTDataset rasterXSize=\"2\" rasterYSize=\"2\">"
        "<VRTRasterBand dataType=\"Float32\" band=\"1\"><SimpleSource>"
        "<SourceFilename>/vsimem/smoke.tif</SourceFilename><SourceBand>1</SourceBand>"
        "</SimpleSource></VRTRasterBand></VRTDataset>";
    dataset = GDALOpen(vrt, GA_ReadOnly);
    if (!dataset || strcmp(GDALGetDriverShortName(GDALGetDatasetDriver(dataset)), "VRT") != 0 ||
        GDALRasterIO(GDALGetRasterBand(dataset, 1), GF_Read, 0, 0, 2, 2, readback, 2, 2,
                     GDT_Float32, 0, 0) != CE_None ||
        memcmp(pixels, readback, sizeof(pixels)) != 0)
        return fail("read the GeoTIFF back through a VRT");
    GDALClose(dataset);

    dataset = GDALOpen("/vsimem/smoke.tif", GA_ReadOnly);
    if (!dataset || !strstr(GDALGetProjectionRef(dataset), "UTM zone 12N"))
        return fail("the GeoTIFF lost its CRS");
    const char *compression = GDALGetMetadataItem(dataset, "COMPRESSION", "IMAGE_STRUCTURE");
    printf("GeoTIFF: Float32 %s round trip through GTiff and VRT, CRS kept\n",
           compression ? compression : "?");
    GDALClose(dataset);
    VSIUnlink("/vsimem/smoke.tif");
    return 0;
}

/* GPKG needs the SDK's SQLite with R-tree at run time; the buffer needs GEOS. */
static int check_vector(void) {
    GDALDatasetH dataset = GDALCreate(GDALGetDriverByName("GPKG"), "/vsimem/smoke.gpkg",
                                      0, 0, 0, GDT_Unknown, NULL);
    if (!dataset) return fail("create a GeoPackage in /vsimem");
    OGRSpatialReferenceH wgs84 = OSRNewSpatialReference(NULL);
    OSRImportFromEPSG(wgs84, 4326);
    OSRSetAxisMappingStrategy(wgs84, OAMS_TRADITIONAL_GIS_ORDER);
    OGRLayerH layer = GDALDatasetCreateLayer(dataset, "peaks", wgs84, wkbPoint, NULL);
    OSRDestroySpatialReference(wgs84);
    if (!layer) return fail("create a GeoPackage layer");
    OGRFieldDefnH field = OGR_Fld_Create("name", OFTString);
    OGR_L_CreateField(layer, field, TRUE);
    OGR_Fld_Destroy(field);
    OGRFeatureH feature = OGR_F_Create(OGR_L_GetLayerDefn(layer));
    OGRGeometryH point = OGR_G_CreateGeometry(wkbPoint);
    OGR_G_SetPoint_2D(point, 0, -110.8024, 43.7410);
    OGR_F_SetFieldString(feature, 0, "Grand Teton");
    OGR_F_SetGeometry(feature, point);
    if (OGR_L_CreateFeature(layer, feature) != OGRERR_NONE) return fail("insert a feature");
    OGR_F_Destroy(feature);

    OGRGeometryH buffer = OGR_G_Buffer(point, 0.5, 8);
    if (!buffer) return fail("OGR_G_Buffer (GDAL was built without GEOS?)");
    double area = OGR_G_Area(buffer);
    OGR_G_DestroyGeometry(buffer);
    OGR_G_DestroyGeometry(point);
    if (GDALClose(dataset) != CE_None) return fail("close the GeoPackage");

    dataset = GDALOpenEx("/vsimem/smoke.gpkg", GDAL_OF_VECTOR, NULL, NULL, NULL);
    if (!dataset) return fail("reopen the GeoPackage");
    layer = GDALDatasetGetLayerByName(dataset, "peaks");
    if (!layer) return fail("reopen the peaks layer");
    /* A spatial filter goes through the layer's R-tree index. */
    OGR_L_SetSpatialFilterRect(layer, -111.0, 43.0, -110.0, 44.0);
    long long matched = (long long)OGR_L_GetFeatureCount(layer, TRUE);
    OGRLayerH index = GDALDatasetExecuteSQL(
        dataset, "SELECT count(*) FROM sqlite_master WHERE name = 'rtree_peaks_geom'", NULL, NULL);
    int has_index = 0;
    if (index) {
        OGRFeatureH row = OGR_L_GetNextFeature(index);
        if (row) {
            has_index = OGR_F_GetFieldAsInteger(row, 0);
            OGR_F_Destroy(row);
        }
        GDALDatasetReleaseResultSet(dataset, index);
    }
    GDALClose(dataset);
    VSIUnlink("/vsimem/smoke.gpkg");
    printf("GeoPackage: %lld feature in the spatial filter, R-tree index %s; GEOS buffer area %.4f\n",
           matched, has_index ? "present" : "MISSING", area);
    if (matched != 1 || !has_index) return fail("GeoPackage spatial index");
    if (!(area > 0.7 && area < 0.8)) return fail("GEOS buffer area is not about pi/4");
    return 0;
}

static int check_database(const char *path) {
    unsigned char *data = malloc(EXPECTED_SIZE);
    if (!data) return fail("allocating proj.db buffer");
    FILE *file = fopen(path, "rb");
    if (!file) return fail("reading proj.db");
    if (fread(data, 1, EXPECTED_SIZE, file) != EXPECTED_SIZE || fgetc(file) != EOF || ferror(file))
        return fail("proj.db size does not match the manifest");
    fclose(file);
    unsigned char digest[CC_SHA256_DIGEST_LENGTH];
    CC_SHA256(data, EXPECTED_SIZE, digest);
    free(data);
    char hex[2 * CC_SHA256_DIGEST_LENGTH + 1];
    for (size_t i = 0; i < sizeof(digest); ++i)
        snprintf(hex + i * 2, 3, "%02x", digest[i]);
    printf("proj.db SHA-256: %s\n", hex);
    if (strcmp(hex, EXPECTED_SHA256)) return fail("proj.db SHA-256 does not match the manifest");
    return 0;
}

/* Read the samples, not just the image headers: libtiff resolves the actual
 * codec lazily. See testdata/codecs/generate.sh for the source colours. */
static int check_codec(const char *path) {
    const char *name = strrchr(path, '/');
    name = name ? name + 1 : path;
    const int rgb[] = {32, 96, 192};
    int bands = strncmp(name, "CCITT", 5) == 0 ? 1 : 3;
    GDALDatasetH image = GDALOpen(path, GA_ReadOnly);
    if (!image || GDALGetRasterXSize(image) != 16 || GDALGetRasterYSize(image) != 16 ||
        GDALGetRasterCount(image) != bands)
        return fail(name);
    const char *codec = GDALGetDriverShortName(GDALGetDatasetDriver(image));
    if (!strcmp(codec, "GTiff")) {
        codec = GDALGetMetadataItem(image, "COMPRESSION", "IMAGE_STRUCTURE");
        if (!codec) codec = "NONE";
        if (strncmp(name, codec, strlen(codec)) || strcmp(name + strlen(codec), ".tif"))
            return fail(name);
    }
    const int tolerance = (!strcmp(codec, "JPEG") || !strcmp(codec, "WEBP")) ? 4 : 0;
    for (int b = 0; b < bands; ++b) {
        unsigned char pixels[16 * 16];
        if (GDALRasterIO(GDALGetRasterBand(image, b + 1), GF_Read, 0, 0, 16, 16,
                         pixels, 16, 16, GDT_Byte, 0, 0) != CE_None)
            return fail(name);
        for (size_t i = 0; i < sizeof(pixels); ++i) {
            if (bands == 1 ? pixels[i] != 1 : abs(pixels[i] - rgb[b]) > tolerance)
                return fail(name);
        }
    }
    if (GDALClose(image) != CE_None) return fail(name);
    printf("codec %s: ok\n", name);
    return 0;
}

int main(int argc, char **argv) {
    if (argc != 16) {
        fprintf(stderr, "usage: native-smoke <prefix>/share <14 codec fixtures>\n");
        return 2;
    }
    char gdal_data[4096], proj_data[4096], xsd[4096], proj_db[4096];
    snprintf(gdal_data, sizeof(gdal_data), "%s/gdal", argv[1]);
    snprintf(proj_data, sizeof(proj_data), "%s/proj", argv[1]);
    snprintf(xsd, sizeof(xsd), "%s/gdalvrt.xsd", gdal_data);
    snprintf(proj_db, sizeof(proj_db), "%s/proj.db", proj_data);
    /* The engine refuses to start without these two files (carto-data
     * runtime.rs). */
    if (!is_file(xsd)) return fail("share/gdal/gdalvrt.xsd is missing");
    if (!is_file(proj_db)) return fail("share/proj/proj.db is missing");

    /* Where this ran: CoreSimulator sets these for a simulator process. */
    const char *device = getenv("SIMULATOR_DEVICE_NAME");
    const char *runtime = getenv("SIMULATOR_RUNTIME_VERSION");
    printf("platform: %s, device: %s, iOS runtime: %s\n",
           TARGET_OS_SIMULATOR ? "iOS simulator" : "iOS device",
           device ? device : "(not a simulator)", runtime ? runtime : "?");

    printf("GEOS version: %s\n", GEOSversion());
    printf("libtiff: %s\n", strtok(strdup(TIFFGetVersion()), "\n"));
    if (check_database(proj_db)) return 1;
    if (check_proj(proj_data)) return 1;

    CPLSetConfigOption("GDAL_DATA", gdal_data);
    GDALAllRegister();
    if (check_drivers()) return 1;
    if (check_geotiff()) return 1;
    if (check_vector()) return 1;
    for (int i = 2; i < argc; ++i) {
        if (check_codec(argv[i])) return 1;
    }
    printf("native-smoke: PASS\n");
    return 0;
}
