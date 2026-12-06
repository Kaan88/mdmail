#include <sys/types.h>
#include <netinet/in.h>
#include <arpa/nameser.h>
#include <netdb.h>
#include <resolv.h>
#include <stdint.h>

typedef void (*record_fn)(void *, const unsigned char *, size_t, uint16_t, uint16_t, uint16_t);

/* The system resolver handles nameserver selection, timeouts and TCP fallback.
 * Only answer records of the requested type are handed to Rust. */
int mdmail_dns_records(const char *name, int type, record_fn emit, void *context) {
    unsigned char response[65535];
    int length = res_query(name, ns_c_in, type, response, sizeof(response));
    if (length < 0) return h_errno == HOST_NOT_FOUND || h_errno == NO_DATA ? 0 : -1;
    if ((size_t)length > sizeof(response)) return -1;

    ns_msg message;
    if (ns_initparse(response, length, &message) < 0) return -1;
    for (int i = 0; i < ns_msg_count(message, ns_s_an); ++i) {
        ns_rr rr;
        if (ns_parserr(&message, ns_s_an, i, &rr) < 0) return -1;
        if ((int)ns_rr_type(rr) != type || ns_rr_class(rr) != ns_c_in) continue;
        const unsigned char *data = ns_rr_rdata(rr);
        size_t size = ns_rr_rdlen(rr);
        if (type == ns_t_txt) emit(context, data, size, 0, 0, 0);
        if (type == ns_t_srv && size >= 7) {
            char target[NS_MAXDNAME];
            int used = dn_expand(response, response + length, data + 6, target, sizeof(target));
            if (used < 0 || (size_t)used != size - 6) continue;
            const unsigned char *end = (const unsigned char *)target;
            while (*end) ++end;
            emit(context, (const unsigned char *)target, end - (const unsigned char *)target,
                 ns_get16(data), ns_get16(data + 2), ns_get16(data + 4));
        }
    }
    return 0;
}
