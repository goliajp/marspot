#include <jni.h>
#include <limits.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "marspot_remote_client.h"

typedef struct {
    uint8_t *bytes;
    jsize len;
} Input;

static void throw_error(JNIEnv *env, const char *name, const char *message) {
    jclass type = (*env)->FindClass(env, name);
    if (type != NULL) {
        (*env)->ThrowNew(env, type, message);
    }
}

static void release_input(Input input) {
    if (input.bytes != NULL) {
        volatile uint8_t *bytes = input.bytes;
        for (jsize index = 0; index < input.len; index++) {
            bytes[index] = 0;
        }
        free(input.bytes);
    }
}

static bool copy_input(JNIEnv *env, jbyteArray array, Input *input) {
    input->len = (*env)->GetArrayLength(env, array);
    input->bytes = NULL;
    if (input->len == 0) {
        return true;
    }
    input->bytes = malloc((size_t)input->len);
    if (input->bytes == NULL) {
        throw_error(env, "java/lang/OutOfMemoryError", "Could not copy native client input");
        return false;
    }
    (*env)->GetByteArrayRegion(env, array, 0, input->len, (jbyte *)input->bytes);
    if ((*env)->ExceptionCheck(env)) {
        release_input(*input);
        return false;
    }
    return true;
}

static void throw_client_error(JNIEnv *env, uint32_t status) {
    jclass type = (*env)->FindClass(env, "com/marspot/remote/RemoteClientException");
    if (type == NULL) {
        return;
    }
    jmethodID constructor = (*env)->GetMethodID(env, type, "<init>", "(I)V");
    if (constructor == NULL) {
        return;
    }
    jthrowable error = (*env)->NewObject(env, type, constructor, (jint)status);
    if (error != NULL) {
        (*env)->Throw(env, error);
    }
}

static jbyteArray copy_output(JNIEnv *env, MarspotRemoteClient *client, uint32_t status) {
    if (status != 0) {
        throw_client_error(env, status);
        return NULL;
    }
    size_t len;
    const uint8_t *bytes = mr_native_output(client, &len);
    if (len > INT_MAX) {
        throw_error(env, "java/lang/IllegalStateException", "Native client output exceeds the JNI array limit");
        return NULL;
    }
    jbyteArray output = (*env)->NewByteArray(env, (jsize)len);
    if (output != NULL && len != 0) {
        (*env)->SetByteArrayRegion(env, output, 0, (jsize)len, (const jbyte *)bytes);
    }
    return output;
}

JNIEXPORT jlong JNICALL Java_com_marspot_remote_RemoteJni_create(JNIEnv *env, jobject self) {
    (void)env;
    (void)self;
    return (jlong)(intptr_t)mr_native_new();
}

JNIEXPORT void JNICALL Java_com_marspot_remote_RemoteJni_destroy(
    JNIEnv *env, jobject self, jlong handle
) {
    (void)env;
    (void)self;
    mr_native_free((MarspotRemoteClient *)(intptr_t)handle);
}

JNIEXPORT jbyteArray JNICALL Java_com_marspot_remote_RemoteJni_pairingOffer(
    JNIEnv *env, jobject self, jlong handle, jdouble unix_ms, jbyteArray code
) {
    (void)self;
    Input input;
    if (!copy_input(env, code, &input)) {
        return NULL;
    }
    MarspotRemoteClient *client = (MarspotRemoteClient *)(intptr_t)handle;
    uint32_t status = mr_native_pairing_offer(client, unix_ms, input.bytes, (size_t)input.len);
    release_input(input);
    return copy_output(env, client, status);
}

JNIEXPORT jbyteArray JNICALL Java_com_marspot_remote_RemoteJni_handshake(
    JNIEnv *env, jobject self, jlong handle, jint step, jbyteArray bytes
) {
    (void)self;
    Input input;
    if (!copy_input(env, bytes, &input)) {
        return NULL;
    }
    MarspotRemoteClient *client = (MarspotRemoteClient *)(intptr_t)handle;
    uint32_t status = mr_native_handshake(client, (uint32_t)step, input.bytes, (size_t)input.len);
    release_input(input);
    return copy_output(env, client, status);
}

JNIEXPORT jbyteArray JNICALL Java_com_marspot_remote_RemoteJni_sayHello(
    JNIEnv *env, jobject self, jlong handle, jdouble now_ms
) {
    (void)self;
    MarspotRemoteClient *client = (MarspotRemoteClient *)(intptr_t)handle;
    return copy_output(env, client, mr_native_say_hello(client, now_ms));
}

