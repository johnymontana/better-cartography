/* GDAL 3.13's CPLHTTPFetchEx suppresses progress while response length is
 * unknown. Use its existing libcurl dependency directly so blocked headers
 * remain cancellable. The response uses CPLHTTPDestroyResult-compatible
 * allocation and never includes a credential-bearing URL in diagnostics. */
#include <cpl_http.h>
#include <cpl_string.h>
#include <curl/curl.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

#define HEADER_LIMIT (64 * 1024)
#define HEADER_COUNT 256

struct Request {
    CPLHTTPResult *result;
    GDALProgressFunc progress;
    void *progress_arg;
    size_t header_bytes;
    size_t header_count;
    CURL *require_partial;
    int rejected_full;
};

static pthread_once_t curl_once = PTHREAD_ONCE_INIT;
static CURLcode curl_initialization = CURLE_FAILED_INIT;
static void initialize_curl(void) {
    curl_initialization = curl_global_init(CURL_GLOBAL_DEFAULT);
}

static int progress_callback(void *user, curl_off_t total, curl_off_t now,
                             curl_off_t upload_total, curl_off_t uploaded) {
    (void)total; (void)now; (void)upload_total; (void)uploaded;
    struct Request *request = user;
    return request->progress &&
           !request->progress(0.0, NULL, request->progress_arg);
}

static size_t header_callback(char *bytes, size_t size, size_t count, void *user) {
    struct Request *request = user;
    if (size && count > SIZE_MAX / size) return 0;
    size_t length = size * count;
    if (length > HEADER_LIMIT - request->header_bytes ||
        memchr(bytes, '\0', length) ||
        progress_callback(user, 0, 0, 0, 0)) return 0;
    request->header_bytes += length;
    if (length >= 5 && memcmp(bytes, "HTTP/", 5) == 0) {
        /* Keep only the final response's fields, including duplicate fields. */
        for (size_t i = 0; i < request->header_count; ++i) {
            free(request->result->papszHeaders[i]);
            request->result->papszHeaders[i] = NULL;
        }
        request->header_count = 0;
        return length;
    }
    /* Window reads must never deliver an unsolicited full body to the
     * write callback, even for a short object. Keep the response headers
     * so the caller can explain the changed budget. */
    if (request->require_partial &&
        ((length == 2 && memcmp(bytes, "\r\n", 2) == 0) ||
         (length == 1 && bytes[0] == '\n'))) {
        long status = 0;
        curl_easy_getinfo(request->require_partial, CURLINFO_RESPONSE_CODE, &status);
        if (status == 200) {
            request->rejected_full = 1;
            return 0;
        }
    }
    const char *colon = memchr(bytes, ':', length);
    if (!colon) {
        /* Do not silently ignore folded or malformed metadata. */
        return (length == 2 && memcmp(bytes, "\r\n", 2) == 0) ||
                       (length == 1 && bytes[0] == '\n') ? length : 0;
    }
    if (colon == bytes) return 0;
    for (const char *p = bytes; p < colon; ++p) {
        unsigned char c = (unsigned char)*p;
        if (!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
              (c >= '0' && c <= '9') || strchr("!#$%&'*+-.^_`|~", c))) return 0;
    }
    if (request->header_count == HEADER_COUNT) return 0;
    size_t trimmed = length;
    while (trimmed && (bytes[trimmed - 1] == '\r' || bytes[trimmed - 1] == '\n'))
        --trimmed;
    char *line = malloc(trimmed + 1);
    if (!line) return 0;
    memcpy(line, bytes, trimmed);
    line[colon - bytes] = '=';
    line[trimmed] = '\0';
    request->result->papszHeaders[request->header_count++] = line;
    return length;
}

/* `head` asks for the headers only (HEAD): carto-data's acquisition client
 * (src/http.rs, #336) learns a file's size and validator without a body.
 * `follow` 0 returns a redirect as it is (status and Location), so the
 * caller decides where it may go (#349: a service's requests stay on its
 * own authority). */
