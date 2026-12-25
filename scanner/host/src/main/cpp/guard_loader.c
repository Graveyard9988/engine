#define _GNU_SOURCE
#include <android/dlext.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <jni.h>
#include <linux/memfd.h>
#include <stdio.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>

typedef jbyteArray (*analyze_fn)(JNIEnv *, jclass, jbyteArray, jint);

static int sealed_module(int source) {
    struct stat st;
    if (fstat(source, &st) || st.st_size <= 0 || st.st_size > 8 * 1024 * 1024) return -1;
    int fd = syscall(__NR_memfd_create, "plugin-scanner", MFD_CLOEXEC | MFD_ALLOW_SEALING);
    if (fd < 0) return -1;
    char buf[16384];
    off_t offset = 0;
    while (offset < st.st_size) {
        size_t remaining = st.st_size - offset;
        ssize_t n = TEMP_FAILURE_RETRY(pread(source, buf, remaining < sizeof(buf) ? remaining : sizeof(buf), offset));
        if (n <= 0) goto fail;
        for (ssize_t pos = 0; pos < n;) {
            ssize_t written = TEMP_FAILURE_RETRY(write(fd, buf + pos, n - pos));
            if (written <= 0) goto fail;
            pos += written;
        }
        offset += n;
    }
    if (fcntl(fd, F_ADD_SEALS, F_SEAL_SEAL | F_SEAL_WRITE | F_SEAL_GROW | F_SEAL_SHRINK) || lseek(fd, 0, SEEK_SET) < 0) goto fail;
    return fd;
fail:
    close(fd);
    return -1;
}

JNIEXPORT jbyteArray JNICALL
Java_ua_lezneve_pluginguard_NativeAnalyzer_analyze(JNIEnv *env, jclass type, jint fd, jbyteArray input, jint engine) {
    static analyze_fn analyze;
    static struct stat loaded;
    struct stat st;
    if (fstat(fd, &st)) return NULL;
    if (!analyze || st.st_dev != loaded.st_dev || st.st_ino != loaded.st_ino || st.st_size != loaded.st_size ||
        st.st_mtim.tv_sec != loaded.st_mtim.tv_sec || st.st_mtim.tv_nsec != loaded.st_mtim.tv_nsec) {
        static unsigned generation;
        analyze = NULL;
        // entiny: the linker returns the loaded module when the requested name repeats, so an update needs a new one.
        char name[48];
        snprintf(name, sizeof(name), "libplugin_analyzer_%u.so", generation++);
        int module = sealed_module(fd);
        if (module < 0) return NULL;
        android_dlextinfo info = { .flags = ANDROID_DLEXT_USE_LIBRARY_FD, .library_fd = module };
        void *handle = android_dlopen_ext(name, RTLD_NOW | RTLD_LOCAL, &info);
        close(module);
        if (!handle) return NULL;
        analyze = (analyze_fn)dlsym(handle, "Java_ua_lezneve_pluginguard_NativeAnalyzer_analyze");
        if (!analyze) {
            dlclose(handle);
            return NULL;
        }
        loaded = st;
    }
    return analyze(env, type, input, engine);
}
