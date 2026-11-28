"""OpenAI Responses API 的 LLM provider（xiaozhi-5cm 新增，非上游檔案）。

上游 `type: openai` 走 /v1/chat/completions。gpt-5.5 之後的推理模型在該端點
不允許「工具 + reasoning_effort」同時使用，而 xiaozhi-esp32-server 的
function_call 模式每輪都會帶工具（含 direct_answer 虛擬工具）。本 provider 改走
/v1/responses，並把串流事件轉回 connection.py 預期的 chat-completions 形狀：
`response_with_functions` 逐段 yield `(content, tool_calls)`，tool_calls 是帶
`index`、`id`、`function.name`、`function.arguments` 屬性的物件串列。

設定（config.yaml 的 LLM 區塊）:
    type: openai_responses
    model_name: gpt-6.2-sol
    api_key: ...
    base_url: https://api.openai.com/v1   # 選填
    reasoning_effort: high                 # 選填 low / medium / high / xhigh
    max_output_tokens: 2048                # 選填
"""

from types import SimpleNamespace

import httpx
import openai

from config.logger import setup_logging
from core.providers.llm.base import LLMProviderBase
from core.utils.util import check_model_key

TAG = __name__
logger = setup_logging()


def _to_responses_tools(functions):
    """chat-completions 的 tools 格式 -> Responses API 的扁平格式。"""
    tools = []
    for f in functions or []:
        fn = f.get("function", f)
        tools.append(
            {
                "type": "function",
                "name": fn["name"],
                "description": fn.get("description", ""),
                "parameters": fn.get("parameters") or {"type": "object", "properties": {}},
            }
        )
    return tools


def _to_responses_input(dialogue):
    """chat-completions 的 messages -> Responses API 的 instructions + input items。"""
    instructions = []
    items = []
    for m in dialogue:
        role = m.get("role")
        if role == "system":
            instructions.append(m.get("content") or "")
        elif role == "tool":
            items.append(
                {
                    "type": "function_call_output",
                    "call_id": m.get("tool_call_id"),
                    "output": m.get("content") or "",
                }
            )
        elif m.get("tool_calls"):
            for tc in m["tool_calls"]:
                fn = tc.get("function", {})
                items.append(
                    {
                        "type": "function_call",
                        "call_id": tc.get("id"),
                        "name": fn.get("name"),
                        "arguments": fn.get("arguments") or "{}",
                    }
                )
        else:
            content = m.get("content")
            if content:
                items.append({"role": role, "content": content})
    return "\n\n".join(instructions) or None, items


def _tool_delta(index, call_id=None, name=None, arguments=None):
    return [
        SimpleNamespace(
            index=index,
            id=call_id,
            type="function",
            function=SimpleNamespace(name=name, arguments=arguments),
        )
    ]


class LLMProvider(LLMProviderBase):
    def __init__(self, config):
        self.model_name = config.get("model_name")
        self.api_key = config.get("api_key")
        self.base_url = config.get("base_url") or config.get("url") or "https://api.openai.com/v1"
        self.reasoning_effort = config.get("reasoning_effort") or None
        max_out = config.get("max_output_tokens")
        self.max_output_tokens = int(max_out) if max_out not in (None, "") else None

        model_key_msg = check_model_key("LLM", self.api_key)
        if model_key_msg:
            logger.bind(tag=TAG).error(model_key_msg)
        self.client = openai.OpenAI(
            api_key=self.api_key, base_url=self.base_url, timeout=httpx.Timeout(300)
        )

    def _request(self, dialogue, functions=None):
        instructions, items = _to_responses_input(dialogue)
        params = {
            "model": self.model_name,
            "input": items,
            "stream": True,
            "store": False,
        }
        if instructions:
            params["instructions"] = instructions
        if functions:
            params["tools"] = _to_responses_tools(functions)
        if self.reasoning_effort:
            params["reasoning"] = {"effort": self.reasoning_effort}
        if self.max_output_tokens:
            params["max_output_tokens"] = self.max_output_tokens
        return self.client.responses.create(**params)

    def response(self, session_id, dialogue, **kwargs):
        stream = self._request(dialogue)
        try:
            for event in stream:
                if event.type == "response.output_text.delta" and event.delta:
                    yield event.delta
        finally:
            stream.close()

    def response_with_functions(self, session_id, dialogue, functions=None, **kwargs):
        stream = self._request(dialogue, functions)
        # Responses API 以 output_index 標示每個輸出項；轉成從 0 起算的工具序號
        tool_index = {}
        try:
            for event in stream:
                etype = event.type
                if etype == "response.output_text.delta" and event.delta:
                    yield event.delta, None
                elif etype == "response.output_item.added" and event.item.type == "function_call":
                    idx = tool_index.setdefault(event.output_index, len(tool_index))
                    yield None, _tool_delta(idx, event.item.call_id, event.item.name, None)
                elif etype == "response.function_call_arguments.delta" and event.delta:
                    idx = tool_index.get(event.output_index)
                    if idx is not None:
                        yield None, _tool_delta(idx, None, None, event.delta)
                elif etype == "response.completed":
                    usage = getattr(event.response, "usage", None)
                    if usage:
                        logger.bind(tag=TAG).info(
                            f"Token 消耗：输入 {usage.input_tokens}，输出 {usage.output_tokens}，"
                            f"共计 {usage.total_tokens}"
                        )
                elif etype in ("response.failed", "error"):
                    raise RuntimeError(f"Responses API 錯誤: {event}")
        finally:
            stream.close()
