#!/usr/bin/env bash
# Verify selected routes in the exact queued app ELF. Run from workspace root.
set -euo pipefail
profiles=wavegraph-djfm/tests/stack
elf="${1:?provide the linked PCM ELF}"
out="${2:?provide a report directory}"
mkdir -p "$out"
gauge="${STACKGAUGE:-stackgauge}"
dump="${OBJDUMP:-llvm-objdump}"
session=cpu0-queue-session
stages=(cbw csw chain victim)
nm --defined-only -j "$elf" | jq -Rnr -f "$profiles/entries.jq" > "$out/symbols"
get_symbol() { grep "^$1=" "$out/symbols" | cut -d= -f2; }
check_route() {
    "$gauge" pi32v2 --elf="$elf" --objdump="$dump" --profile="$profiles/$1.toml" \
        --check-route --entry="$2" --stack-bottom="$3" --stack-top="$4" >"$out/$1.json"
    jq -er --arg name "$1" 'if .status=="within-route" then "\($name) peak=\(.peak_bytes) budget=\(.budget_bytes)" else error(.status) end' "$out/$1.json"
}
for route in cpu0-player "$session"; do
    check_route "$route" "$(get_symbol service)" __sstack_bottom __sstack_top
done
for name in decoder catalog; do
    check_route "cpu0-$name" "$(get_symbol "$name")" __sstack_bottom __sstack_top
done
check_route cpu0-radio main __sstack_top __stack_top
check_route cpu1-worker fm1_cpu1_probe_word __cpu1_ustack_bottom __cpu1_ustack_top
jq -esr --arg name 'player setup' -f "$profiles/supervisor.jq" "$out"/cpu0-{player,decoder}.json
jq -esr --arg name 'session' -f "$profiles/supervisor.jq" "$out/$session.json" "$out/cpu0-catalog.json"
jq -e '.status=="within-route" and .peak_bytes + 4096 <= .budget_bytes' "$out/cpu0-radio.json"
for irq in USB0 TIMER5;do
    route=usb0
    if [ "$irq" = TIMER5 ];then route=usb0-watchdog;fi
    check_route "$route" "$irq" __sstack_bottom __sstack_top
    for phase in "${stages[@]}";do
        check_route "$route-$phase" "$irq" __sstack_bottom __sstack_top
    done
done
rustc --edition=2024 -Dwarnings "$profiles/pcm_layout.rs" -o "$out/pcm-layout"
nm --defined-only -S -C "$elf" | "$out/pcm-layout"
