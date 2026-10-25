#!/usr/bin/env bash
set -euo pipefail

repo_dir=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
entry=main
nibble_transfer=0
bit_dispatch=1
left_stack=1
left_stack_kib=256
left_stack_size_selected=0
entry_selected=0
usage() {
    echo "usage: $0 [main|compressed|profile|cir|test] [--enable-nibble-transfer] [--enable-bit-dispatch|--disable-bit-dispatch] [--enable-left-stack|--disable-left-stack] [--stack-kib=N]" >&2
}
for argument in "$@"; do
    case "$argument" in
        --enable-nibble-transfer)
            nibble_transfer=1
            ;;
        --enable-bit-dispatch)
            bit_dispatch=1
            ;;
        --disable-bit-dispatch)
            # The legacy byte protocol uses the right-growing stack.
            bit_dispatch=0
            left_stack=0
            ;;
        --enable-left-stack)
            left_stack=1
            bit_dispatch=1
            ;;
        --disable-left-stack)
            left_stack=0
            ;;
        --stack-kib=*)
            left_stack_kib=${argument#*=}
            if [[ ! "$left_stack_kib" =~ ^[1-9][0-9]*$ ]] || (( ${#left_stack_kib} > 5 )) || (( left_stack_kib > 16383 )); then
                echo "--stack-kib must be between 1 and 16383" >&2
                exit 2
            fi
            left_stack_size_selected=1
            ;;
        main|compressed|profile|cir|test)
            if (( entry_selected )); then
                usage
                exit 2
            fi
            entry=$argument
            entry_selected=1
            ;;
        *)
            usage
            exit 2
            ;;
    esac
done
if (( left_stack_size_selected && ! left_stack )); then
    echo "--stack-kib requires left-stack mode" >&2
    exit 2
fi

emit_entry() {
    sed -e "s/^const cell NIBBLE_BF_TRANSFER = 0;$/const cell NIBBLE_BF_TRANSFER = $nibble_transfer;/" \
        -e "s/^const cell BIT_PC_DISPATCH = [01];$/const cell BIT_PC_DISPATCH = $bit_dispatch;/" "$1"
}

stack_next='>'
stack_previous='<'
if (( left_stack )); then
    stack_next='<'
    stack_previous='>'
fi

# ファイル境界で字句が連結しないよう、各ソースの後ろに改行を補う。
for source in "$repo_dir"/selfhost/stage2/compiler/[0-9][0-9]_*.bfc; do
    case "${source##*/}" in
        10_dispatch_bits.bfc)
            if (( ! bit_dispatch )); then continue; fi
            ;;
        10_dispatch_bytes.bfc)
            if (( bit_dispatch )); then continue; fi
            ;;
    esac
    if [[ "$entry" != test ]]; then
        case "${source##*/}" in
            00_legacy_stage4.bfc|03_legacy_symbols.bfc|04_legacy_codegen.bfc|05_parser.bfc)
                continue
                ;;
        esac
        if [[ "$entry" != cir && "${source##*/}" == 11_cir_serialization.bfc ]]; then
            continue
        fi
        if [[ "$entry" == cir ]]; then
            case "${source##*/}" in
                04_codegen.bfc|09_bf_profile.bfc|09_bf_serialization.bfc|10_*.bfc)
                    continue
                    ;;
            esac
        fi
    fi
    if [[ "${source##*/}" == 00_definitions.bfc ]]; then
        sed -e "s/^const cell LEFT_STACK = [01];$/const cell LEFT_STACK = $left_stack;/" \
            -e "s/^const cell STACK_NEXT = '[<>]';$/const cell STACK_NEXT = '$stack_next';/" \
            -e "s/^const cell STACK_PREVIOUS = '[<>]';$/const cell STACK_PREVIOUS = '$stack_previous';/" \
            -e "s/^const cell LEFT_STACK_CELLS_MID = 0;$/const cell LEFT_STACK_CELLS_MID = $(( (left_stack_kib * 4) % 256 ));/" \
            -e "s/^const cell LEFT_STACK_CELLS_HIGH = 4;$/const cell LEFT_STACK_CELLS_HIGH = $(( left_stack_kib / 64 ));/" "$source"
    else
        cat "$source"
    fi
    printf '\n'
done

if [[ "$entry" != test ]]; then
    if [[ "$entry" == cir ]]; then
        emit_entry "$repo_dir/selfhost/stage2/compiler/cir_main.bfc"
    elif [[ "$entry" == compressed ]]; then
        emit_entry "$repo_dir/selfhost/stage2/compiler/compressed_main.bfc"
    elif [[ "$entry" == profile ]]; then
        emit_entry "$repo_dir/selfhost/stage2/compiler/profile_main.bfc"
    else
        emit_entry "$repo_dir/selfhost/stage2/compiler/main.bfc"
    fi
    printf '\n'
else
    for source in "$repo_dir"/selfhost/stage2/tests/*_test.bfc; do
        cat "$source"
        printf '\n'
    done
    cat "$repo_dir/selfhost/stage2/tests/test_support.bfc"
    printf '\n'
    emit_entry "$repo_dir/selfhost/stage2/tests/test.bfc"
    printf '\n'
fi
