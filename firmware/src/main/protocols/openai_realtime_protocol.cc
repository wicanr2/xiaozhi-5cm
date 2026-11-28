// [xiaozhi-5cm] 裝置直連 OpenAI Realtime API。說明見 openai_realtime_protocol.h 與 docs/04。
#include "xz5cm_config.h"
#if defined(XZ5CM_OPENAI_REALTIME)
#include "openai_realtime_protocol.h"

#include "assets/lang_config.h"
#include "board.h"
#include "mcp_server.h"

#include <cJSON.h>
#include <esp_log.h>
#include <freertos/FreeRTOS.h>
#include <freertos/task.h>
#include <mbedtls/base64.h>

#include <algorithm>
#include <cstring>

#define TAG "OpenAIRealtime"

namespace {

constexpr int kUlawRate = 8000;          // audio/pcmu 固定 8 kHz，1 byte = 1 樣本
constexpr int64_t kStopTailUs = 400000;  // 估算播放結束後再多等 0.4 秒才收尾
constexpr const char* kEndToolName = "end_conversation";
constexpr size_t kUlawChunk = 480;          // 60 ms；整包一次解碼會要求約 19 KB 連續記憶體
constexpr int64_t kIdleTimeoutUs = 15000000;  // 聆聽中 15 秒沒人說話就結束對話

std::string Base64Encode(const uint8_t* data, size_t len) {
    size_t out_len = 0;
    mbedtls_base64_encode(nullptr, 0, &out_len, data, len);
    std::string out(out_len, '\0');
    mbedtls_base64_encode(reinterpret_cast<unsigned char*>(out.data()), out.size(), &out_len, data, len);
    out.resize(out_len);
    return out;
}

bool Base64Decode(const char* text, std::vector<uint8_t>& out) {
    size_t in_len = strlen(text);
    size_t out_len = 0;
    mbedtls_base64_decode(nullptr, 0, &out_len, reinterpret_cast<const unsigned char*>(text), in_len);
    out.resize(out_len);
    if (mbedtls_base64_decode(out.data(), out.size(), &out_len,
                              reinterpret_cast<const unsigned char*>(text), in_len) != 0) {
        return false;
    }
    out.resize(out_len);
    return true;
}

// OpenAI 函式名只允許 [a-zA-Z0-9_-]，MCP 工具名有點號（self.get_device_status）
std::string SanitizeToolName(const std::string& name) {
    std::string out = name;
    for (auto& c : out) {
        if (!(isalnum(static_cast<unsigned char>(c)) || c == '_' || c == '-')) c = '_';
    }
    return out;
}

const char* StrItem(const cJSON* obj, const char* key) {
    auto item = cJSON_GetObjectItem(obj, key);
    return cJSON_IsString(item) ? item->valuestring : nullptr;
}

}  // namespace

OpenAIRealtimeProtocol::OpenAIRealtimeProtocol() {
    server_sample_rate_ = kUlawRate;
    server_frame_duration_ = 60;
    esp_timer_create_args_t args = {
        .callback = &OpenAIRealtimeProtocol::StopTimerCallback,
        .arg = this,
        .dispatch_method = ESP_TIMER_TASK,
        .name = "rt_stop",
        .skip_unhandled_events = true,
    };
    esp_timer_create(&args, &stop_timer_);
    esp_timer_create_args_t idle_args = {
        .callback = &OpenAIRealtimeProtocol::IdleTimerCallback,
        .arg = this,
        .dispatch_method = ESP_TIMER_TASK,
        .name = "rt_idle",
        .skip_unhandled_events = true,
    };
    esp_timer_create(&idle_args, &idle_timer_);
}

OpenAIRealtimeProtocol::~OpenAIRealtimeProtocol() {
    if (stop_timer_ != nullptr) {
        esp_timer_stop(stop_timer_);
        esp_timer_delete(stop_timer_);
    }
    if (idle_timer_ != nullptr) {
        esp_timer_stop(idle_timer_);
        esp_timer_delete(idle_timer_);
    }
}

bool OpenAIRealtimeProtocol::Start() {
    // 跟 WebsocketProtocol 一樣，需要對話時才連線
    return true;
}

