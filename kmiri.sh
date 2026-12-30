#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
export MIRIFLAGS="-Zkmiri-toml=$PWD/kmiri.toml -Zmiri-tree-borrows -Zmiri-seed=0"
case "${1:-}" in
    scheme) target=(--test scheme); test=scheme_roundtrip ;;
    resource) target=(--test resource); test=independent_file_handles ;;
    space) target=(--lib); test=tests::rollback_on_no_space ;;
    split) target=(--lib); test=tests::split_htree_level0_to_level1 ;;
    delete) target=(--lib); test=tests::delete_to_empty ;;
    empty) target=(--lib); test=tests::empty_dir ;;
    dir) target=(--lib); test=dir::test::test_append ;;
    reopen) target=(--test memory); test=reopen_after_rename_and_delete ;;
    *) echo 'usage: kmiri.sh {scheme|resource|dir|empty|reopen|space|split|delete}' >&2; exit 2 ;;
esac
out=$(mktemp)
trap 'rm -f "$out"' EXIT
cargo miri test --locked --no-default-features --features std,log "${target[@]}" "$test" -- --exact | tee "$out"
grep -Fq 'test result: ok. 1 passed; 0 failed; 0 ignored;' "$out"
