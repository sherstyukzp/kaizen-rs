#!/bin/sh
# Fills packaging/homebrew/kaizen.rb.in from a release's SHA256SUMS.
#   render.sh <version without v> <SHA256SUMS> > Formula/kaizen.rb
set -eu
version="$1"
sums="$2"
script="s/@VERSION@/$version/g"
while read -r sha file; do
    target=${file#kaizen-}
    target=${target%.tar.gz}
    script="$script;s/@SHA_$target@/$sha/g"
done < "$sums"
out=$(sed "$script" "$(dirname "$0")/kaizen.rb.in")
if printf '%s' "$out" | grep -q '@SHA_'; then
    echo "missing checksums: $(printf '%s' "$out" | grep -o '@SHA_[^@]*@' | sort -u | tr '\n' ' ')" >&2
    exit 1
fi
printf '%s\n' "$out"
