#include "napi/native_api.h"
#include <memory>
#include <string>
#include <atomic>
extern "C" char* agent_check_core();
extern "C" char* agent_list();
extern "C" char* agent_history(const char* path, const char* agent);
extern "C" char* agent_memory_history(const char* path, const char* agent, const char* id);
extern "C" char* agent_memories(const char* path, const char* agent);
extern "C" void agent_string_free(char* text);
using TextCallback = void (*)(const unsigned char*, size_t, void*);
extern "C" char* agent_chat_agent_stream_cancellable(const char* path, const char* input, const char* agent, TextCallback callback, void* context, const void* cancel);
extern "C" void* agent_cancel_new();
extern "C" void agent_cancel(const void* handle);
extern "C" void agent_cancel_free(void* handle);

struct ChatWork {
    void* cancel = agent_cancel_new();
    ~ChatWork() { agent_cancel_free(cancel); }
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    napi_threadsafe_function onText = nullptr;
    std::atomic<bool> deliveryFailed{false};
    std::string path;
    std::string input;
    std::string agent;
    std::string result;
};

// Accessed only on the ArkTS thread; the worker owns a live handle until its
// TSFN finalizer drains all callbacks. Never lock the session to cancel it.
static ChatWork* activeChat = nullptr;

static napi_value CancelChat(napi_env env, napi_callback_info) {
    if (activeChat) { agent_cancel(activeChat->cancel); }
    napi_value result;
    napi_get_undefined(env, &result);
    return result;
}

// Runs on the ArkTS thread. Queue data owns its UTF-8 bytes, never a Rust borrow.
static void DeliverText(napi_env env, napi_value callback, void* context, void* data) {
    std::unique_ptr<std::string> text(static_cast<std::string*>(data));
    if (!env || !callback) { return; } // Environment shutdown: release queued data.
    auto* job = static_cast<ChatWork*>(context);
    napi_value value, receiver, ignored;
    if (napi_create_string_utf8(env, text->data(), text->size(), &value) != napi_ok ||
        napi_get_undefined(env, &receiver) != napi_ok ||
        napi_call_function(env, receiver, callback, 1, &value, &ignored) != napi_ok) {
        job->deliveryFailed = true;
        bool pending = false;
        napi_is_exception_pending(env, &pending);
        if (pending) { napi_get_and_clear_last_exception(env, &ignored); }
    }
}

// Runs synchronously on the native worker. Bounded queue applies backpressure.
static void QueueText(const unsigned char* bytes, size_t length, void* context) noexcept {
    auto* job = static_cast<ChatWork*>(context);
    try {
        auto text = std::make_unique<std::string>(reinterpret_cast<const char*>(bytes), length);
        if (napi_call_threadsafe_function(job->onText, text.get(), napi_tsfn_blocking) == napi_ok) {
            text.release();
        } else {
            job->deliveryFailed = true;
        }
    } catch (...) {
        job->deliveryFailed = true;
    }
}

static bool ReadString(napi_env env, napi_value value, std::string& output) {
    size_t length = 0;
    if (napi_get_value_string_utf8(env, value, nullptr, 0, &length) != napi_ok || length > 100000) {
        return false;
    }
    output.resize(length + 1);
    if (napi_get_value_string_utf8(env, value, &output[0], output.size(), &length) != napi_ok) {
        return false;
    }
    output.resize(length);
    return output.find('\0') == std::string::npos;
}

static void ExecuteChat(napi_env, void* data) {
    auto* job = static_cast<ChatWork*>(data);
    char* result = agent_chat_agent_stream_cancellable(job->path.c_str(), job->input.c_str(), job->agent.c_str(), QueueText, job, job->cancel);
    job->result = result;
    agent_string_free(result);
}

// TSFN finalization runs after every queued text callback, so the Promise cannot
// finish ahead of the final UI delta. This finalizer owns ChatWork's lifetime.
static void FinalizeChat(napi_env env, void* data, void*) {
    std::unique_ptr<ChatWork> job(static_cast<ChatWork*>(data));
    if (activeChat == job.get()) { activeChat = nullptr; }
    if (!env) { return; }
    napi_value value = nullptr;
    if (!job->deliveryFailed) {
        napi_create_string_utf8(env, job->result.c_str(), job->result.size(), &value);
        napi_resolve_deferred(env, job->deferred, value);
    } else {
        napi_value message;
        napi_create_string_utf8(env, "Streaming callback failed", NAPI_AUTO_LENGTH, &message);
        napi_create_error(env, nullptr, message, &value);
        napi_reject_deferred(env, job->deferred, value);
    }
}

static void CompleteChat(napi_env env, napi_status status, void* data) {
    auto* job = static_cast<ChatWork*>(data);
    if (status != napi_ok) { job->result = "{\"ok\":false,\"error\":\"Native worker failed\"}"; }
    napi_delete_async_work(env, job->work);
    napi_release_threadsafe_function(job->onText, napi_tsfn_release);
}

