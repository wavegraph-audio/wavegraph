#!/bin/sh
# Standalone emulator image with two built-in records.
exec "$(dirname "$0")/build.sh" --demo "$@"
