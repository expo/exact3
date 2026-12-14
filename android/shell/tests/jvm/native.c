#include "dev_exact_shell_ActivityStatusTest.h"
#include "dev_exact_shell_ExactSurfaceActivity.h"
#include <stdio.h>
#include <string.h>

static jint open_calls;
static jboolean default_game;
static char lifecycle_calls[128];
static jlong worker_launch_handle;
static jboolean resumed;
static jboolean window_focused;

static jboolean focused(jlong handle) {
    return (handle == 1 || (handle != 0 && handle == worker_launch_handle)) && resumed && window_focused;
}

static void lifecycle(const char *edge, jlong handle) {
    size_t used = strlen(lifecycle_calls);
    snprintf(lifecycle_calls + used, sizeof lifecycle_calls - used, "%s:%lld;",
             edge, (long long)handle);
}
static jint key_calls;
static jint touch_calls;
static jint inset_calls;
static jint inset_rectangles[16];
static jint surface_create_calls;
static jint surface_change[3];
static jlong holder_calls[6];

static void refuse_view_report(JNIEnv *env, const char *reason) {
    jclass exception = (*env)->FindClass(env, "java/lang/IllegalStateException");
    if (exception != NULL) (*env)->ThrowNew(env, exception, reason);
}

static void report(JNIEnv *env, jobject activity, const char *reason) {
    jclass type = (*env)->GetObjectClass(env, activity);
    jmethodID status = (*env)->GetMethodID(env, type, "onNativeStatus", "(Ljava/lang/String;)V");
    if (status != NULL) {
        jstring failure = reason == NULL ? NULL : (*env)->NewStringUTF(env, reason);
        if (reason == NULL || failure != NULL) {
            (*env)->CallVoidMethod(env, activity, status, failure);
        }
    }
}

JNIEXPORT jlong JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeBoundaryFingerprint(
        JNIEnv *env, jclass type) {
    return BOUNDARY_FINGERPRINT;
}

JNIEXPORT jlong JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeOpen(
        JNIEnv *env, jclass type, jobject activity, jstring game, jobject assets, jstring files) {
    open_calls++;
    strncat(lifecycle_calls, "open;", sizeof lifecycle_calls - strlen(lifecycle_calls) - 1);
    default_game = game == NULL;
    if (default_game) return 1;
    const char *name = (*env)->GetStringUTFChars(env, game, NULL);
    if (name == NULL) return 0;
    int refused = strcmp(name, "refuse") == 0;
    int worker_refusal = strcmp(name, "refuse-from-worker") == 0;
    (*env)->ReleaseStringUTFChars(env, game, name);
    if (refused) {
        report(env, activity, "Choose a supported game.");
        return 0;
    }
    if (worker_refusal) {
        worker_launch_handle = 7;
        return worker_launch_handle;
    }
    return 1;
}

JNIEXPORT jint JNICALL Java_dev_exact_shell_ActivityStatusTest_openCalls(
        JNIEnv *env, jclass type) {
    return open_calls;
}

JNIEXPORT jstring JNICALL Java_dev_exact_shell_ActivityStatusTest_lifecycleCalls(
        JNIEnv *env, jclass type) {
    return (*env)->NewStringUTF(env, lifecycle_calls);
}

