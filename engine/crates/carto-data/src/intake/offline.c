/* Refuse GDAL network requests within a local intake worker, retaining the
 * library's result allocation and ownership conventions. */
#include "cpl_http.h"
#include "cpl_conv.h"

static CPLHTTPResult *deny_request(const char *url, CSLConstList options,
                                   GDALProgressFunc progress, void *progress_arg,
                                   CPLHTTPFetchWriteFunc write_fn, void *write_arg,
                                   void *user_data) {
    (void)url;
    (void)options;
    (void)progress;
    (void)progress_arg;
    (void)write_fn;
    (void)write_arg;
    (void)user_data;
    CPLHTTPResult *reply = (CPLHTTPResult *)CPLCalloc(1, sizeof(CPLHTTPResult));
    reply->nStatus = 1;
    reply->pszErrBuf = CPLStrdup("Network access is disabled for local dataset intake");
    return reply;
}

int carto_intake_push_offline(void) {
    return CPLHTTPPushFetchCallback(deny_request, NULL);
}
