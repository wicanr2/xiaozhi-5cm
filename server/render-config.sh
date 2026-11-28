#!/usr/bin/env bash
# 讀 server/.env，產生 server/data/.config.yaml（含金鑰，已列入 .gitignore）。
set -euo pipefail
cd "$(dirname "$0")"
[[ -f .env ]] || { echo "缺少 server/.env，請由 .env.example 複製後填值" >&2; exit 1; }
set -a; source .env; set +a
if [[ -z "${HOST_IP:-}" ]]; then
  HOST_IP=$(ip -4 -o addr show wlp9s0f0 | awk '{print $4}' | cut -d/ -f1)
fi
export HOST_IP
case "$LLM" in
  ChatGPTLLM|ChatGPTResponsesLLM)
               MODEL_DESC="OpenAI 的 ${OPENAI_MODEL}（ChatGPT 系列）" ;;
  DeepSeekLLM) MODEL_DESC="DeepSeek 的 ${DEEPSEEK_MODEL}" ;;
  *)           MODEL_DESC="$LLM" ;;
esac
export MODEL_DESC
umask 077
envsubst < config.template.yaml > data/.config.yaml
echo "已產生 data/.config.yaml（HOST_IP=$HOST_IP, LLM=$LLM, ASR=$ASR, TTS=$TTS）"