static napi_value Chat(napi_env env, napi_callback_info info) {
    if (activeChat) {
        napi_throw_error(env, nullptr, "A chat request is already running");
        return nullptr;
    }
    size_t count = 4;
    napi_value args[4];
    auto job = std::make_unique<ChatWork>();
    napi_valuetype callbackType;
    if (napi_get_cb_info(env, info, &count, args, nullptr, nullptr) != napi_ok || count != 4 ||
        napi_typeof(env, args[2], &callbackType) != napi_ok || callbackType != napi_function ||
        !ReadString(env, args[0], job->path) || !ReadString(env, args[1], job->input) || !ReadString(env, args[3], job->agent)) {
        napi_throw_type_error(env, nullptr, "chat requires config path, input, onText callback and agent ID");
        return nullptr;
    }
    napi_value promise, name;
    napi_create_string_utf8(env, "AgentCloudChat", NAPI_AUTO_LENGTH, &name);
    if (napi_create_promise(env, &job->deferred, &promise) != napi_ok) { return nullptr; }
    if (napi_create_threadsafe_function(env, args[2], nullptr, name, 64, 1,
        job.get(), FinalizeChat, job.get(), DeliverText, &job->onText) != napi_ok) {
        napi_value message, error;
        napi_create_string_utf8(env, "Cannot create streaming callback", NAPI_AUTO_LENGTH, &message);
        napi_create_error(env, nullptr, message, &error);
        napi_reject_deferred(env, job->deferred, error);
        return promise;
    }
    activeChat = job.get();
    if (napi_create_async_work(env, nullptr, name, ExecuteChat, CompleteChat, job.get(), &job->work) != napi_ok ||
        napi_queue_async_work(env, job->work) != napi_ok) {
        job->result = "{\"ok\":false,\"error\":\"Cannot queue native worker\"}";
        if (job->work) { napi_delete_async_work(env, job->work); }
        napi_release_threadsafe_function(job->onText, napi_tsfn_release);
        job.release(); // FinalizeChat releases it after the queue is drained.
        return promise;
    }
    job.release();
    return promise;
}

static napi_value CheckCore(napi_env env, napi_callback_info) {
    char* text = agent_check_core();
    napi_value result = nullptr;
    napi_status status = napi_create_string_utf8(env, text, NAPI_AUTO_LENGTH, &result);
    agent_string_free(text);
    if (status != napi_ok) {
        napi_throw_error(env, nullptr, "Cannot create bridge result");
        return nullptr;
    }
    return result;
}
static napi_value ListAgents(napi_env env, napi_callback_info) {
    char* text = agent_list();
    napi_value value;
    napi_status status = napi_create_string_utf8(env, text, NAPI_AUTO_LENGTH, &value);
    agent_string_free(text);
    if (status != napi_ok) { napi_throw_error(env, nullptr, "Cannot list agents"); return nullptr; }
    return value;
}
static napi_value LoadHistory(napi_env env, napi_callback_info info) {
    size_t count = 2;
    napi_value args[2];
    std::string path, agent;
    if (napi_get_cb_info(env, info, &count, args, nullptr, nullptr) != napi_ok || count != 2 ||
        !ReadString(env, args[0], path) || !ReadString(env, args[1], agent)) {
        napi_throw_type_error(env, nullptr, "loadHistory requires config path and agent ID"); return nullptr;
    }
    char* text = agent_history(path.c_str(), agent.c_str());
    napi_value value;
    napi_status status = napi_create_string_utf8(env, text, NAPI_AUTO_LENGTH, &value);
    agent_string_free(text);
    if (status != napi_ok) { napi_throw_error(env, nullptr, "Cannot load history"); return nullptr; }
    return value;
}
static napi_value LoadMemories(napi_env env, napi_callback_info info) {
    size_t count = 2;
    napi_value args[2];
    std::string path, agent;
    if (napi_get_cb_info(env, info, &count, args, nullptr, nullptr) != napi_ok || count != 2 ||
        !ReadString(env, args[0], path) || !ReadString(env, args[1], agent)) {
        napi_throw_type_error(env, nullptr, "loadMemories requires config path and agent ID"); return nullptr;
    }
    char* text = agent_memories(path.c_str(), agent.c_str());
    napi_value value;
    napi_status status = napi_create_string_utf8(env, text, NAPI_AUTO_LENGTH, &value);
    agent_string_free(text);
    if (status != napi_ok) { napi_throw_error(env, nullptr, "Cannot load memories"); return nullptr; }
    return value;
}
static napi_value LoadMemoryHistory(napi_env env, napi_callback_info info) {
    size_t count = 3;
    napi_value args[3];
    std::string path, agent, id;
    if (napi_get_cb_info(env, info, &count, args, nullptr, nullptr) != napi_ok || count != 3 ||
        !ReadString(env, args[0], path) || !ReadString(env, args[1], agent) || !ReadString(env, args[2], id)) {
        napi_throw_type_error(env, nullptr, "loadMemoryHistory requires config path, agent ID and memory ID"); return nullptr;
    }
    char* text = agent_memory_history(path.c_str(), agent.c_str(), id.c_str());
    napi_value value;
    napi_status status = napi_create_string_utf8(env, text, NAPI_AUTO_LENGTH, &value);
    agent_string_free(text);
    if (status != napi_ok) { napi_throw_error(env, nullptr, "Cannot load memory history"); return nullptr; }
    return value;
}
static napi_value Init(napi_env env, napi_value exports) {
    napi_property_descriptor methods[] = {
        {"loadMemoryHistory", nullptr, LoadMemoryHistory, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"loadMemories", nullptr, LoadMemories, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"loadHistory", nullptr, LoadHistory, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"listAgents", nullptr, ListAgents, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"checkCore", nullptr, CheckCore, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"chat", nullptr, Chat, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"cancelChat", nullptr, CancelChat, nullptr, nullptr, nullptr, napi_default, nullptr}
    };
    napi_define_properties(env, exports, sizeof(methods) / sizeof(methods[0]), methods);
    return exports;
}
static napi_module module = {1, 0, nullptr, Init, "agent_bridge", nullptr, {0}};
extern "C" __attribute__((constructor)) void RegisterAgentBridge() {
    napi_module_register(&module);
}