bool OpenAIRealtimeProtocol::SendText(const std::string& text) {
    if (websocket_ == nullptr || !websocket_->IsConnected()) {
        return false;
    }
    if (!websocket_->Send(text)) {
        ESP_LOGE(TAG, "Failed to send text (%u bytes)", (unsigned)text.size());
        SetError(Lang::Strings::SERVER_ERROR);
        return false;
    }
    return true;
}

bool OpenAIRealtimeProtocol::SendJson(cJSON* root) {
    char* str = cJSON_PrintUnformatted(root);
    cJSON_Delete(root);
    if (str == nullptr) {
        return false;
    }
    bool ok = SendText(str);
    cJSON_free(str);
    return ok;
}

bool OpenAIRealtimeProtocol::IsAudioChannelOpened() const {
    return websocket_ != nullptr && websocket_->IsConnected() && !error_occurred_ && !IsTimeout();
}

void OpenAIRealtimeProtocol::CloseAudioChannel(bool send_goodbye) {
    (void)send_goodbye;
    CancelStop();
    if (idle_timer_ != nullptr) esp_timer_stop(idle_timer_);
    {
        std::lock_guard<std::mutex> lock(mutex_);
        speaking_ = false;
        tool_pending_ = false;
        close_after_response_ = false;
        pending_calls_.clear();
    }
    websocket_.reset();
}

bool OpenAIRealtimeProtocol::OpenAudioChannel() {
    error_occurred_ = false;
    auto network = Board::GetInstance().GetNetwork();
    websocket_ = network->CreateWebSocket(1);
    if (websocket_ == nullptr) {
        ESP_LOGE(TAG, "Failed to create websocket");
        return false;
    }
    std::string auth = std::string("Bearer ") + XZ5CM_OPENAI_API_KEY;
    websocket_->SetHeader("Authorization", auth.c_str());

    websocket_->OnData([this](const char* data, size_t len, bool binary) {
        last_incoming_time_ = std::chrono::steady_clock::now();
        if (binary) {
            return;
        }
        cJSON* root = cJSON_ParseWithLength(data, len);
        if (root == nullptr) {
            ESP_LOGE(TAG, "Bad JSON (%u bytes)", (unsigned)len);
            return;
        }
        HandleEvent(root);
        cJSON_Delete(root);
    });

    websocket_->OnDisconnected([this]() {
        ESP_LOGI(TAG, "Websocket disconnected");
        if (on_audio_channel_closed_ != nullptr) {
            on_audio_channel_closed_();
        }
    });

    std::string url = std::string("wss://api.openai.com/v1/realtime?model=") + XZ5CM_OPENAI_MODEL;
    ESP_LOGI(TAG, "Connecting to %s (free heap %u)", url.c_str(), (unsigned)esp_get_free_heap_size());
    if (auto connected = websocket_->Connect(url.c_str()); !connected) {
        ESP_LOGE(TAG, "Connect failed: %s", connected.error().ToString().c_str());
        SetError(Lang::Strings::SERVER_NOT_CONNECTED, "api.openai.com");
        return false;
    }
    ESP_LOGI(TAG, "Connected (free heap %u, min %u)", (unsigned)esp_get_free_heap_size(),
             (unsigned)esp_get_minimum_free_heap_size());
    last_incoming_time_ = std::chrono::steady_clock::now();

    if (!SendText(BuildSessionUpdate())) {
        return false;
    }
    if (on_audio_channel_opened_ != nullptr) {
        on_audio_channel_opened_();
    }
    return true;
}

