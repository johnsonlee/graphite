#include "CGraphiteIndex.h"

#ifdef __APPLE__
#include <CommonCrypto/CommonDigest.h>
#include <limits.h>
#else
#include <openssl/sha.h>
#endif

void gindex_source_sha256(const uint8_t *bytes, size_t length, uint8_t out[32]) {
#ifdef __APPLE__
    CC_SHA256_CTX hash;
    CC_SHA256_Init(&hash);
    while (length > 0) {
        CC_LONG chunk = length > UINT_MAX ? UINT_MAX : (CC_LONG)length;
        CC_SHA256_Update(&hash, bytes, chunk);
        bytes += chunk;
        length -= chunk;
    }
    CC_SHA256_Final(out, &hash);
#else
    SHA256(bytes, length, out);
#endif
}
