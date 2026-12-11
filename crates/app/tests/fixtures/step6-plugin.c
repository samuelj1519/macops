/* Selected-home native stand-ins. Files prewritten by the Rust fixture control queries. */
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int emit(const char *dir, const char *name) {
    char path[PATH_MAX];
    if (snprintf(path, sizeof path, "%s/%s", dir, name) >= (int) sizeof path) return 51;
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
    const char *tool = strrchr(argv[0], '/');
    tool = tool ? tool + 1 : argv[0];
    const char *claude = strcmp(tool, "codex") ? getenv("CLAUDE_CONFIG_DIR") : NULL;
    const char *codex = claude ? NULL : getenv("CODEX_HOME");
    const char *home = getenv("HOME");
    const char *dir = claude ? claude : codex;
    const char *tmp = getenv("TMPDIR");
    const char *leaf = dir ? strrchr(dir, '/') : NULL;
    int local_view = codex && tmp && leaf && !strncmp(dir, tmp, strlen(tmp)) && !strcmp(leaf, "/codex-local-view");
    char path[PATH_MAX], cwd[PATH_MAX], state[PATH_MAX];
    if (!home || !dir || (!local_view && (strncmp(dir, home, strlen(home)) || dir[strlen(home)] != '/'))
        || argc < 3 || strcmp(argv[1], "plugin") || !getcwd(cwd, sizeof cwd)) return 53;
    snprintf(path, sizeof path, "%s/plugins/native.log", dir);
    int before = !access(path, F_OK);
    if (!strcmp(argv[2], "marketplace")) {
        if (argc == 5 && !strcmp(argv[3], "list") && !strcmp(argv[4], "--json")) {
            snprintf(path, sizeof path, "%s/plugins/deny-original", dir);
            if (!local_view && !access(path, F_OK)) {
                fputs("Error: Operation not permitted (os error 1)\n", stderr);
                return 1;
            }
            snprintf(path, sizeof path, "%s/plugins/markets-after.json", dir);
            if (before && !access(path, F_OK)) return emit(dir, "plugins/markets-after.json");
            return emit(dir, "plugins/markets.json");
        }
        if (argc < 5) return 54;
        int scoped = !strcmp(argv[3], "add") || !strcmp(argv[3], "remove");
        int single = !strcmp(argv[3], claude ? "update" : "upgrade");
        if (!scoped && !single) return 54;
        if (scoped && claude) {
            if (argc != 7 || strcmp(argv[5], "--scope") || strcmp(argv[6], "user")) return 54;
        } else if (argc != 5) return 54;
        FILE *market_log = fopen(path, "a");
        if (!market_log) return 59;
        fprintf(market_log, "%s\n%s\n", dir, cwd);
        for (int i = 1; i < argc; ++i) fprintf(market_log, "%s\n", argv[i]);
        fclose(market_log);
        return 0;
    }
    if (!strcmp(argv[2], "list")) {
        if (claude) {
            if (argc < 4 || strcmp(argv[3], "--json")) return 55;
            if (argc == 5 && !strcmp(argv[4], "--available")) return emit(dir, "plugins/candidates.json");
        } else if ((argc != 7 && argc != 6) || strcmp(argv[3], "--marketplace") ||
                   strcmp(argv[4], "fixture") || strcmp(argv[argc - 1], "--json") ||
                   (argc == 7 && strcmp(argv[5], "--available"))) return 56;
        if (before) {
            snprintf(state, sizeof state, "%s/plugins/after.json", dir);
            if (!access(state, F_OK)) return emit(dir, "plugins/after.json");
        }
        return emit(dir, "plugins/before.json");
    }
    if (claude) {
        if (argc != 6 || strcmp(argv[3], "--scope") || strcmp(argv[5], "demo@fixture")) return 57;
    } else if (argc != 4 || strcmp(argv[3], "demo@fixture")
               || (strcmp(argv[2], "add") && strcmp(argv[2], "remove"))) return 58;
    FILE *log = fopen(path, "a");
    if (!log) return 59;
    fprintf(log, "%s\n%s\n", dir, cwd);
    for (int i = 1; i < argc; ++i) fprintf(log, "%s\n", argv[i]);
    fclose(log);
    if (claude && (strcmp(argv[4], "user") != 0)) {
        if (strcmp(argv[4], "project") && strcmp(argv[4], "local")) return 60;
        char fixture[PATH_MAX];
        if (snprintf(fixture, sizeof fixture, "%s/../projects/", home) >= (int)sizeof fixture) return 61;
        char *absolute = realpath(fixture, NULL);
        if (!absolute) return 62;
        int matches = strncmp(cwd, absolute, strlen(absolute)) == 0 && cwd[strlen(absolute)] == '/';
        free(absolute);
        if (!matches) return 63;
        if (snprintf(path, sizeof path, "%s/.claude/%s", cwd,
            !strcmp(argv[4], "project") ? "settings.json" : "settings.local.json") >= (int)sizeof path) return 64;
        FILE *settings = fopen(path, "w");
        if (!settings) return 65;
        fprintf(settings, "{\"enabledPlugins\":{\"demo@fixture\":%s}}\n", !strcmp(argv[2], "disable") ? "false" : "true");
        fclose(settings);
    }
    return 0;
}
