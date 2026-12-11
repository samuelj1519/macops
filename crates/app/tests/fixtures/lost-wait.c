#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>

__attribute__((constructor))
static void clear_dyld_insert(void) {
    unsetenv("DYLD_INSERT_LIBRARIES");
}

static pid_t lose_result(pid_t pid, int *status, int options) {
    pid_t result = waitpid(pid, status, options);
    const char *path = getenv("MO_WAIT_PID");
    if (result <= 0 || path == NULL) {
        return result;
    }
    FILE *file = fopen(path, "r");
    if (file == NULL) {
        return result;
    }
    int written_pid = 0;
    int parsed = fscanf(file, "%d", &written_pid);
    fclose(file);
    if (parsed == 1 && written_pid == result) {
        errno = ECHILD;
        return -1;
    }
    return result;
}

__attribute__((used, section("__DATA,__interpose")))
static const struct {
    pid_t (*replacement)(pid_t, int *, int);
    pid_t (*original)(pid_t, int *, int);
} wait_interpose = {lose_result, waitpid};
