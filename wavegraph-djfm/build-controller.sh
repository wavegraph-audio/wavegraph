#!/bin/sh
# Calibration runs on the user stack. Allow for BLE interrupts preempting
# DAC service on the supervisor stack. The BSP radio owns the AES engine.
set -eu
export WAVEGRAPH_LINK_SCRIPT="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)/controller.ld"
exec "$(dirname "$0")/build.sh" --features controller "$@"
