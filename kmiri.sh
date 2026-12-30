#!/usr/bin/env bash
set -euo pipefail
extra=()
if [[ ${1:-} == replay ]]; then
    log=$(realpath -e "${2:?expected the console log of program scheme/record}")
fi
cd "$(dirname "$0")"
export MIRIFLAGS="-Zkmiri-toml=$PWD/kmiri.toml -Zmiri-tree-borrows -Zmiri-seed=0"
case "${1:-}" in
    replay)
        # Accept two complete sessions, never a partial log or mixed runs.
        REDOX_KERNEL_TRACE=$(awk '
            /^SQE / {
                if (done || length($0) != 142 || $0 !~ /^SQE [0-9a-f]+$/) exit 1
                print substr($0, 5)
                packets++
            }
            /^Redox frames after exit: / {
                if (done || packets != 7) exit 1
                packets = 0
                rounds++
            }
            /^Redox program exit OK$/ { if (rounds != 2) exit 1; done++ }
            END { if (done != 1 || rounds != 2 || packets) exit 1 }
        ' "$log") || { echo 'Expected two complete rounds of seven Redox requests' >&2; exit 1; }
        export REDOX_KERNEL_TRACE
        extra=(--ignored --nocapture)
        target=(--test scheme); test=replay_kernel_requests ;;
    scheme) target=(--test scheme); test=scheme_roundtrip ;;
    resource) target=(--test resource); test=independent_file_handles ;;
    space) target=(--lib); test=tests::rollback_on_no_space ;;
    split) target=(--lib); test=tests::split_htree_level0_to_level1 ;;
    delete) target=(--lib); test=tests::delete_to_empty ;;
    empty) target=(--lib); test=tests::empty_dir ;;
    dir) target=(--lib); test=dir::test::test_append ;;
    reopen) target=(--test memory); test=reopen_after_rename_and_delete ;;
    *) echo 'usage: kmiri.sh {replay LOG|scheme|resource|dir|empty|reopen|space|split|delete}' >&2; exit 2 ;;
esac
out=$(mktemp)
trap 'rm -f "$out"' EXIT
cargo miri test --locked --no-default-features --features std,log "${target[@]}" "$test" -- --exact "${extra[@]}" | tee "$out"
grep -Fq 'test result: ok. 1 passed; 0 failed; 0 ignored;' "$out"
if [[ $1 == replay ]]; then
    [[ $(grep -Exc 'REDOXFS_CQES [0-9a-f]{168}' "$out") == 1 ]]
fi
