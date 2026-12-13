#!/usr/bin/env bash
# Isolated two-pane variant of the peerbus window suite.
set -eu
export MARSPOT_PEERBUS_IDENTITY_CASE=1
exec bash "$(dirname "$0")/test-peerbus.sh"
