#!/bin/sh
# Compatibility entry point for the controller demo.
exec "$(dirname "$0")/build-controller.sh" "$@"