CPLHTTPResult *carto_http_fetch(
    const char *url, const char *headers, GDALProgressFunc progress,
    void *progress_arg, CPLHTTPFetchWriteFunc write, void *write_arg,
    long *http_status, int head, int follow, long *sent, long *received, int require_partial,
    const char *aws_userpwd, const char *aws_scope) {
    *http_status = 0;
    pthread_once(&curl_once, initialize_curl);
    if (curl_initialization != CURLE_OK) return NULL;
    CPLHTTPResult *result = calloc(1, sizeof(*result));
    if (!result) return NULL;
    result->papszHeaders = calloc(HEADER_COUNT + 1, sizeof(char *));
    if (!result->papszHeaders) { free(result); return NULL; }
    struct Request request = {result, progress, progress_arg, 0, 0, NULL, 0};
    CURL *curl = curl_easy_init();
    struct curl_slist *request_headers = NULL;
    if (!curl) { CPLHTTPDestroyResult(result); return NULL; }
    const char *next = headers;
    while (*next) {
        const char *end = strstr(next, "\r\n");
        size_t length = end ? (size_t)(end - next) : strlen(next);
        if (length > HEADER_LIMIT) goto setup_failed;
        char *line = malloc(length + 1);
        if (!line) goto setup_failed;
        memcpy(line, next, length);
        line[length] = '\0';
        struct curl_slist *updated = curl_slist_append(request_headers, line);
        free(line);
        if (!updated) goto setup_failed;
        request_headers = updated;
        next += length + (end ? 2 : 0);
    }
#define SET(option, value) \
    do { if (curl_easy_setopt(curl, option, value) != CURLE_OK) goto setup_failed; } while (0)
    SET(CURLOPT_URL, url);
    SET(CURLOPT_HTTPHEADER, request_headers);
    SET(CURLOPT_PROTOCOLS_STR, "http,https");
    SET(CURLOPT_REDIR_PROTOCOLS_STR, strncasecmp(url, "https:", 6) == 0 ? "https" : "http,https");
    SET(CURLOPT_FOLLOWLOCATION, follow ? 1L : 0L);
    SET(CURLOPT_MAXREDIRS, 5L);
    SET(CURLOPT_NOSIGNAL, 1L);
    SET(CURLOPT_TIMEOUT, 30L);
    SET(CURLOPT_CONNECTTIMEOUT, 10L);
    SET(CURLOPT_NOPROGRESS, 0L);
    SET(CURLOPT_XFERINFOFUNCTION, progress_callback);
    SET(CURLOPT_XFERINFODATA, &request);
    SET(CURLOPT_WRITEFUNCTION, write);
    SET(CURLOPT_WRITEDATA, write_arg);
    SET(CURLOPT_HEADERFUNCTION, header_callback);
    SET(CURLOPT_HEADERDATA, &request);
    /* S3 Requester Pays. Use curl's SigV4 implementation for both HEAD
     * and GET. Never replay a signed operation at a redirect target. */
    if (aws_userpwd) {
        if (follow || !aws_scope) goto setup_failed;
        SET(CURLOPT_AWS_SIGV4, aws_scope);
        SET(CURLOPT_USERPWD, aws_userpwd);
    }
    if (head) SET(CURLOPT_NOBODY, 1L);
    if (require_partial) {
        SET(CURLOPT_SUPPRESS_CONNECT_HEADERS, 1L);
        request.require_partial = curl;
    }
    result->nStatus = (int)curl_easy_perform(curl);
    curl_easy_getinfo(curl, CURLINFO_RESPONSE_CODE, http_status);
    if (request.rejected_full && *http_status == 200 && result->nStatus == CURLE_WRITE_ERROR)
        result->nStatus = 0;
    if (sent) curl_easy_getinfo(curl, CURLINFO_REQUEST_SIZE, sent);
    if (received) curl_easy_getinfo(curl, CURLINFO_HEADER_SIZE, received);
    if (*http_status >= 400) {
        char diagnostic[64];
        snprintf(diagnostic, sizeof(diagnostic), "HTTP error code : %ld", *http_status);
        result->pszErrBuf = strdup(diagnostic);
    } else if (result->nStatus != 0) {
        result->pszErrBuf = strdup("terrain HTTP transfer failed");
    }
    curl_slist_free_all(request_headers);
    curl_easy_cleanup(curl);
    return result;

setup_failed:
    curl_slist_free_all(request_headers);
    curl_easy_cleanup(curl);
    CPLHTTPDestroyResult(result);
    return NULL;
}

CPLHTTPResult *carto_terrain_http_fetch(
    const char *url, const char *headers, GDALProgressFunc progress,
    void *progress_arg, CPLHTTPFetchWriteFunc write, void *write_arg,
    long *http_status) {
    return carto_http_fetch(url, headers, progress, progress_arg, write,
                            write_arg, http_status, 0, 1, NULL, NULL, 0, NULL, NULL);
}