JNIEXPORT jboolean JNICALL Java_dev_exact_shell_ActivityStatusTest_openedWithDefaultGame(
        JNIEnv *env, jclass type) {
    return default_game;
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeStart(
        JNIEnv *env, jclass type, jlong handle) {
    lifecycle("start", handle);
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeResume(
        JNIEnv *env, jclass type, jlong handle) {
    lifecycle("resume", handle);
    resumed = JNI_TRUE;
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativePause(
        JNIEnv *env, jclass type, jlong handle) {
    lifecycle("pause", handle);
    resumed = JNI_FALSE;
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeStop(
        JNIEnv *env, jclass type, jlong handle) {
    lifecycle("stop", handle);
}

JNIEXPORT jlong JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeDestroy(
        JNIEnv *env, jclass type, jlong handle) {
    lifecycle("destroy", handle);
    resumed = JNI_FALSE;
    window_focused = JNI_FALSE;
    worker_launch_handle = 0;
    return 0;
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeWindowFocus(
        JNIEnv *env, jclass type, jlong handle, jboolean has_focus) {
    lifecycle(has_focus ? "focus=true" : "focus=false", handle);
    window_focused = has_focus;
}

JNIEXPORT jboolean JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeKey(
        JNIEnv *env, jclass type, jlong handle, jobject event) {
    key_calls++;
    return focused(handle) && event != NULL ? JNI_TRUE : JNI_FALSE;
}

JNIEXPORT jint JNICALL Java_dev_exact_shell_ActivityStatusTest_keyCalls(
        JNIEnv *env, jclass type) {
    return key_calls;
}

JNIEXPORT jboolean JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeTouch(
        JNIEnv *env, jclass type, jlong handle, jobject event) {
    touch_calls++;
    return focused(handle) && event != NULL && touch_calls != 2 ? JNI_TRUE : JNI_FALSE;
}

JNIEXPORT jint JNICALL Java_dev_exact_shell_ActivityStatusTest_touchCalls(
        JNIEnv *env, jclass type) {
    return touch_calls;
}

static int correct_density(JNIEnv *env, jfloat density, const char *reason) {
    if (density == 2.5f) return 1;
    jclass assertion = (*env)->FindClass(env, "java/lang/AssertionError");
    if (assertion != NULL) (*env)->ThrowNew(env, assertion, reason);
    return 0;
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeInsets(
        JNIEnv *env, jclass type, jlong handle, jobject status, jobject navigation,
        jobject caption, jobject cutout, jfloat density) {
    if (!correct_density(env, density, "nativeInsets received the wrong display density")) return;
    inset_calls++;
    jobject rectangles[] = {status, navigation, caption, cutout};
    const char *names[] = {"left", "top", "right", "bottom"};
    jint sides[16];
    for (int rectangle = 0; rectangle < 4; rectangle++) {
        jclass insets_type = (*env)->GetObjectClass(env, rectangles[rectangle]);
        for (int side = 0; side < 4; side++) {
            jfieldID field = (*env)->GetFieldID(env, insets_type, names[side], "I");
            if (field == NULL) return;
            jint reported = (*env)->GetIntField(env, rectangles[rectangle], field);
            if (reported < 0) {
                refuse_view_report(env, "Supply nonnegative WindowInsets sides.");
                return;
            }
            sides[rectangle * 4 + side] = reported;
        }
    }
    memcpy(inset_rectangles, sides, sizeof sides);
}

JNIEXPORT jint JNICALL Java_dev_exact_shell_ActivityStatusTest_insetCalls(JNIEnv *env, jclass type) {
    return inset_calls;
}

JNIEXPORT jintArray JNICALL Java_dev_exact_shell_ActivityStatusTest_insetRectangles(JNIEnv *env, jclass type) {
    jintArray result = (*env)->NewIntArray(env, 16);
    if (result != NULL) (*env)->SetIntArrayRegion(env, result, 0, 16, inset_rectangles);
    return result;
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeSurfaceCreated(
        JNIEnv *env, jclass type, jlong handle, jlong holder, jobject surface) {
    if (surface != NULL) surface_create_calls++;
    holder_calls[0] = holder;
}

JNIEXPORT jint JNICALL Java_dev_exact_shell_ActivityStatusTest_surfaceCreateCalls(JNIEnv *env, jclass type) {
    return surface_create_calls;
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeSurfaceChanged(
        JNIEnv *env, jclass type, jlong handle, jlong holder, jint format, jint width, jint height, jfloat density) {
    if (!correct_density(env, density, "nativeSurfaceChanged received the wrong display density")) return;
    surface_change[0]++;
    holder_calls[1] = holder;
    holder_calls[5] = handle;
    if (width < 0 || height < 0) {
        refuse_view_report(env, "Supply nonnegative SurfaceHolder extents.");
        return;
    }
    surface_change[1] = width;
    surface_change[2] = height;
}

JNIEXPORT jlong JNICALL Java_dev_exact_shell_ExactSurfaceActivity_nativeSurfaceDestroyed(
        JNIEnv *env, jclass type, jlong handle, jlong holder) {
    holder_calls[2]++;
    holder_calls[3] = holder;
    holder_calls[4] = handle;
    return handle == 1 ? 2 : 0;
}

JNIEXPORT jlongArray JNICALL Java_dev_exact_shell_ActivityStatusTest_holderCalls(JNIEnv *env, jclass type) {
    jlongArray calls = (*env)->NewLongArray(env, 6);
    if (calls != NULL) (*env)->SetLongArrayRegion(env, calls, 0, 6, holder_calls);
    return calls;
}

JNIEXPORT jintArray JNICALL Java_dev_exact_shell_ActivityStatusTest_surfaceChange(JNIEnv *env, jclass type) {
    jintArray changed = (*env)->NewIntArray(env, 3);
    if (changed != NULL) (*env)->SetIntArrayRegion(env, changed, 0, 3, surface_change);
    return changed;
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ActivityStatusTest_reportLaunchFailure(
        JNIEnv *env, jclass type, jobject activity) {
    if (worker_launch_handle != 0) {
        report(env, activity, "Choose a supported game.");
    }
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ActivityStatusTest_reportReady(
        JNIEnv *env, jclass type, jobject activity) {
    report(env, activity, NULL);
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ActivityStatusTest_reportFrameFailure(
        JNIEnv *env, jclass type, jobject activity) {
    report(env, activity, "Restore the Android display surface.");
}

JNIEXPORT jlong JNICALL Java_dev_exact_shell_ExactWorldSurface_nativeOpen(
        JNIEnv *env, jclass type, jobject world, jstring game, jobject assets, jstring files) {
    report(env, world, NULL);
    return 42;
}

JNIEXPORT void JNICALL Java_dev_exact_shell_ExactWorldSurface_nativePadRemoved(
        JNIEnv *env, jclass type, jlong handle, jint device) {
    lifecycle(handle == 42 ? "remove" : "wrong-handle", device);
}

JNIEXPORT jlong JNICALL Java_dev_exact_shell_ExactWorldSurface_nativeDestroy(
        JNIEnv *env, jclass type, jlong handle) {
    lifecycle("destroy", handle);
    return handle;
}

JNIEXPORT jstring JNICALL Java_dev_exact_shell_WorldInputTest_calls(JNIEnv *env, jclass type) {
    return (*env)->NewStringUTF(env, lifecycle_calls);
}
