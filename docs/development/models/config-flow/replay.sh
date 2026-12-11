#!/bin/sh
set -eu
case ${1-} in /*) out=$1 ;; *) echo '传入一个新的绝对输出目录' >&2; exit 2 ;; esac
model=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
skill=${DEVNORM_SKILL_DIR:-$HOME/.agents/skills/devnorm}
entry="$skill/references/methods/statechart/scripts/statechart"
[ "$(head -n 1 "$skill/INSTALL.md")" = "# Install DevNorm 4.0.0" ] || { echo "需要 DevNorm 4.0.0" >&2; exit 2; }
: "${JAVA:=$HOME/.local/share/mise/installs/java/temurin-25.0.5+8.0.LTS/bin/java}"
: "${TLA2TOOLS:=$HOME/.local/share/mise/installs/http-tla2tools/1.7.4/tla2tools.jar}"
export JAVA TLA2TOOLS
mkdir "$out"
cd "$model"
shasum -a 256 ConfigFlow.tla Apply.cfg Forget.cfg SkipPreflight.cfg WidenCommand.cfg ExitOnly.cfg view.mjs replay.sh Witnesses.java > "$out/inputs.sha256"
head -n 1 "$skill/INSTALL.md" > "$out/devnorm-version"
shasum -a 256 "$skill/provenance.json" "$entry" > "$out/devnorm.sha256"
sh "$entry" --check-environment > "$out/environment.log" 2>&1
result=0
run() {
    name=$1
    violation=${2-}
    expected=0
    if [ -n "$violation" ]; then expected=1; fi
    status=0
    sh "$entry" ConfigFlow.tla --config "$name.cfg" --view view.mjs --out "$out/$name" > "$out/$name.log" 2>&1 || status=$?
    witness_status=0
    "$JAVA" -cp "$TLA2TOOLS" Witnesses.java "$name" > "$out/$name.witnesses" 2>&1 || witness_status=$?
    printf '%s\t%s\t%s\n' "$name" "$status" "$witness_status" >> "$out/exits.tsv"
    if [ "$status" != "$expected" ] || [ "$witness_status" != "$expected" ]; then result=1; fi
    if [ -n "$violation" ]; then
        [ "$status" != 1 ] || grep -q "Invariant $violation is violated" "$out/$name/tlc.out" || result=1
        actual=$(awk -F '\t' '$1 == "VIOLATION" {print $2}' "$out/$name.witnesses")
        [ "$actual" = "$violation" ] || result=1
    fi
}
printf 'config\tstatechart\twitnesses\n' > "$out/exits.tsv"
run Apply
run Forget
run SkipPreflight ScopedEffect
run WidenCommand ScopedEffect
run ExitOnly AccurateOutcome
cat "$out/exits.tsv"
grep -q '^SCENARIO[[:space:]]PostLaunchReplacement[[:space:]]' "$out/Apply.witnesses" || result=1
if [ "$result" -ne 0 ]; then exit 1; fi