std::string OpenAIRealtimeProtocol::BuildSessionUpdate() {
    cJSON* tools = cJSON_CreateArray();
    tool_names_.clear();

    // 向本機 McpServer 要工具清單（只列一般工具，不含 reboot 這類 user-only 工具）
    std::string cursor;
    for (int page = 0; page < 5; page++) {
        std::string reply;
        std::string req = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{";
        if (!cursor.empty()) req += "\"cursor\":\"" + cursor + "\"";
        req += "}}";
        McpServer::GetInstance().ParseMessage(req, [&reply](const std::string& payload) { reply = payload; });
        cJSON* root = cJSON_Parse(reply.c_str());
        cursor.clear();
        auto result = cJSON_GetObjectItem(root, "result");
        auto list = cJSON_GetObjectItem(result, "tools");
        cJSON* tool = nullptr;
        cJSON_ArrayForEach(tool, list) {
            const char* name = StrItem(tool, "name");
            if (name == nullptr) continue;
            std::string fn = SanitizeToolName(name);
            tool_names_[fn] = name;
            cJSON* t = cJSON_CreateObject();
            cJSON_AddStringToObject(t, "type", "function");
            cJSON_AddStringToObject(t, "name", fn.c_str());
            const char* desc = StrItem(tool, "description");
            cJSON_AddStringToObject(t, "description", desc ? desc : "");
            auto schema = cJSON_GetObjectItem(tool, "inputSchema");
            cJSON_AddItemToObject(t, "parameters",
                                  schema ? cJSON_Duplicate(schema, true) : cJSON_CreateObject());
            cJSON_AddItemToArray(tools, t);
        }
        const char* next = StrItem(result, "nextCursor");
        if (next != nullptr && next[0] != '\0') cursor = next;
        cJSON_Delete(root);
        if (cursor.empty()) break;
    }

    // 結束對話用的本機工具，由本類別自己處理
    cJSON* end = cJSON_CreateObject();
    cJSON_AddStringToObject(end, "type", "function");
    cJSON_AddStringToObject(end, "name", kEndToolName);
    cJSON_AddStringToObject(end, "description", "主人說再見、拜拜、晚安、不用了，或明確表示要結束對話時呼叫。呼叫後簡短道別。");
    cJSON* params = cJSON_CreateObject();
    cJSON_AddStringToObject(params, "type", "object");
    cJSON_AddItemToObject(params, "properties", cJSON_CreateObject());
    cJSON_AddItemToObject(end, "parameters", params);
    cJSON_AddItemToArray(tools, end);
    ESP_LOGI(TAG, "Tools: %d", cJSON_GetArraySize(tools));

    cJSON* root = cJSON_CreateObject();
    cJSON_AddStringToObject(root, "type", "session.update");
    cJSON* session = cJSON_AddObjectToObject(root, "session");
    cJSON_AddStringToObject(session, "type", "realtime");
    cJSON_AddStringToObject(session, "instructions", XZ5CM_INSTRUCTIONS);

    cJSON* audio = cJSON_AddObjectToObject(session, "audio");
    cJSON* input = cJSON_AddObjectToObject(audio, "input");
    cJSON_AddStringToObject(cJSON_AddObjectToObject(input, "format"), "type", "audio/pcmu");
    cJSON* tr = cJSON_AddObjectToObject(input, "transcription");
    cJSON_AddStringToObject(tr, "model", "gpt-4o-mini-transcribe");
    cJSON_AddStringToObject(tr, "language", "zh");
    cJSON_AddStringToObject(tr, "prompt", "以下是台灣繁體中文的對話。");
    cJSON* td = cJSON_AddObjectToObject(input, "turn_detection");
    cJSON_AddStringToObject(td, "type", "server_vad");
    cJSON_AddNumberToObject(td, "silence_duration_ms", 500);
    cJSON* output = cJSON_AddObjectToObject(audio, "output");
    cJSON_AddStringToObject(cJSON_AddObjectToObject(output, "format"), "type", "audio/pcmu");
    cJSON_AddStringToObject(output, "voice", XZ5CM_OPENAI_VOICE);

    cJSON_AddItemToObject(session, "tools", tools);
    cJSON_AddStringToObject(session, "tool_choice", "auto");

    char* str = cJSON_PrintUnformatted(root);
    std::string out(str ? str : "");
    cJSON_free(str);
    cJSON_Delete(root);
    return out;
}

bool OpenAIRealtimeProtocol::SendAudio(std::unique_ptr<AudioStreamPacket> packet) {
    if (websocket_ == nullptr || !websocket_->IsConnected() || packet->payload.empty()) {
        return false;
    }
    std::string msg = "{\"type\":\"input_audio_buffer.append\",\"audio\":\"";
    msg += Base64Encode(packet->payload.data(), packet->payload.size());
    msg += "\"}";
    return websocket_->Send(msg);
}

void OpenAIRealtimeProtocol::SendWakeWordDetected(const std::string& wake_word) {
    ESP_LOGI(TAG, "Wake word: %s", wake_word.c_str());
    SendText("{\"type\":\"response.create\",\"response\":{\"instructions\":"
             "\"主人剛用喚醒詞叫你。只用一句很短的話回應，例如「我在喔，請說」。\"}}");
}

void OpenAIRealtimeProtocol::SendStartListening(ListeningMode mode) {
    (void)mode;
    // 丟掉播放期間殘留的輸入，避免把自己的聲音當成新問題
    SendText("{\"type\":\"input_audio_buffer.clear\"}");
}

void OpenAIRealtimeProtocol::SendStopListening() {
    // 手動模式（按住說話）放開時，由裝置決定講完
    SendText("{\"type\":\"input_audio_buffer.commit\"}");
    SendText("{\"type\":\"response.create\"}");
}

void OpenAIRealtimeProtocol::SendAbortSpeaking(AbortReason reason) {
    (void)reason;
    CancelStop();
    {
        std::lock_guard<std::mutex> lock(mutex_);
        speaking_ = false;
        tool_pending_ = false;
    }
    SendText("{\"type\":\"response.cancel\"}");
}

void OpenAIRealtimeProtocol::SendMcpMessage(const std::string& message) {
    // 本類別的工具呼叫走 McpServer::ParseMessage 的回呼，不經過這裡。
    // 這裡收到的是裝置主動發的 MCP 通知，Realtime 沒有對應的通道，只記錄。
    ESP_LOGD(TAG, "Drop MCP message: %s", message.c_str());
}

void OpenAIRealtimeProtocol::EmitJson(const char* json) {
    if (on_incoming_json_ == nullptr) return;
    cJSON* root = cJSON_Parse(json);
    if (root != nullptr) {
        on_incoming_json_(root);
        cJSON_Delete(root);
    }
}

void OpenAIRealtimeProtocol::EmitSentence(bool flush) {
    // 遇到句末標點就送一句字幕，讓螢幕跟著語音換行
    static const char* kStops[] = {"。", "！", "？", "!", "?", "\n"};
    while (true) {
        size_t cut = std::string::npos, cut_len = 0;
        for (auto s : kStops) {
            size_t p = sentence_.find(s);
            if (p != std::string::npos && (cut == std::string::npos || p < cut)) {
                cut = p;
                cut_len = strlen(s);
            }
        }
        if (cut == std::string::npos) break;
        std::string text = sentence_.substr(0, cut + cut_len);
        sentence_.erase(0, cut + cut_len);
        if (text.find_first_not_of(" \n") == std::string::npos) continue;
        cJSON* m = cJSON_CreateObject();
        cJSON_AddStringToObject(m, "type", "tts");
        cJSON_AddStringToObject(m, "state", "sentence_start");
        cJSON_AddStringToObject(m, "text", text.c_str());
        if (on_incoming_json_) on_incoming_json_(m);
        cJSON_Delete(m);
    }
    if (flush && sentence_.find_first_not_of(" \n") != std::string::npos) {
        cJSON* m = cJSON_CreateObject();
        cJSON_AddStringToObject(m, "type", "tts");
        cJSON_AddStringToObject(m, "state", "sentence_start");
        cJSON_AddStringToObject(m, "text", sentence_.c_str());
        if (on_incoming_json_) on_incoming_json_(m);
        cJSON_Delete(m);
    }
    if (flush) sentence_.clear();
}

void OpenAIRealtimeProtocol::HandleEvent(const cJSON* root) {
    const char* type = StrItem(root, "type");
    if (type == nullptr) return;

    if (strcmp(type, "response.output_audio.delta") == 0) {
        const char* delta = StrItem(root, "delta");
        if (delta == nullptr) return;
        std::vector<uint8_t> ulaw;
        if (!Base64Decode(delta, ulaw)) return;
        // 切成 60 ms 小包送去播放。Application 推佇列時會等待，佇列滿就卡住這裡的接收，
        // 由 TCP 流量控制讓伺服器放慢，不會把整段回答一次堆進 RAM。
        for (size_t off = 0; off < ulaw.size(); off += kUlawChunk) {
            size_t n = std::min(kUlawChunk, ulaw.size() - off);
            auto packet = std::make_unique<AudioStreamPacket>();
            packet->payload.assign(ulaw.begin() + off, ulaw.begin() + off + n);
            packet->sample_rate = kUlawRate;
            packet->frame_duration = server_frame_duration_;
            int64_t now = esp_timer_get_time();
            {
                std::lock_guard<std::mutex> lock(mutex_);
                playback_end_us_ = std::max(playback_end_us_, now) +
                                   static_cast<int64_t>(n) * 1000000 / kUlawRate;
            }
            if (on_incoming_audio_) on_incoming_audio_(std::move(packet));
        }
    } else if (strcmp(type, "response.output_audio_transcript.delta") == 0) {
        const char* delta = StrItem(root, "delta");
        if (delta) {
            sentence_ += delta;
            EmitSentence(false);
        }
    } else if (strcmp(type, "response.output_audio_transcript.done") == 0) {
        EmitSentence(true);
    } else if (strcmp(type, "response.created") == 0) {
        CancelStop();
        if (idle_timer_ != nullptr) esp_timer_stop(idle_timer_);
        bool start = false;
        {
            std::lock_guard<std::mutex> lock(mutex_);
            tool_pending_ = false;
            if (!speaking_) {
                speaking_ = true;
                start = true;
                playback_end_us_ = 0;
            }
        }
        if (start) EmitJson("{\"type\":\"tts\",\"state\":\"start\"}");
    } else if (strcmp(type, "conversation.item.input_audio_transcription.completed") == 0) {
        const char* text = StrItem(root, "transcript");
        if (text && text[0]) {
            ESP_LOGI(TAG, ">> %s", text);
            cJSON* m = cJSON_CreateObject();
            cJSON_AddStringToObject(m, "type", "stt");
            cJSON_AddStringToObject(m, "text", text);
            if (on_incoming_json_) on_incoming_json_(m);
            cJSON_Delete(m);
        }
    } else if (strcmp(type, "response.function_call_arguments.done") == 0) {
        const char* name = StrItem(root, "name");
        const char* call_id = StrItem(root, "call_id");
        const char* args = StrItem(root, "arguments");
        if (name && call_id) {
            {
                std::lock_guard<std::mutex> lock(mutex_);
                tool_pending_ = true;
            }
            CallLocalTool(name, call_id, args ? args : "{}");
        }
    } else if (strcmp(type, "response.done") == 0) {
        auto response = cJSON_GetObjectItem(root, "response");
        const char* status = StrItem(response, "status");
        ESP_LOGI(TAG, "response.done status=%s heap=%u min=%u", status ? status : "?",
                 (unsigned)esp_get_free_heap_size(), (unsigned)esp_get_minimum_free_heap_size());
        bool wait_tool;
        {
            std::lock_guard<std::mutex> lock(mutex_);
            wait_tool = tool_pending_;
        }
        if (!wait_tool) ScheduleStop();
    } else if (strcmp(type, "input_audio_buffer.speech_started") == 0) {
        ESP_LOGI(TAG, "speech started");
        if (idle_timer_ != nullptr) esp_timer_stop(idle_timer_);
    } else if (strcmp(type, "input_audio_buffer.speech_stopped") == 0) {
        ESP_LOGI(TAG, "speech stopped");
    } else if (strcmp(type, "session.created") == 0 || strcmp(type, "session.updated") == 0) {
        ESP_LOGI(TAG, "%s", type);
    } else if (strcmp(type, "error") == 0) {
        auto err = cJSON_GetObjectItem(root, "error");
        const char* code = StrItem(err, "code");
        const char* msg = StrItem(err, "message");
        ESP_LOGE(TAG, "error code=%s message=%s", code ? code : "?", msg ? msg : "?");
        if (code && (strcmp(code, "invalid_api_key") == 0 || strcmp(code, "insufficient_quota") == 0 ||
                     strcmp(code, "model_not_found") == 0)) {
            SetError(Lang::Strings::SERVER_ERROR, code);
        }
    }
}

void OpenAIRealtimeProtocol::CallLocalTool(const std::string& name, const std::string& call_id,
                                           const char* arguments) {
    ESP_LOGI(TAG, "tool call %s %s", name.c_str(), arguments);

    auto reply = [this, call_id](const std::string& output) {
        cJSON* item = cJSON_CreateObject();
        cJSON_AddStringToObject(item, "type", "conversation.item.create");
        cJSON* it = cJSON_AddObjectToObject(item, "item");
        cJSON_AddStringToObject(it, "type", "function_call_output");
        cJSON_AddStringToObject(it, "call_id", call_id.c_str());
        cJSON_AddStringToObject(it, "output", output.c_str());
        SendJson(item);
        SendText("{\"type\":\"response.create\"}");
    };

    if (name == kEndToolName) {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            close_after_response_ = true;
        }
        reply("{\"ok\":true}");
        return;
    }

    auto it = tool_names_.find(name);
    if (it == tool_names_.end()) {
        reply("{\"error\":\"unknown tool\"}");
        return;
    }

    int id;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        id = next_rpc_id_++;
        pending_calls_[id] = call_id;
    }
    cJSON* req = cJSON_CreateObject();
    cJSON_AddStringToObject(req, "jsonrpc", "2.0");
    cJSON_AddNumberToObject(req, "id", id);
    cJSON_AddStringToObject(req, "method", "tools/call");
    cJSON* params = cJSON_AddObjectToObject(req, "params");
    cJSON_AddStringToObject(params, "name", it->second.c_str());
    cJSON* args = cJSON_Parse(arguments);
    cJSON_AddItemToObject(params, "arguments", args ? args : cJSON_CreateObject());
    char* str = cJSON_PrintUnformatted(req);
    cJSON_Delete(req);
    std::string request(str ? str : "");
    cJSON_free(str);

    McpServer::GetInstance().ParseMessage(request, [this, id, reply](const std::string& payload) {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (pending_calls_.erase(id) == 0) return;  // 對話已關閉
        }
        // 取 result.content[0].text；失敗時回傳 error.message
        std::string output = payload;
        cJSON* root = cJSON_Parse(payload.c_str());
        auto result = cJSON_GetObjectItem(root, "result");
        auto content = cJSON_GetObjectItem(result, "content");
        auto first = cJSON_GetArrayItem(content, 0);
        const char* text = StrItem(first, "text");
        if (text) {
            output = text;
        } else if (auto err = cJSON_GetObjectItem(root, "error")) {
            const char* msg = StrItem(err, "message");
            output = std::string("{\"error\":\"") + (msg ? msg : "tool failed") + "\"}";
        }
        cJSON_Delete(root);
        reply(output);
    });
}