JNIEXPORT jbyteArray JNICALL Java_com_marspot_remote_RemoteJni_follow(
    JNIEnv *env, jobject self, jlong handle, jdouble now_ms, jbyteArray session,
    jboolean subscribe, jboolean has_cursor, jlong epoch, jlong revision
) {
    (void)self;
    Input input;
    if (!copy_input(env, session, &input)) {
        return NULL;
    }
    MarspotRemoteClient *client = (MarspotRemoteClient *)(intptr_t)handle;
    uint32_t status = mr_native_follow(client, now_ms, subscribe, input.bytes, (size_t)input.len,
                                       has_cursor, (uint64_t)epoch, (uint64_t)revision);
    release_input(input);
    return copy_output(env, client, status);
}

JNIEXPORT jbyteArray JNICALL Java_com_marspot_remote_RemoteJni_receive(
    JNIEnv *env, jobject self, jlong handle, jdouble now_ms, jbyteArray frame
) {
    (void)self;
    Input input;
    if (!copy_input(env, frame, &input)) {
        return NULL;
    }
    MarspotRemoteClient *client = (MarspotRemoteClient *)(intptr_t)handle;
    uint32_t status = mr_native_receive(client, now_ms, input.bytes, (size_t)input.len);
    release_input(input);
    return copy_output(env, client, status);
}

JNIEXPORT jlong JNICALL Java_com_marspot_remote_RemoteJni_reconnectDelayMs(
    JNIEnv *env, jobject self, jint attempt, jdouble spread
) {
    (void)env;
    (void)self;
    return attempt < 0 ? -1 : (jlong)mr_reconnect_delay_ms((uint32_t)attempt, spread);
}

typedef struct {
    JavaVM *vm;
    jobject trust;
    jmethodID verify;
    MarspotRemoteLink *link;
} Link;

static uint32_t refuse(uint8_t *reason, size_t cap, size_t *reason_len, const char *why) {
    size_t len = strlen(why);
    if (len > cap) {
        len = cap;
    }
    memcpy(reason, why, len);
    *reason_len = len;
    return 1;
}

static jobjectArray chain_array(JNIEnv *env, const uint8_t *const *der, const size_t *der_len, size_t count) {
    jclass bytes = (*env)->FindClass(env, "[B");
    if (bytes == NULL || count > INT_MAX) {
        return NULL;
    }
    jobjectArray chain = (*env)->NewObjectArray(env, (jsize)count, bytes, NULL);
    (*env)->DeleteLocalRef(env, bytes);
    for (size_t index = 0; chain != NULL && index < count; index++) {
        if (der_len[index] > INT_MAX) {
            return NULL;
        }
        jbyteArray cert = (*env)->NewByteArray(env, (jsize)der_len[index]);
        if (cert == NULL) {
            return NULL;
        }
        (*env)->SetByteArrayRegion(env, cert, 0, (jsize)der_len[index], (const jbyte *)der[index]);
        (*env)->SetObjectArrayElement(env, chain, (jsize)index, cert);
        (*env)->DeleteLocalRef(env, cert);
    }
    return chain;
}

// called on grpcx's connection thread, which the JVM does not know
static uint32_t check_chain(
    void *context, const uint8_t *const *der, const size_t *der_len, size_t count,
    const uint8_t *name, size_t name_len, uint8_t *reason, size_t reason_cap, size_t *reason_len
) {
    Link *link = context;
    JNIEnv *env;
    bool attached = false;
    if ((*link->vm)->GetEnv(link->vm, (void **)&env, JNI_VERSION_1_6) == JNI_EDETACHED) {
        if ((*link->vm)->AttachCurrentThread(link->vm, &env, NULL) != JNI_OK) {
            return refuse(reason, reason_cap, reason_len, "the platform trust check could not run");
        }
        attached = true;
    }
    uint32_t verdict = 1;
    *reason_len = 0;
    char host[256];
    jobjectArray chain = NULL;
    jstring jhost = NULL;
    if (name_len >= sizeof host || count == 0) {
        verdict = refuse(reason, reason_cap, reason_len, "the relay name or chain is unusable");
        goto done;
    }
    memcpy(host, name, name_len);
    host[name_len] = '\0';
    chain = chain_array(env, der, der_len, count);
    jhost = chain == NULL ? NULL : (*env)->NewStringUTF(env, host);
    if (jhost == NULL) {
        (*env)->ExceptionClear(env);
        verdict = refuse(reason, reason_cap, reason_len, "the platform trust check could not run");
        goto done;
    }
    jstring why = (*env)->CallObjectMethod(env, link->trust, link->verify, chain, jhost);
    if ((*env)->ExceptionCheck(env)) {
        (*env)->ExceptionClear(env);
        verdict = refuse(reason, reason_cap, reason_len, "the platform trust check failed");
    } else if (why == NULL) {
        verdict = 0;
    } else {
        const char *text = (*env)->GetStringUTFChars(env, why, NULL);
        verdict = refuse(reason, reason_cap, reason_len, text == NULL ? "the platform refused the relay" : text);
        if (text != NULL) {
            (*env)->ReleaseStringUTFChars(env, why, text);
        }
        (*env)->DeleteLocalRef(env, why);
    }
done:
    if (chain != NULL) {
        (*env)->DeleteLocalRef(env, chain);
    }
    if (jhost != NULL) {
        (*env)->DeleteLocalRef(env, jhost);
    }
    if (attached) {
        (*link->vm)->DetachCurrentThread(link->vm);
    }
    return verdict;
}

