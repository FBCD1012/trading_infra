#!/usr/bin/env bash

research_child_should_restart() {
  local status="${1:-0}"
  [[ "$status" -ne 78 ]]
}