void OpenAIRealtimeProtocol::ScheduleStop() {
    int64_t now = esp_timer_get_time();
    int64_t delay;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        delay = std::max<int64_t>(0, playback_end_us_ - now) + kStopTailUs;
    }
    esp_timer_stop(stop_timer_);
    esp_timer_start_once(stop_timer_, delay);
}

void OpenAIRealtimeProtocol::CancelStop() {
    if (stop_timer_ != nullptr) esp_timer_stop(stop_timer_);
}

void OpenAIRealtimeProtocol::StopTimerCallback(void* arg) {
    auto self = static_cast<OpenAIRealtimeProtocol*>(arg);
    bool close;
    {
        std::lock_guard<std::mutex> lock(self->mutex_);
        self->speaking_ = false;
        close = self->close_after_response_;
        self->close_after_response_ = false;
    }
    self->EmitJson("{\"type\":\"tts\",\"state\":\"stop\"}");
    if (close) {
        self->CloseFromTask();
    } else {
        self->StartIdleTimer();
    }
}

void OpenAIRealtimeProtocol::StartIdleTimer() {
    if (idle_timer_ == nullptr) return;
    esp_timer_stop(idle_timer_);
    esp_timer_start_once(idle_timer_, kIdleTimeoutUs);
}

void OpenAIRealtimeProtocol::IdleTimerCallback(void* arg) {
    auto self = static_cast<OpenAIRealtimeProtocol*>(arg);
    ESP_LOGI(TAG, "No speech for %d s, end conversation", (int)(kIdleTimeoutUs / 1000000));
    self->CloseFromTask();
}

void OpenAIRealtimeProtocol::CloseFromTask() {
    // 在獨立 task 裡做，避免在 esp_timer task 裡跑 TLS 關閉
    xTaskCreate(
        [](void* p) {
            auto s = static_cast<OpenAIRealtimeProtocol*>(p);
            s->CloseAudioChannel();
            if (s->on_audio_channel_closed_) s->on_audio_channel_closed_();
            vTaskDelete(nullptr);
        },
        "rt_close", 4096, this, 3, nullptr);
}
#endif  // XZ5CM_OPENAI_REALTIME
