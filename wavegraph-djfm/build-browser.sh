#!/bin/sh
# Compatibility entry point for the USB player.
exec "$(dirname "$0")/build.sh" "$@"
