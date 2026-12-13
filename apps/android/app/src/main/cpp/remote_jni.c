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
