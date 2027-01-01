#!/usr/bin/env bash
# Compares docs/HUMAN_TESTS.md with the issues on GitHub. Fails if an open issue
# labelled needs:ears-or-hardware is not in it, if a test belongs to an issue
# that is closed, or if a test has no steps to compare: an Expect and a Result.
# Needs gh, signed in.
set -euo pipefail
cd "$(dirname "$0")/.."
doc=docs/HUMAN_TESTS.md
repo=houlette/tonewood
bad=0

open=$(gh issue list -R "$repo" --state open --limit 500 --json number --jq '.[].number')
needed=$(gh issue list -R "$repo" --state open --limit 500 --label needs:ears-or-hardware --json number --jq '.[].number')
for issue in $needed; do
  grep -qE "issues/$issue\)" "$doc" || { echo "#$issue needs a person, and is not in $doc"; bad=1; }
done
for issue in $(grep -oE '^## #[0-9]+' "$doc" | tr -dc '0-9\n'); do
  grep -qx "$issue" <<<"$open" || { echo "#$issue is closed: remove its tests from $doc"; bad=1; }
done
awk '
  function done_with() {
    if (id != "" && (expects != 1 || results != 1)) { print id " needs one Expect and one Result"; bad = 1 }
    id = ""
  }
  /^## / { done_with(); issue = $2; sub("#", "", issue) }
  /^### / {
    done_with(); id = $2; expects = results = 0
    if (id !~ "^" issue "-[0-9]+$") { print id " is under #" issue; bad = 1 }
    if (seen[id]++) { print id " is there twice"; bad = 1 }
  }
  /^Expect: / { expects++ }
  /^Result: (not tried|passed [0-9]|failed [0-9])/ { results++ }
  END { done_with(); exit bad }
' "$doc" || bad=1

tests=$(grep -c '^### ' "$doc")
echo "$tests tests: $(grep -c '^Result: passed' "$doc" || true) passed, $(grep -c '^Result: failed' "$doc" || true) failed, $(grep -c '^Result: not tried' "$doc" || true) not tried"
exit "$bad"