static void throw_link_error(JNIEnv *env, uint32_t status, const uint8_t *text, size_t len) {
    jclass type = (*env)->FindClass(env, "com/marspot/remote/LinkException");
    if (type == NULL) {
        return;
    }
    jmethodID constructor = (*env)->GetMethodID(env, type, "<init>", "(I[BZ)V");
    jbyteArray reason = len > INT_MAX ? NULL : (*env)->NewByteArray(env, (jsize)len);
    if (constructor == NULL || reason == NULL) {
        return;
    }
    if (len != 0) {
        (*env)->SetByteArrayRegion(env, reason, 0, (jsize)len, (const jbyte *)text);
    }
    jthrowable error = (*env)->NewObject(env, type, constructor, (jint)status, reason,
                                         (jboolean)(mr_link_retryable(status) != 0));
    if (error != NULL) {
        (*env)->Throw(env, error);
    }
}

static void throw_link_failure(JNIEnv *env, Link *link, uint32_t status) {
    size_t len;
    const uint8_t *text = mr_link_failure(link->link, &len);
    throw_link_error(env, status, text, len);
}

JNIEXPORT jlong JNICALL Java_com_marspot_remote_LinkJni_create(JNIEnv *env, jobject self, jobject trust) {
    (void)self;
    Link *link = calloc(1, sizeof *link);
    if (link == NULL) {
        throw_error(env, "java/lang/OutOfMemoryError", "Could not allocate the relay link");
        return 0;
    }
    jclass type = (*env)->GetObjectClass(env, trust);
    link->verify = (*env)->GetMethodID(env, type, "verify", "([[BLjava/lang/String;)Ljava/lang/String;");
    if (link->verify == NULL || (*env)->GetJavaVM(env, &link->vm) != JNI_OK) {
        free(link);
        return 0;
    }
    link->trust = (*env)->NewGlobalRef(env, trust);
    link->link = mr_link_new(check_chain, link);
    return (jlong)(intptr_t)link;
}

JNIEXPORT void JNICALL Java_com_marspot_remote_LinkJni_free(JNIEnv *env, jobject self, jlong handle) {
    (void)self;
    Link *link = (Link *)(intptr_t)handle;
    mr_link_free(link->link);
    (*env)->DeleteGlobalRef(env, link->trust);
    free(link);
}

JNIEXPORT void JNICALL Java_com_marspot_remote_LinkJni_connect(
    JNIEnv *env, jobject self, jlong handle, jbyteArray relay, jbyteArray route
) {
    (void)self;
    Link *link = (Link *)(intptr_t)handle;
    Input address;
    Input path;
    if (!copy_input(env, relay, &address)) {
        return;
    }
    if (!copy_input(env, route, &path)) {
        release_input(address);
        return;
    }
    uint32_t status = mr_link_connect(link->link, address.bytes, (size_t)address.len, path.bytes, (size_t)path.len);
    release_input(address);
    release_input(path);
    if (status != 0) {
        throw_link_failure(env, link, status);
    }
}

JNIEXPORT void JNICALL Java_com_marspot_remote_LinkJni_send(
    JNIEnv *env, jobject self, jlong handle, jbyteArray message
) {
    (void)self;
    Link *link = (Link *)(intptr_t)handle;
    Input input;
    if (!copy_input(env, message, &input)) {
        return;
    }
    uint32_t status = mr_link_send(link->link, input.bytes, (size_t)input.len);
    release_input(input);
    if (status != 0) {
        throw_link_failure(env, link, status);
    }
}

JNIEXPORT jbyteArray JNICALL Java_com_marspot_remote_LinkJni_receive(JNIEnv *env, jobject self, jlong handle) {
    (void)self;
    Link *link = (Link *)(intptr_t)handle;
    uint32_t status = mr_link_receive(link->link);
    size_t len;
    const uint8_t *bytes = mr_link_received(link->link, &len);
    if (status != 0) {
        throw_link_error(env, status, bytes, len);
        return NULL;
    }
    if (len > INT_MAX) {
        throw_error(env, "java/lang/IllegalStateException", "Relay message exceeds the JNI array limit");
        return NULL;
    }
    jbyteArray output = (*env)->NewByteArray(env, (jsize)len);
    if (output != NULL && len != 0) {
        (*env)->SetByteArrayRegion(env, output, 0, (jsize)len, (const jbyte *)bytes);
    }
    return output;
}

JNIEXPORT void JNICALL Java_com_marspot_remote_LinkJni_close(JNIEnv *env, jobject self, jlong handle) {
    (void)env;
    (void)self;
    mr_link_close(((Link *)(intptr_t)handle)->link);
}
