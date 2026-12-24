#include "napi/native_api.h"
#include <memory>
#include <string>
extern "C" char* agent_check_core();
extern "C" void agent_string_free(char* text);
extern "C" char* agent_chat(const char* path, const char* input);

struct ChatWork {
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    std::string path;
    std::string input;
    std::string result;
};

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
    char* result = agent_chat(job->path.c_str(), job->input.c_str());
    job->result = result;
    agent_string_free(result);
}

static void CompleteChat(napi_env env, napi_status status, void* data) {
    std::unique_ptr<ChatWork> job(static_cast<ChatWork*>(data));
    napi_value value = nullptr;
    if (status == napi_ok) {
        napi_create_string_utf8(env, job->result.c_str(), job->result.size(), &value);
        napi_resolve_deferred(env, job->deferred, value);
    } else {
        napi_value message;
        napi_create_string_utf8(env, "Native worker failed", NAPI_AUTO_LENGTH, &message);
        napi_create_error(env, nullptr, message, &value);
        napi_reject_deferred(env, job->deferred, value);
    }
    napi_delete_async_work(env, job->work);
}

static napi_value Chat(napi_env env, napi_callback_info info) {
    size_t count = 2;
    napi_value args[2];
    auto job = std::make_unique<ChatWork>();
    if (napi_get_cb_info(env, info, &count, args, nullptr, nullptr) != napi_ok || count != 2 ||
        !ReadString(env, args[0], job->path) || !ReadString(env, args[1], job->input)) {
        napi_throw_type_error(env, nullptr, "chat requires config path and input strings");
        return nullptr;
    }
    napi_value promise, name;
    napi_create_string_utf8(env, "AgentCloudChat", NAPI_AUTO_LENGTH, &name);
    if (napi_create_promise(env, &job->deferred, &promise) != napi_ok) { return nullptr; }
    if (napi_create_async_work(env, nullptr, name, ExecuteChat, CompleteChat, job.get(), &job->work) != napi_ok ||
        napi_queue_async_work(env, job->work) != napi_ok) {
        napi_value message, error;
        napi_create_string_utf8(env, "Cannot queue native worker", NAPI_AUTO_LENGTH, &message);
        napi_create_error(env, nullptr, message, &error);
        napi_reject_deferred(env, job->deferred, error);
        if (job->work) { napi_delete_async_work(env, job->work); }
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
static napi_value Init(napi_env env, napi_value exports) {
    napi_property_descriptor methods[] = {
        {"checkCore", nullptr, CheckCore, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"chat", nullptr, Chat, nullptr, nullptr, nullptr, napi_default, nullptr}
    };
    napi_define_properties(env, exports, 2, methods);
    return exports;
}
static napi_module module = {1, 0, nullptr, Init, "agent_bridge", nullptr, {0}};
extern "C" __attribute__((constructor)) void RegisterAgentBridge() {
    napi_module_register(&module);
}
