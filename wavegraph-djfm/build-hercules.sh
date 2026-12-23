#!/bin/sh
# Calibration runs on the user stack. Allow for BLE interrupts preempting
# DAC service on the supervisor stack, and match the BSP monitor's
# single-block software AES backend only in this firmware profile.
set -eu
export WAVEGRAPH_LINK_SCRIPT="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)/hercules.ld"
exec "$(dirname "$0")/build.sh" --features hercules -Zprofile-rustflags \
    --config "profile.firmware.package.aes.rustflags=['--cfg','cpubits=\"16\"']" "$@"
