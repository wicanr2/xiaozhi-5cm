#!/usr/bin/env bash
# 建立鎖版的 esptool 容器映像 xz5cm-esptool:5.7.0
set -euo pipefail
docker build -t xz5cm-esptool:5.7.0 "$(dirname "$0")/esptool"
