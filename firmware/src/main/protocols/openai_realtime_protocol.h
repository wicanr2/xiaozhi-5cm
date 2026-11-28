// [xiaozhi-5cm] 裝置直連 OpenAI Realtime API（WebSocket + G.711 μ-law 8 kHz）。
//
// 把 OpenAI 的事件翻成 xiaozhi Application 原本就懂的訊息：
//   response.created                          -> {"type":"tts","state":"start"}
//   response.output_audio.delta               -> AudioStreamPacket（sample_rate=8000，μ-law）
//   response.output_audio_transcript.delta    -> 逐句 {"type":"tts","state":"sentence_start"}
//   conversation.item.input_audio_transcription.completed -> {"type":"stt"}
//   response.done（沒有待處理工具）           -> 估算播放結束後送 {"type":"tts","state":"stop"}
//   response.function_call_arguments.done     -> 本機 McpServer tools/call，結果回填 function_call_output
#pragma once

#include "protocol.h"

#include <web_socket.h>
#include <esp_timer.h>

#include <map>
#include <memory>
#include <mutex>
#include <string>

class OpenAIRealtimeProtocol : public Protocol {
public:
    OpenAIRealtimeProtocol();
    ~OpenAIRealtimeProtocol();

    bool Start() override;
    bool OpenAudioChannel() override;
    void CloseAudioChannel(bool send_goodbye = true) override;
    bool IsAudioChannelOpened() const override;
    bool SendAudio(std::unique_ptr<AudioStreamPacket> packet) override;

    void SendWakeWordDetected(const std::string& wake_word) override;
    void SendStartListening(ListeningMode mode) override;
    void SendStopListening() override;
    void SendAbortSpeaking(AbortReason reason) override;
    void SendMcpMessage(const std::string& message) override;

private:
    std::unique_ptr<WebSocket> websocket_;
    esp_timer_handle_t stop_timer_ = nullptr;
    esp_timer_handle_t idle_timer_ = nullptr;  // 聆聽中太久沒人說話就結束對話
    std::mutex mutex_;

    // 目前這一段回覆的狀態
    bool speaking_ = false;               // 已送出 tts start、還沒送 tts stop
    bool tool_pending_ = false;           // 這一輪有工具呼叫，等結果回填後會再有一段回覆
    bool close_after_response_ = false;   // 模型呼叫了 end_conversation，道別說完就斷線
    int64_t playback_end_us_ = 0;         // 估算的播放結束時間（μ-law 8000 bytes = 1 秒）
    std::string sentence_;                // 累積中的字幕

    // MCP 工具：OpenAI 函式名（點換底線）-> 原始名稱；JSON-RPC id -> call_id
    std::map<std::string, std::string> tool_names_;
    std::map<int, std::string> pending_calls_;
    int next_rpc_id_ = 1000;

    bool SendText(const std::string& text) override;
    bool SendJson(cJSON* root);  // 送出並釋放 root
    std::string BuildSessionUpdate();
    void HandleEvent(const cJSON* root);
    void EmitJson(const char* json);
    void EmitSentence(bool flush);
    void ScheduleStop();
    void CancelStop();
    void CallLocalTool(const std::string& name, const std::string& call_id, const char* arguments);
    void StartIdleTimer();
    void CloseFromTask();  // 在獨立 task 裡斷線並通知 Application 回待命
    static void StopTimerCallback(void* arg);
    static void IdleTimerCallback(void* arg);
};
