#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")"
tool_dir=../tmp/tla-tools
java_bin=${JAVA:-$tool_dir/jre/bin/java}
jar=${TLA2TOOLS:-$tool_dir/tla2tools.jar}
mkdir -p "$tool_dir"
if [ "$#" -eq 0 ]; then
    set -- DependencyGraph CalleeRanks Coloring Sampling Countdown Transitions BoundaryCases
fi
for model do
    "$java_bin" -Djava.io.tmpdir="$tool_dir" -XX:+UseParallelGC -Xmx768m -cp "$jar" tlc2.TLC \
        -workers 2 -metadir "$tool_dir/states-$model" "$model" > "$tool_dir/$model.log" 2>&1 || {
        cat "$tool_dir/$model.log"
        exit 1
    }
    grep -E 'Model checking completed|states generated' "$tool_dir/$model.log"
done
