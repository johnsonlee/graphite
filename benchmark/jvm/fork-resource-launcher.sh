#!/bin/sh
# JMH launches both probes and workload forks. Only the real64 iteration emits observations.
unset GRAPHITE_PHASE_LEAF
if [ -n "${GRAPHITE_PHASE_ROOT:-}" ]; then
    leaf="$GRAPHITE_PHASE_ROOT/fork-$$"
    if mkdir "$leaf" && printf '%s\n' "$$" > "$leaf/cgroup.procs"; then
        export GRAPHITE_PHASE_LEAF="$leaf"
    else
        export GRAPHITE_PHASE_ERROR='could not enter dedicated fork cgroup before exec'
    fi
fi
# If optional receipt output failed, the live spawning JMH JVM is the same runtime.
if [ -r "${GRAPHITE_PHASE_JAVA_FILE:-}" ] && IFS= read -r runtime < "$GRAPHITE_PHASE_JAVA_FILE"; then
    :
else
    runtime=$(readlink -f "/proc/$PPID/exe") || exit 1
    [ "${runtime##*/}" = java ] || { echo 'Cannot identify the JMH launcher Java executable' >&2; exit 1; }
fi
case "$runtime" in /*) exec "$runtime" "$@" ;; *) echo 'Invalid launcher Java path' >&2; exit 1 ;; esac
