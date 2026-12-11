#!/bin/sh
# Native stand-ins for state and argument assertions. No network, host setup, or external writes.
set -eu
tool=${0##*/}
if [ "$tool" = npx ]; then
    [ "$1" = --prefix ] && [ -d "$2" ] && [ -z "$(/bin/ls -A "$2")" ] || exit 85
    shift 2
    [ "$1 $2 $3 $4" = '--package=skills@1.10.1 -- /usr/bin/env -C' ]
    [ "$5" != "$PWD" ] && [ "$6" = skills ] || exit 85
    cd "$5"
    shift 6
    tool=skills
fi
scope=
all=false
members=
source=
case "$tool:$1:$2" in
    gh:skill:list)
        root=$4
        ;;
    gh:skill:install)
        source=$3
        shift 3
        while [ "$#" -gt 0 ]; do
            case "$1" in
                --from-local) ;;
                --dir) root=$2; shift ;;
                --all) all=true ;;
                *) members=$1 ;;
            esac
            shift
        done
        if [ "$all" = false ] && [ -z "$members" ]; then
            printf 'one\tOne\ntwo\tTwo\n'
            exit 0
        fi
        ;;
    gh:skill:update)
        members=$3
        root=$5
        scope=update
        ;;
    gh:skill:preview)
        printf '%s\n' 'one/' '└── SKILL.md' '── SKILL.md ──'
        exit 0
        ;;
    skills:list:*)
        root="$HOME/.agents/skills"
        ;;
    skills:add:*)
        source=$2
        root="$HOME/.agents/skills"
        shift 2
        while [ "$#" -gt 0 ]; do
            case "$1" in
                --list) printf '◇  Available Skills\n│    one\n│      First\n│    two\n└  End\n'; exit 0 ;;
                --global) scope=global ;;
                --agent) [ "$2" = codex ]; shift ;;
                --skill)
                    shift
                    while [ "$#" -gt 0 ]; do
                        case "$1" in
                            --*) break ;;
                            *) members="$members $1"; shift ;;
                        esac
                    done
                    continue ;;
                *) exit 86 ;;
            esac
            shift
        done
        [ "$scope" = global ]
        [ "$members" != ' *' ] || all=true
        ;;
    skills:remove:*)
        root="$HOME/.agents/skills"
        members=$2
        scope=remove
        [ "$3 $4 $5" = '--agent codex --global' ]
        ;;
    *) exit 87 ;;
esac
case "$root" in
    "$HOME"/.agents/skills|"$HOME"/../repo/.agents/skills) ;;
    "$(dirname "$HOME")"/repo/.agents/skills|"$(dirname "$HOME")"/linked/.agents/skills) ;;
    *) exit 88 ;;
esac
case "$tool${source:-}${members:-}:$all" in
    gh:false|skills:false)
        if [ -e "$root/.transient" ]; then
            marker="$TMPDIR/step6-readback-$tool"
            if [ ! -e "$marker" ]; then touch "$marker"; exit 17; fi
        fi
        if [ -e "$root/.unread" ]; then exit 19; fi
        printf '['
        separator=
        for item in "$root"/*; do
            [ -f "$item/$tool.source" ] || continue
            printf '%s' "$separator"
            name=${item##*/}
            read -r origin < "$item/$tool.source"
            if [ "$tool" = gh ]; then
                printf '{"skillName":"%s","sourceURL":"%s","path":"%s","version":"%s"}' "$name" "$origin" "$item" "$(cat "$item/version")"
            else
                printf '{"name":"%s","source":"%s","path":"%s"}' "$name" "$origin" "$item"
            fi
            separator=,
        done
        printf ']\n'
        exit 0
        ;;
esac
mkdir -p "$root"
write_vercel_lock() {
    {
        printf '{"version":3,"skills":{'
        separator=
        for item in "$root"/*; do
            [ -f "$item/skills.source" ] || continue
            read -r origin < "$item/skills.source"
            printf '%s"%s":{"source":"%s"}' "$separator" "${item##*/}" "$origin"
            separator=,
        done
        printf '}}\n'
    } > "$HOME/.agents/.skill-lock.json"
}
printf '%s %s %s\n' "$tool" "$scope" "$members" >> "$HOME/native-writes"
case "$scope" in
    remove)
        if [ ! -e "$root/keep" ]; then rm -r "$root/$members"; fi
        write_vercel_lock
        exit 0 ;;
    update)
        [ ! -e "$root/.fail-update" ] || exit 19
        printf '%s\n' 2 > "$root/$members/version"
        exit 0 ;;
esac
[ "$all" = false ] || members='one two'
set -f
for member in $members; do
    member=${member%/SKILL.md}
    member=${member##*/}
    mkdir -p "$root/$member"
    printf '%s\n' '---' "name: $member" '---' > "$root/$member/SKILL.md"
    printf '%s\n' "$source" > "$root/$member/$tool.source"
    printf '%s\n' 1 > "$root/$member/version"
done
set +f
if [ "$tool" = skills ]; then write_vercel_lock; fi
if [ -e "$source/transient" ]; then touch "$root/.transient"; fi
if [ -e "$source/unread" ]; then touch "$root/.unread"; fi
if [ -e "$source/fail" ]; then exit 12; fi
