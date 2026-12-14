#ifndef MARSPOT_REMOTE_CLIENT_H
#define MARSPOT_REMOTE_CLIENT_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct RemoteClient MarspotRemoteClient;

MarspotRemoteClient *mr_native_new(void);
void mr_native_free(MarspotRemoteClient *client);

// One operation at a time per handle. Inputs cannot alias the handle's output.
// Operations return zero on success. Copy output before the next operation.
const uint8_t *mr_native_output(const MarspotRemoteClient *client, size_t *len);

// Input is the UTF-8 pairing code. The wall clock is Unix milliseconds.
// Output is the route (16 bytes), the studio identity (32 bytes), and the
// UTF-8 relay authority (host:port). Status 14 means the offer expired.
// The core keeps the key until the next handshake step or handle release.
uint32_t mr_native_pairing_offer(MarspotRemoteClient *, double unix_ms, const uint8_t *, size_t);

// Step 1 takes the host identity, device ephemeral public key, and nonce
// (32 bytes each), followed by mode 0 and the device ID, or mode 1, the
// pairing key (32 bytes), device public key (65 bytes) and device ID.
// Step 2 takes the X25519 shared secret (32 bytes) and message 2. It gives
// the challenge to sign. Step 3 takes its P-256 signature (64 bytes, r || s).
// To reconnect after receiving the authenticated protocol hello, keep the
// same handle and begin on a fresh transport at step 4, which takes a fresh
// ephemeral public key and nonce (32 bytes each). Step 5 has the same input
// as step 2 and returns message 3 directly. The resume ticket stays in memory.
// Step 6 consumes a decoded pairing offer to start the handshake. It takes the
// ephemeral public key (32 bytes), nonce (32), device public key (65) and ID.
uint32_t mr_native_handshake(MarspotRemoteClient *, uint32_t step, const uint8_t *, size_t);

// Send operations return one or more frames, each with a big-endian u32 length.
// The clock is monotonic, elapsed milliseconds including time spent asleep.
uint32_t mr_native_say_hello(MarspotRemoteClient *, double now_ms);

// Use an empty session for the pane list and a nonempty ID for a conversation.
uint32_t mr_native_follow(MarspotRemoteClient *, double now_ms, uint8_t follow,
                          const uint8_t *session, size_t len, uint8_t has_cursor,
                          uint64_t epoch, uint64_t rev);

// Read a page before a message sequence or expand one message in full.
// Pass a nonempty conversation ID. The reply carries the request ID back.
uint32_t mr_native_read_before(MarspotRemoteClient *, double now_ms, const uint8_t *session,
                               size_t len, uint64_t request, uint64_t before, uint32_t limit);
uint32_t mr_native_expand(MarspotRemoteClient *, double now_ms, const uint8_t *session,
                          size_t len, uint64_t request, uint64_t sequence);

// Input is one frame without the length prefix. Output is UTF-8 JSON, or empty
// at the end of a stream.
uint32_t mr_native_receive(MarspotRemoteClient *, double now_ms, const uint8_t *, size_t);

// The relay call: grpcx WebTransport to the relay from the pairing code,
// one Device call for the studio's route. Each message sent or received is
// one handshake message or one record, as the functions above make and take.
typedef struct RemoteLink MarspotRemoteLink;

// The host judges the relay's certificate chain with the platform's trust
// store and the host name: return 0 to trust it, nonzero to refuse, writing
// up to reason_cap bytes of UTF-8 reason and their count at reason_len.
// der and der_len hold count DER certificates, leaf first. Called on a
// connection thread; context stays the host's until mr_link_free returns.
typedef uint32_t (*MarspotCertCheck)(void *context, const uint8_t *const *der,
                                     const size_t *der_len, size_t count,
                                     const uint8_t *name, size_t name_len, uint8_t *reason,
                                     size_t reason_cap, size_t *reason_len);

// Link statuses: 0 success, 1 malformed input, 20 the studio is offline,
// 21 the studio refused the device, 22 the host refused the certificate,
// 23 the relay or studio ended the call, 24 the network failed or the link
// was closed. Statuses 20, 23 and 24 can mend by waiting.
MarspotRemoteLink *mr_link_new(MarspotCertCheck check, void *context);
// Free only once no call is running on the link.
void mr_link_free(MarspotRemoteLink *link);
// relay is the UTF-8 host:port, route the 16-byte route. Blocks while the
// name resolves; a TLS failure surfaces on the first receive.
uint32_t mr_link_connect(const MarspotRemoteLink *, const uint8_t *relay, size_t relay_len,
                         const uint8_t *route, size_t route_len);
// Send blocks while the call holds its share of unsent bytes.
uint32_t mr_link_send(const MarspotRemoteLink *, const uint8_t *message, size_t len);
// One thread receives. The message, or the reason the call ended, is then
// at mr_link_received until the next receive.
uint32_t mr_link_receive(const MarspotRemoteLink *);
const uint8_t *mr_link_received(const MarspotRemoteLink *, size_t *len);
// Why the last connect or send failed, for the thread that sends.
const uint8_t *mr_link_failure(const MarspotRemoteLink *, size_t *len);
// Ends the call from any thread; a blocked receive or send returns.
void mr_link_close(const MarspotRemoteLink *);
uint8_t mr_link_retryable(uint32_t status);

// Milliseconds to wait before reconnect attempt `attempt` (0 first), with
// spread in [0, 1) drawn by the host; -1 once the attempts are used up.
int64_t mr_reconnect_delay_ms(uint32_t attempt, double spread);

#ifdef __cplusplus
}
#endif
#endif
