/* Codex stand-in. Each synthetic home provides inventory before and after one write. */
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int emit(const char *dir, const char *name) {
    char path[PATH_MAX];
    if (snprintf(path, sizeof path, "%s/plugins/%s.json", dir, name) >= (int) sizeof path) return 51;
    FILE *file = fopen(path, "r");
    if (!file) {
        fputs("fixture: no complete plugin record\n", stderr);
        return 52;
    }
    int c;
    while ((c = fgetc(file)) != EOF) putchar(c);
    fclose(file);
    return 0;
}

int main(int argc, char **argv) {
    const char *dir = getenv("CODEX_HOME");
    const char *home = getenv("HOME");
    char path[PATH_MAX], cwd[PATH_MAX], state[PATH_MAX];
    if (!home || !dir || strncmp(dir, home, strlen(home)) || dir[strlen(home)] != '/'
        || argc < 3 || strcmp(argv[1], "plugin") || !getcwd(cwd, sizeof cwd)) return 53;
    snprintf(path, sizeof path, "%s/plugins/native.log", dir);
    int written = !access(path, F_OK);
    if (!strcmp(argv[2], "marketplace")) {
        if (argc != 5) return 54;
        if (!strcmp(argv[3], "list") && !strcmp(argv[4], "--json")) {
            snprintf(state, sizeof state, "%s/plugins/markets-after.json", dir);
            return emit(dir, written && !access(state, F_OK) ? "markets-after" : "markets");
        }
        if (strcmp(argv[3], "add") && strcmp(argv[3], "remove") && strcmp(argv[3], "upgrade")) return 54;
    } else if (!strcmp(argv[2], "list")) {
        if (argc != 7 || strcmp(argv[3], "--marketplace") || strcmp(argv[4], "fixture")
            || strcmp(argv[5], "--available") || strcmp(argv[6], "--json")) return 56;
        return emit(dir, written ? "after" : "before");
    } else if (argc != 4 || strcmp(argv[3], "demo@fixture")
               || (strcmp(argv[2], "add") && strcmp(argv[2], "remove"))) return 58;
    FILE *log = fopen(path, "a");
    if (!log) return 59;
    fprintf(log, "%s\n%s\n", dir, cwd);
    for (int i = 1; i < argc; ++i) fprintf(log, "%s\n", argv[i]);
    fclose(log);
    return 0;
}
